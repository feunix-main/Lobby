// Command lobby-netd: Lobby network daemon (PR4 routing).
//
// Descriptor isolation: stdout is the NDJSON JSON-RPC protocol
// channel, so the real stdout is saved first and os.Stdout is
// redirected to stderr before anything can print. Stray library
// output lands in the log, never in the protocol stream.
//
// The daemon owns per-account loopback CONNECT endpoints and their
// upstreams (WireGuard / HTTP / SOCKS5 / direct / closed). It never
// falls back to direct: a failed or dropped tunnel is fail-closed
// until the host installs a new route from an explicit user action.
// Clean-room, MIT.
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"sync"
	"time"
)

type routeConfig struct {
	Kind     string    `json:"kind"` // closed|direct|http|socks5|wireguard
	Addr     string    `json:"addr,omitempty"`
	Username string    `json:"username,omitempty"`
	Password string    `json:"password,omitempty"`
	Proton   bool      `json:"proton,omitempty"`
	WG       *wgConfig `json:"wg,omitempty"`
}

type account struct {
	ep       *endpoint
	route    routeConfig
	protonFP string // slot fingerprint when route is Proton WG
	slotHeld bool
}

type manager struct {
	mu       sync.Mutex
	accounts map[string]*account
	slot     *slotManager
	// bindFactory overrides the WireGuard UDP bind in tests
	// (in-memory transport); nil in production.
	bindFactory func() (bindIface, error)
	// Test-tunable WireGuard timing; zero takes defaults.
	wgDialTimeout time.Duration
	wgMonitorTick time.Duration
	wgStaleAfter  time.Duration
}

func newManager() *manager {
	return &manager{accounts: map[string]*account{}, slot: newSlotManager()}
}

func (m *manager) openAccount(id string, port int, token string, retryWindow time.Duration) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	if existing, ok := m.accounts[id]; ok {
		if existing.ep.port == port && existing.ep.token == token {
			return nil // idempotent re-open after host restart logic
		}
		return fmt.Errorf("account %s already open on port %d", id, existing.ep.port)
	}
	ep, err := listenEndpointRetry(id, port, token, retryWindow)
	if err != nil {
		return err
	}
	m.accounts[id] = &account{ep: ep, route: routeConfig{Kind: "closed"}}
	return nil
}

func (m *manager) closeAccount(id string) {
	m.mu.Lock()
	acct, ok := m.accounts[id]
	if ok {
		delete(m.accounts, id)
	}
	m.mu.Unlock()
	if !ok {
		return
	}
	if acct.slotHeld {
		m.slot.release(id)
	}
	acct.ep.close()
}

// setRoute hot-swaps the upstream behind the account's stable
// endpoint. Validation happens before any swap, so a bad config
// leaves the previous route untouched and returns an error.
func (m *manager) setRoute(id string, route routeConfig) (routeState, error) {
	m.mu.Lock()
	acct, ok := m.accounts[id]
	m.mu.Unlock()
	if !ok {
		return "", fmt.Errorf("account %s not open", id)
	}

	// Build/validate the new dialer first (no traffic yet: WG dialers
	// are lazy, HTTP/SOCKS5 dialers only dial on CONNECT).
	var (
		dial     dialer
		owns     bool
		state    routeState
		guard    func() bool
		protonFP string
		slotHeld bool
	)
	switch route.Kind {
	case "closed":
		dial, owns, state = closedDialer{reason: "route closed by user"}, true, stateStandby
	case "direct":
		dial, owns, state = &directDialer{d: net.Dialer{Timeout: 15 * time.Second}}, true, stateDirect
	case "http", "socks5":
		if _, _, err := net.SplitHostPort(route.Addr); err != nil {
			return "", fmt.Errorf("%s upstream addr: %w", route.Kind, err)
		}
		if route.Kind == "http" {
			dial = &httpDialer{addr: route.Addr, username: route.Username, password: route.Password, d: net.Dialer{Timeout: 15 * time.Second}}
		} else {
			dial = &socks5Dialer{addr: route.Addr, username: route.Username, password: route.Password, d: net.Dialer{Timeout: 15 * time.Second}}
		}
		owns, state = true, stateConnecting
	case "wireguard":
		if route.WG == nil {
			return "", errors.New("wireguard route missing wg config")
		}
		if err := route.WG.validate(); err != nil {
			return "", err
		}
		cfg := *route.WG
		if route.Proton {
			protonFP = cfg.fingerprint()
			shared, gen, err := m.slot.acquire(id, cfg, func() *wgDialer {
				d := m.newWGDialer(cfg)
				d.onDrop = func(reason string) { m.tunnelDropped(d, protonFP, reason) }
				d.onHandshake = func() { m.tunnelActive(protonFP) }
				return d
			})
			if errors.Is(err, errSlotBusy) {
				// Standby: closed endpoint, and nothing was
				// constructed for this config. Zero traffic.
				dial, owns, state = closedDialer{reason: "proton slot busy"}, true, stateStandby
				break
			}
			if err != nil {
				return "", err
			}
			dial, owns, slotHeld = shared, false, true
			state = stateConnecting
			if shared.connected() {
				state = stateActive
			}
			fp, g := protonFP, gen
			guard = func() bool { return m.slot.validGeneration(fp, g) }
		} else {
			d := m.newWGDialer(cfg)
			d.onDrop = func(reason string) { acct.ep.failClosed(reason) }
			d.onHandshake = func() { acct.ep.setState(stateActive) }
			dial, owns, state = d, true, stateConnecting
		}
	default:
		return "", fmt.Errorf("unknown route kind %q", route.Kind)
	}

	// Release the previous slot hold only when the new route is not
	// the same Proton config (re-acquire above already counted us).
	m.mu.Lock()
	prevHeld, prevFP := acct.slotHeld, acct.protonFP
	acct.route = route
	acct.protonFP = protonFP
	acct.slotHeld = slotHeld
	m.mu.Unlock()
	if prevHeld && !(slotHeld && prevFP == protonFP) {
		m.slot.release(id)
	}

	// Kill live connections on every swap: traffic from the previous
	// upstream must not continue under the new route identity.
	acct.ep.swap(dial, owns, state, guard, true)
	return state, nil
}

func (m *manager) newWGDialer(cfg wgConfig) *wgDialer {
	d := newWGDialer(cfg)
	d.dialTimeout = m.wgDialTimeout
	d.monitorTick = m.wgMonitorTick
	d.staleAfter = m.wgStaleAfter
	if m.bindFactory != nil {
		if b, err := m.bindFactory(); err == nil {
			d.bind = b
		}
	}
	return d
}

// tunnelDropped kill-switches every account sharing the dropped
// Proton tunnel and frees the slot.
func (m *manager) tunnelDropped(d *wgDialer, fp, reason string) {
	m.slot.dropped(d)
	m.mu.Lock()
	var eps []*endpoint
	for _, acct := range m.accounts {
		if acct.protonFP == fp && acct.slotHeld {
			acct.slotHeld = false
			eps = append(eps, acct.ep)
		}
	}
	m.mu.Unlock()
	for _, ep := range eps {
		ep.failClosed(reason)
	}
}

func (m *manager) tunnelActive(fp string) {
	m.mu.Lock()
	var eps []*endpoint
	for _, acct := range m.accounts {
		if acct.protonFP == fp && acct.slotHeld {
			eps = append(eps, acct.ep)
		}
	}
	m.mu.Unlock()
	for _, ep := range eps {
		ep.setState(stateActive)
	}
}

type accountStatus struct {
	ID        string     `json:"id"`
	Port      int        `json:"port"`
	State     routeState `json:"state"`
	Kind      string     `json:"kind"`
	LastError string     `json:"last_error,omitempty"`
	LatencyMs *int64     `json:"latency_ms"`
}

func (m *manager) status() map[string]any {
	m.mu.Lock()
	accts := make([]*account, 0, len(m.accounts))
	for _, a := range m.accounts {
		accts = append(accts, a)
	}
	m.mu.Unlock()
	out := make([]accountStatus, 0, len(accts))
	for _, a := range accts {
		state, kind, lastErr := a.ep.status()
		st := accountStatus{ID: a.ep.id, Port: a.ep.port, State: state, Kind: kind, LastError: lastErr}
		if state == stateActive {
			a.ep.mu.Lock()
			if wg, ok := a.ep.dial.(*wgDialer); ok {
				ms := wg.lastDialMillis()
				st.LatencyMs = &ms
			}
			a.ep.mu.Unlock()
		}
		out = append(out, st)
	}
	return map[string]any{"accounts": out, "slot": m.slot.status()}
}

func (m *manager) shutdown() {
	m.mu.Lock()
	accts := make([]*account, 0, len(m.accounts))
	for _, a := range m.accounts {
		accts = append(accts, a)
	}
	m.accounts = map[string]*account{}
	m.mu.Unlock()
	for _, a := range accts {
		a.ep.close()
	}
}

// ---------- NDJSON JSON-RPC over stdio ----------

type rpcRequest struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id"`
	Method  string          `json:"method"`
	Params  json.RawMessage `json:"params,omitempty"`
}

func serve(in io.Reader, out io.Writer, m *manager) error {
	scanner := bufio.NewScanner(in)
	scanner.Buffer(make([]byte, 0, 64*1024), 1024*1024) // 1 MiB cap
	enc := json.NewEncoder(out)
	reply := func(id json.RawMessage, result any, err error) {
		msg := map[string]any{"jsonrpc": "2.0", "id": id}
		if err != nil {
			msg["error"] = map[string]any{"code": -32000, "message": err.Error()}
		} else {
			msg["result"] = result
		}
		_ = enc.Encode(msg)
	}
	for scanner.Scan() {
		var req rpcRequest
		if err := json.Unmarshal(scanner.Bytes(), &req); err != nil {
			continue
		}
		switch req.Method {
		case "ping":
			reply(req.ID, "pong", nil)
		case "open_account":
			var p struct {
				ID      string `json:"id"`
				Port    int    `json:"port"`
				Token   string `json:"token"`
				RetryMs int    `json:"retry_ms,omitempty"`
			}
			if err := json.Unmarshal(req.Params, &p); err != nil {
				reply(req.ID, nil, err)
				continue
			}
			if err := m.openAccount(p.ID, p.Port, p.Token, time.Duration(p.RetryMs)*time.Millisecond); err != nil {
				reply(req.ID, nil, err)
			} else {
				reply(req.ID, map[string]any{"id": p.ID, "port": p.Port}, nil)
			}
		case "close_account":
			var p struct {
				ID string `json:"id"`
			}
			_ = json.Unmarshal(req.Params, &p)
			m.closeAccount(p.ID)
			reply(req.ID, "closed", nil)
		case "set_route":
			var p struct {
				ID    string      `json:"id"`
				Route routeConfig `json:"route"`
			}
			if err := json.Unmarshal(req.Params, &p); err != nil {
				reply(req.ID, nil, err)
				continue
			}
			state, err := m.setRoute(p.ID, p.Route)
			if err != nil {
				reply(req.ID, nil, err)
			} else {
				reply(req.ID, map[string]any{"state": state}, nil)
			}
		case "status":
			reply(req.ID, m.status(), nil)
		case "shutdown":
			reply(req.ID, "bye", nil)
			m.shutdown()
			return nil
		default:
			reply(req.ID, nil, fmt.Errorf("unknown method %q", req.Method))
		}
	}
	return scanner.Err()
}

func main() {
	// Descriptor isolation first, before anything can print.
	protocol := os.Stdout
	os.Stdout = os.Stderr
	fmt.Fprintln(os.Stderr, "lobby-netd: ready")
	if err := serve(os.Stdin, protocol, newManager()); err != nil {
		fmt.Fprintln(os.Stderr, "lobby-netd:", err)
		os.Exit(1)
	}
}

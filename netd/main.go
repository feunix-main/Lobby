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
	ep *endpoint
	// mu serializes setRoute/closeAccount for this account, so
	// concurrent route changes can never interleave into a state
	// where the recorded intent, the slot hold, and the installed
	// dialer disagree (Gate C item 10). route/protonFP/slotHeld/
	// closed/lastSeq are guarded by mu, not manager.mu.
	mu       sync.Mutex
	route    routeConfig
	protonFP string // slot fingerprint when route is Proton WG
	slotHeld bool
	closed   bool
	// lastSeq is the newest host route-intent sequence applied;
	// a set_route arriving with an older sequence is a stale
	// in-flight RPC and is dropped, never installed.
	lastSeq uint64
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
	// Wait out any in-flight setRoute, then mark closed so a
	// setRoute that already grabbed this account pointer errors
	// instead of installing a route (and slot hold) on a dead
	// endpoint.
	acct.mu.Lock()
	acct.closed = true
	held := acct.slotHeld
	acct.slotHeld = false
	acct.mu.Unlock()
	if held {
		m.slot.release(id)
	}
	acct.ep.close()
}

// setRouteSeq hot-swaps the upstream behind the account's stable
// endpoint. A rejected config fail-closes the endpoint (previous
// route cut, slot released) and returns an error: the previous
// route must never keep carrying traffic under a newer intent the
// user believes is live. The
// whole operation runs under the account mutex, and a sequence
// older than the newest applied intent is dropped as stale: two
// route changes racing through the host can never install in the
// wrong order or leave intent/dialer/slot-hold inconsistent
// (Gate C item 10).
func (m *manager) setRouteSeq(id string, route routeConfig, seq uint64) (routeState, error) {
	m.mu.Lock()
	acct, ok := m.accounts[id]
	m.mu.Unlock()
	if !ok {
		return "", fmt.Errorf("account %s not open", id)
	}
	acct.mu.Lock()
	defer acct.mu.Unlock()
	if acct.closed {
		return "", fmt.Errorf("account %s closed", id)
	}
	if seq != 0 {
		if seq <= acct.lastSeq {
			state, _, _, _, _ := acct.ep.status()
			return state, nil
		}
		// Consume the sequence even if validation then fails: a
		// stale older RPC must not resurrect the previous intent
		// after the newer one was rejected.
		acct.lastSeq = seq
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
			return m.rejectRoute(id, acct, route, fmt.Errorf("%s upstream addr: %w", route.Kind, err))
		}
		if route.Kind == "http" {
			dial = &httpDialer{addr: route.Addr, username: route.Username, password: route.Password, d: net.Dialer{Timeout: 15 * time.Second}}
		} else {
			dial = &socks5Dialer{addr: route.Addr, username: route.Username, password: route.Password, d: net.Dialer{Timeout: 15 * time.Second}}
		}
		owns, state = true, stateConnecting
	case "wireguard":
		if route.WG == nil {
			return m.rejectRoute(id, acct, route, errors.New("wireguard route missing wg config"))
		}
		if err := route.WG.validate(); err != nil {
			return m.rejectRoute(id, acct, route, err)
		}
		cfg := *route.WG
		if route.Proton {
			protonFP = cfg.fingerprint()
			shared, gen, err := m.slot.acquire(id, cfg, func() *wgDialer {
				d := m.newWGDialer(cfg)
				d.onDrop = func(reason string) { m.tunnelDropped(d, protonFP, reason) }
				d.onHandshake = func() { m.tunnelActive(protonFP, d) }
				return d
			})
			if errors.Is(err, errSlotBusy) {
				// Standby: closed endpoint, and nothing was
				// constructed for this config. Zero traffic.
				dial, owns, state = closedDialer{reason: "proton slot busy"}, true, stateStandby
				break
			}
			if err != nil {
				return m.rejectRoute(id, acct, route, err)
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
			// Identity-checked: a drop/handshake from this dialer
			// after the user switched routes touches nothing.
			d.onDrop = func(reason string) { acct.ep.failClosedFrom(d, reason) }
			d.onHandshake = func() { acct.ep.markActive(d) }
			dial, owns, state = d, true, stateConnecting
		}
	default:
		return m.rejectRoute(id, acct, route, fmt.Errorf("unknown route kind %q", route.Kind))
	}

	// Release the previous slot hold only when the new route is not
	// the same Proton config (re-acquire above already counted us).
	// acct.mu is held for the whole swap, so intent, hold, and
	// installed dialer change as one step.
	prevHeld, prevFP := acct.slotHeld, acct.protonFP
	acct.route = route
	acct.protonFP = protonFP
	acct.slotHeld = slotHeld
	if prevHeld && !(slotHeld && prevFP == protonFP) {
		m.slot.release(id)
	}

	// Kill live connections on every swap: traffic from the previous
	// upstream must not continue under the new route identity.
	acct.ep.swap(dial, owns, state, guard, true)
	return state, nil
}

// rejectRoute fail-closes an account whose newest route intent
// netd refused: live connections cut, previous dialer closed (or
// the shared slot hold released), state latched fail_closed until
// an explicit retry or new route. The rejected intent is recorded
// so status never claims the previous route is still the intent.
// Caller holds acct.mu.
func (m *manager) rejectRoute(id string, acct *account, route routeConfig, err error) (routeState, error) {
	held := acct.slotHeld
	acct.route = route
	acct.protonFP = ""
	acct.slotHeld = false
	acct.ep.failClosedFrom(acct.ep.currentDialer(), "route rejected: "+err.Error())
	if held {
		m.slot.release(id)
	}
	return stateFailClosed, err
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

func (m *manager) accountSnapshot() []*account {
	m.mu.Lock()
	defer m.mu.Unlock()
	accts := make([]*account, 0, len(m.accounts))
	for _, a := range m.accounts {
		accts = append(accts, a)
	}
	return accts
}

// tunnelDropped kill-switches every account still riding the
// dropped Proton tunnel and frees the slot. An account that
// already switched away (newer route installed) is untouched:
// identity, not just fingerprint, decides (item 10).
func (m *manager) tunnelDropped(d *wgDialer, fp, reason string) {
	m.slot.dropped(d)
	for _, acct := range m.accountSnapshot() {
		acct.mu.Lock()
		riding := acct.protonFP == fp && acct.slotHeld && acct.ep.currentDialer() == dialer(d)
		if riding {
			acct.slotHeld = false
		}
		acct.mu.Unlock()
		if riding {
			acct.ep.failClosedFrom(d, reason)
		}
	}
}

func (m *manager) tunnelActive(fp string, d *wgDialer) {
	for _, acct := range m.accountSnapshot() {
		acct.mu.Lock()
		riding := acct.protonFP == fp && acct.slotHeld
		acct.mu.Unlock()
		if riding {
			acct.ep.markActive(d)
		}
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
	accts := m.accountSnapshot()
	out := make([]accountStatus, 0, len(accts))
	for _, a := range accts {
		state, kind, lastErr, dialMs, hasDial := a.ep.status()
		st := accountStatus{ID: a.ep.id, Port: a.ep.port, State: state, Kind: kind, LastError: lastErr}
		// Latency only while active and only from a real dial
		// through the current upstream (WireGuard, HTTP, and
		// SOCKS5 alike); never a fabricated number.
		if state == stateActive && hasDial {
			st.LatencyMs = &dialMs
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
				Seq   uint64      `json:"seq,omitempty"`
			}
			if err := json.Unmarshal(req.Params, &p); err != nil {
				reply(req.ID, nil, err)
				continue
			}
			state, err := m.setRouteSeq(p.ID, p.Route, p.Seq)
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

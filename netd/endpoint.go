package main

// One account's stable loopback proxy endpoint. The port is pinned
// (exclusive bind, outside the ephemeral range, chosen by the host
// and persisted per account) and guarded by a 256-bit token the
// WebView2 host presents via BasicAuthenticationRequested. The
// upstream behind it hot-swaps; the endpoint never moves.
//
// Authentication is checked before anything else: a missing or wrong
// token gets 407 and no dial is attempted. That includes background
// WebView2 service CONNECTs, which never present the token (Spike 01
// finding): they fail closed at 407 instead of bypassing the tunnel.

import (
	"bufio"
	"context"
	"crypto/subtle"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"
)

// Account ports live below the Windows ephemeral range (49152-65535)
// so an outbound connection can never squat on a pinned account port.
const (
	minAccountPort = 1024
	maxAccountPort = 49151
)

type routeState string

const (
	stateStandby    routeState = "standby"     // no route / slot busy: closed, zero traffic
	stateConnecting routeState = "connecting"  // route set, tunnel not yet handshaked
	stateActive     routeState = "active"      // tunnel handshaked
	stateDirect     routeState = "direct"      // explicit direct route
	stateFailClosed routeState = "fail_closed" // route failed/dropped: traffic blocked
)

type endpoint struct {
	id    string
	port  int
	token string
	ln    net.Listener

	mu        sync.Mutex
	dial      dialer
	ownsDial  bool // false for the shared Proton slot dialer
	state     routeState
	lastError string
	// Last successful dial through the current upstream; latency
	// is reported only while active and only from a real dial.
	lastDialMs int64
	hasDial    bool
	conns      map[net.Conn]struct{}
	closed     bool
	// generation guard for Proton routes; nil for other routes.
	guard func() bool
}

// listenEndpointRetry retries a failed bind for up to window. The
// host uses it after a netd crash: on Windows, SO_EXCLUSIVEADDRUSE
// can refuse the pinned port while crash-era sockets drain out of
// TIME_WAIT, and the account must come back on the same port rather
// than move. First open passes window 0 so port theft errors
// immediately.
func listenEndpointRetry(id string, port int, token string, window time.Duration) (*endpoint, error) {
	deadline := time.Now().Add(window)
	for {
		ep, err := listenEndpoint(id, port, token)
		if err == nil || time.Now().After(deadline) {
			return ep, err
		}
		time.Sleep(250 * time.Millisecond)
	}
}

func listenEndpoint(id string, port int, token string) (*endpoint, error) {
	if port < minAccountPort || port > maxAccountPort {
		return nil, fmt.Errorf("account port %d outside pinned range %d-%d", port, minAccountPort, maxAccountPort)
	}
	if len(token) < 32 {
		return nil, errors.New("account token too short")
	}
	lc := net.ListenConfig{Control: exclusiveControl}
	ln, err := lc.Listen(context.Background(), "tcp", fmt.Sprintf("127.0.0.1:%d", port))
	if err != nil {
		// Bind failure (port theft, stale holder): clean error, the
		// endpoint never silently moves to another port.
		return nil, fmt.Errorf("bind 127.0.0.1:%d: %w", port, err)
	}
	e := &endpoint{
		id: id, port: port, token: token, ln: ln,
		dial: closedDialer{reason: "no route configured"}, ownsDial: true,
		state: stateStandby, conns: map[net.Conn]struct{}{},
	}
	go e.serve()
	return e, nil
}

func (e *endpoint) serve() {
	for {
		c, err := e.ln.Accept()
		if err != nil {
			return
		}
		go e.handle(c)
	}
}

// swap installs a new upstream dialer behind the same endpoint.
// Existing connections are closed when killConns is set (route
// removed, kill-switch, switch to closed): in-flight traffic must
// not continue over the previous upstream after a switch.
func (e *endpoint) swap(d dialer, owns bool, state routeState, guard func() bool, killConns bool) {
	e.mu.Lock()
	old, oldOwns := e.dial, e.ownsDial
	e.dial, e.ownsDial, e.state, e.guard = d, owns, state, guard
	e.lastDialMs, e.hasDial = 0, false
	if state != stateFailClosed {
		e.lastError = ""
	}
	e.mu.Unlock()
	if killConns {
		e.closeConns()
	}
	if oldOwns && old != nil && old != d {
		_ = old.Close()
	}
}

// failClosedFrom kill-switches the endpoint — closed dialer, live
// connections cut, state latched until an explicit new route (user
// retry) is installed; no auto-reconnect, no direct fallback — but
// only when the failing dialer is still the installed one. A drop
// or dial failure from an upstream the user already switched away
// from must never latch the new route (Gate C item 10 race).
func (e *endpoint) failClosedFrom(from dialer, reason string) bool {
	e.mu.Lock()
	if e.dial != from {
		e.mu.Unlock()
		return false
	}
	old, oldOwns := e.dial, e.ownsDial
	e.dial = closedDialer{reason: reason}
	e.ownsDial = true
	e.state = stateFailClosed
	e.lastError = reason
	e.guard = nil
	e.mu.Unlock()
	e.closeConns()
	if oldOwns && old != nil {
		_ = old.Close()
	}
	return true
}

// markActive moves connecting -> active when the dialer that just
// proved itself (WireGuard handshake, HTTP/SOCKS5 CONNECT success)
// is still installed. A stale success from a swapped-away upstream
// changes nothing.
func (e *endpoint) markActive(from dialer) {
	e.mu.Lock()
	if e.dial == from && e.state == stateConnecting {
		e.state = stateActive
	}
	e.mu.Unlock()
}

func (e *endpoint) currentDialer() dialer {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.dial
}

func (e *endpoint) status() (routeState, string, string, int64, bool) {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.state, e.dial.kind(), e.lastError, e.lastDialMs, e.hasDial
}

func (e *endpoint) close() {
	e.mu.Lock()
	if e.closed {
		e.mu.Unlock()
		return
	}
	e.closed = true
	d, owns := e.dial, e.ownsDial
	e.mu.Unlock()
	_ = e.ln.Close()
	e.closeConns()
	if owns && d != nil {
		_ = d.Close()
	}
}

func (e *endpoint) track(c net.Conn) {
	e.mu.Lock()
	e.conns[c] = struct{}{}
	e.mu.Unlock()
}

func (e *endpoint) untrack(c net.Conn) {
	e.mu.Lock()
	delete(e.conns, c)
	e.mu.Unlock()
}

func (e *endpoint) closeConns() {
	e.mu.Lock()
	conns := make([]net.Conn, 0, len(e.conns))
	for c := range e.conns {
		conns = append(conns, c)
	}
	e.mu.Unlock()
	for _, c := range conns {
		_ = c.Close()
	}
}

func (e *endpoint) authorized(req *http.Request) bool {
	h := req.Header.Get("Proxy-Authorization")
	if !strings.HasPrefix(h, "Basic ") {
		return false
	}
	raw, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(h, "Basic "))
	if err != nil {
		return false
	}
	user, pass, ok := strings.Cut(string(raw), ":")
	if !ok || user != "lobby" {
		return false
	}
	return subtle.ConstantTimeCompare([]byte(pass), []byte(e.token)) == 1
}

// dialUpstream dials through the current upstream, enforcing the
// Proton generation guard before and after the dial. It returns
// the dialer used so the caller can attribute success/failure to
// that exact upstream: a route swapped mid-dial wins, the finished
// dial is discarded, and its outcome never marks or latches the
// new route (Gate C item 10).
func (e *endpoint) dialUpstream(ctx context.Context, addr string) (net.Conn, dialer, error) {
	e.mu.Lock()
	d, guard := e.dial, e.guard
	e.mu.Unlock()
	if guard != nil && !guard() {
		return nil, d, fmt.Errorf("%w: stale slot generation", errFailClosed)
	}
	start := time.Now()
	c, err := d.DialContext(ctx, addr)
	if err != nil {
		return nil, d, err
	}
	if guard != nil && !guard() {
		c.Close()
		return nil, d, fmt.Errorf("%w: slot switched during dial", errFailClosed)
	}
	e.mu.Lock()
	if e.dial != d {
		e.mu.Unlock()
		c.Close()
		return nil, d, fmt.Errorf("%w: route switched during dial", errFailClosed)
	}
	e.lastDialMs = time.Since(start).Milliseconds()
	e.hasDial = true
	// A proven upstream is active: WireGuard handshake, HTTP or
	// SOCKS5 CONNECT success alike. HTTP/SOCKS5 previously sat in
	// "connecting" forever because nothing transitioned them.
	if e.state == stateConnecting {
		e.state = stateActive
	}
	e.mu.Unlock()
	return c, d, nil
}

func (e *endpoint) handle(c net.Conn) {
	e.track(c)
	defer e.untrack(c)
	defer c.Close()
	_ = c.SetReadDeadline(time.Now().Add(30 * time.Second))
	br := bufio.NewReader(c)
	req, err := http.ReadRequest(br)
	if err != nil {
		return
	}
	if !e.authorized(req) {
		// Wrong/missing token, including unauthenticated background
		// service CONNECTs: 407, no dial, no bypass.
		fmt.Fprintf(c, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"lobby\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
		return
	}
	_ = c.SetReadDeadline(time.Time{})

	var target string
	isConnect := req.Method == http.MethodConnect
	if isConnect {
		target = req.Host
	} else {
		// Absolute-form http://host[:port]/path from the proxy config.
		if req.URL == nil || req.URL.Host == "" {
			fmt.Fprintf(c, "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
			return
		}
		target = req.URL.Host
		if _, _, err := net.SplitHostPort(target); err != nil {
			target = net.JoinHostPort(target, "80")
		}
	}

	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	up, used, err := e.dialUpstream(ctx, target)
	cancel()
	if err != nil {
		// Upstream failure is fail-closed evidence, never a direct
		// retry. Unless the tunnel is healthy and only the target
		// failed (errTarget: NXDOMAIN, refused target, blocked
		// non-public direct target), latch closed: the dialer is
		// swapped out so later requests cannot silently
		// auto-reconnect; only an explicit user retry installs a
		// new route. Standby (closed by design) and explicit
		// direct do not latch, and neither does a failure from an
		// upstream already swapped away (item 10).
		e.mu.Lock()
		latch := e.dial == used &&
			(e.state == stateConnecting || e.state == stateActive) &&
			used.kind() != "direct" && used.kind() != "closed" &&
			!errors.Is(err, errTarget)
		e.mu.Unlock()
		// Answer first: latching cuts live connections, including
		// this one, and the client must see the 502, not a reset.
		fmt.Fprintf(c, "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
		if latch {
			e.failClosedFrom(used, err.Error())
		}
		return
	}
	e.track(up)
	defer e.untrack(up)
	defer up.Close()

	if isConnect {
		fmt.Fprintf(c, "HTTP/1.1 200 Connection Established\r\n\r\n")
	} else {
		// Rewrite to origin-form; strip proxy headers so the token
		// can never reach the origin.
		req.RequestURI = req.URL.RequestURI()
		req.Header.Del("Proxy-Authorization")
		req.Header.Del("Proxy-Connection")
		req.Close = true
		if err := req.Write(up); err != nil {
			return
		}
	}
	relay(c, br, up)
}

// relay copies both ways; the first direction to finish closes both
// ends so kill-switch connection cuts propagate immediately.
func relay(client net.Conn, clientReader io.Reader, upstream net.Conn) {
	done := make(chan struct{}, 2)
	go func() {
		_, _ = io.Copy(upstream, clientReader)
		_ = upstream.Close()
		done <- struct{}{}
	}()
	go func() {
		_, _ = io.Copy(client, upstream)
		_ = client.Close()
		done <- struct{}{}
	}()
	<-done
	_ = client.Close()
	_ = upstream.Close()
	<-done
}

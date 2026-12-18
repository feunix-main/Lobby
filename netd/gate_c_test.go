package main

// Gate C (Agy audit items 2, 10, 14): one DNS/target error never
// kills a healthy tunnel and dead addresses fall back to the next
// answer; setRoute races cannot install stale intent or let a
// swapped-away upstream mark/latch the new route, and HTTP/SOCKS5
// read active once proven; a Direct route can never reach
// loopback/LAN/non-public targets.

import (
	"bufio"
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// rawConnect is proxyConnect without t.Fatal, safe in goroutines.
func rawConnect(port int, target string) (int, error) {
	c, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", port), 5*time.Second)
	if err != nil {
		return 0, err
	}
	defer c.Close()
	auth := base64.StdEncoding.EncodeToString([]byte("lobby:" + testToken))
	fmt.Fprintf(c, "CONNECT %s HTTP/1.1\r\nHost: %s\r\nProxy-Authorization: Basic %s\r\n\r\n", target, target, auth)
	_ = c.SetReadDeadline(time.Now().Add(15 * time.Second))
	br := bufio.NewReader(c)
	line, err := br.ReadString('\n')
	if err != nil {
		return 0, err
	}
	var code int
	fmt.Sscanf(strings.TrimSpace(line), "HTTP/1.1 %d", &code)
	return code, nil
}

func accountState(t *testing.T, m *manager, id string) accountStatus {
	t.Helper()
	for _, st := range m.status()["accounts"].([]accountStatus) {
		if st.ID == id {
			return st
		}
	}
	t.Fatalf("account %s missing from status", id)
	return accountStatus{}
}

// Item 14: every non-public form is blocked on a Direct route —
// IP literals, IPv4-mapped IPv6, localhost by name, absolute-form
// HTTP — with zero hits on the loopback target and no latch.
func TestDirectBlocksNonPublicTargets(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "direct"}); err != nil {
		t.Fatal(err)
	}
	_, echoPort, _ := net.SplitHostPort(target.addr)
	blocked := []string{
		"127.0.0.1:" + echoPort,
		"127.5.0.9:80",
		"[::1]:80",
		"[::ffff:127.0.0.1]:" + echoPort,
		"10.0.0.5:80",
		"172.16.0.5:80",
		"192.168.1.1:80",
		"169.254.169.254:80", // cloud metadata
		"100.64.1.2:80",      // CGNAT / Tailscale range
		"0.0.0.0:80",
		"[fd00::1]:80",
		"[fe80::1]:80",
		"localhost:" + echoPort,
	}
	for _, addr := range blocked {
		if code, _ := proxyConnect(t, port, testToken, addr); code != 502 {
			t.Fatalf("direct CONNECT %s: status %d, want 502 blocked", addr, code)
		}
	}
	// Absolute-form plain HTTP to loopback is blocked the same way.
	c, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", port), 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	auth := base64.StdEncoding.EncodeToString([]byte("lobby:" + testToken))
	fmt.Fprintf(c, "GET http://%s/ HTTP/1.1\r\nHost: %s\r\nProxy-Authorization: Basic %s\r\nConnection: close\r\n\r\n",
		target.addr, target.addr, auth)
	_ = c.SetReadDeadline(time.Now().Add(5 * time.Second))
	resp, _ := io.ReadAll(c)
	if !strings.Contains(string(resp), "502") {
		t.Fatalf("direct absolute-form loopback: %q, want 502", resp)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("direct route reached loopback target %d times (SSRF)", hits)
	}
	if st := accountState(t, m, "c-1"); st.State != stateDirect {
		t.Fatalf("state %s, want direct (blocked targets never latch)", st.State)
	}
}

func TestIsPublicAddr(t *testing.T) {
	public := []string{"1.1.1.1", "8.8.8.8", "93.184.216.34", "2606:4700:4700::1111"}
	for _, s := range public {
		if !isPublicAddr(netip.MustParseAddr(s)) {
			t.Fatalf("%s should be public", s)
		}
	}
	blocked := []string{
		"127.0.0.1", "::1", "10.1.2.3", "172.31.255.255", "192.168.0.1",
		"169.254.169.254", "100.64.0.1", "100.127.255.255", "0.0.0.0",
		"192.0.2.1", "198.51.100.1", "203.0.113.1", "198.18.0.1",
		"240.0.0.1", "255.255.255.255", "224.0.0.1", "fd00::1",
		"fe80::1", "2001:db8::1", "64:ff9b::a00:1", "::",
	}
	for _, s := range blocked {
		if isPublicAddr(netip.MustParseAddr(s)) {
			t.Fatalf("%s should be blocked", s)
		}
	}
}

// Item 2+14 in the direct dialer itself: private answers are
// filtered, the checked public IP is pinned (rebinding cannot
// swap it), a dead first public address falls back to the next,
// and NXDOMAIN is a target error.
func TestDirectFallbackPinAndNXDOMAIN(t *testing.T) {
	target := startEcho(t)
	var attempts []netip.AddrPort
	d := &directDialer{
		lookup: func(context.Context, string) ([]netip.Addr, error) {
			return []netip.Addr{
				netip.MustParseAddr("192.168.1.50"), // filtered
				netip.MustParseAddr("93.184.216.34"),
				netip.MustParseAddr("1.1.1.1"),
			}, nil
		},
		dialIP: func(ctx context.Context, addr netip.AddrPort) (net.Conn, error) {
			attempts = append(attempts, addr)
			if addr.Addr().String() == "93.184.216.34" {
				return nil, errors.New("connection refused (dead first address)")
			}
			var nd net.Dialer
			return nd.DialContext(ctx, "tcp", target.addr)
		},
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	c, err := d.DialContext(ctx, "example.test:443")
	if err != nil {
		t.Fatalf("direct fallback dial: %v", err)
	}
	c.Close()
	if len(attempts) != 2 || attempts[0].Addr().String() != "93.184.216.34" || attempts[1].Addr().String() != "1.1.1.1" {
		t.Fatalf("attempts %v, want pinned public IPs in order, private filtered", attempts)
	}

	nx := &directDialer{lookup: func(context.Context, string) ([]netip.Addr, error) {
		return nil, &net.DNSError{Err: "no such host", IsNotFound: true}
	}}
	if _, err := nx.DialContext(ctx, "nxdomain.invalid:443"); !errors.Is(err, errTarget) {
		t.Fatalf("direct NXDOMAIN err %v, want errTarget", err)
	}
	onlyPrivate := &directDialer{lookup: func(context.Context, string) ([]netip.Addr, error) {
		return []netip.Addr{netip.MustParseAddr("10.0.0.9")}, nil
	}}
	if _, err := onlyPrivate.DialContext(ctx, "rebind.test:443"); !errors.Is(err, errTarget) {
		t.Fatalf("direct rebind-to-private err %v, want errTarget blocked", err)
	}
}

// Item 2 for proxy routes: the proxy refusing a target (its
// NXDOMAIN) is a 502 for that request only; the route stays up
// and the next good target proves it active.
func TestProxyTargetRefusalDoesNotLatch(t *testing.T) {
	for _, kind := range []string{"http", "socks5"} {
		t.Run(kind, func(t *testing.T) {
			m := newManager()
			port := openTestAccount(t, m, "c-1")
			target := startEcho(t)
			var addr string
			if kind == "http" {
				addr = startFakeHTTPProxy(t, target.addr).addr
			} else {
				addr = startFakeSocks5(t, target.addr).addr
			}
			if _, err := m.setRoute("c-1", routeConfig{Kind: kind, Addr: addr}); err != nil {
				t.Fatal(err)
			}
			if code, _ := proxyConnect(t, port, testToken, "nxdomain.lobby-test.invalid:443"); code != 502 {
				t.Fatalf("%s NXDOMAIN target: status %d, want 502", kind, code)
			}
			if st := accountState(t, m, "c-1"); st.State == stateFailClosed {
				t.Fatalf("%s route latched fail_closed on one target refusal (err %q)", kind, st.LastError)
			}
			code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
			if code != 200 {
				t.Fatalf("%s good target after refusal: status %d, want 200", kind, code)
			}
			getThroughTunnel(t, conn, "canary.lobby-test.invalid")
			if st := accountState(t, m, "c-1"); st.State != stateActive || st.LatencyMs == nil {
				t.Fatalf("%s status %+v, want active with latency", kind, st)
			}
			// Refusal again while active: still no latch.
			if code, _ := proxyConnect(t, port, testToken, "nxdomain.lobby-test.invalid:443"); code != 502 {
				t.Fatalf("%s second NXDOMAIN: status %d, want 502", kind, code)
			}
			if st := accountState(t, m, "c-1"); st.State != stateActive {
				t.Fatalf("%s state %s after refusal while active, want active", kind, st.State)
			}
		})
	}
}

// Item 10: a stale sequenced set_route is dropped, never
// installed; a rejected newer intent still consumes its sequence
// so an older RPC cannot resurrect the previous route.
func TestSetRouteSeqStaleDropped(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	httpUp := startFakeHTTPProxy(t, target.addr)

	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 5); err != nil {
		t.Fatal(err)
	}
	// Stale close arriving late must not kill the newer route.
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "closed"}, 3); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("after stale close: status %d, want 200 (newer route kept)", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")

	// Newer close wins.
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "closed"}, 6); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080"); code != 502 {
		t.Fatalf("after newer close: status %d, want 502", code)
	}
	// Rejected intent consumes seq 10; seq 9 cannot resurrect.
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: "no-port"}, 10); err == nil {
		t.Fatal("invalid http addr accepted")
	}
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 9); err != nil {
		t.Fatal(err)
	}
	if st := accountState(t, m, "c-1"); st.State != stateFailClosed || st.Kind != "closed" {
		t.Fatalf("status %+v, want fail_closed/closed (rejected intent fail-closes, stale resurrection blocked)", st)
	}
}

// Item 10: concurrent sequenced route changes plus live CONNECTs.
// The highest sequence must be the final installed route no matter
// what order goroutines run in, with no race (run under -race).
func TestSetRouteConcurrentHighestSeqWins(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	httpUp := startFakeHTTPProxy(t, target.addr)

	const n = 50
	var wg sync.WaitGroup
	var seqCounter atomic.Uint64
	// Pre-assign sequences so the winner is known: seq n is http.
	routes := make([]routeConfig, n+1)
	for i := 1; i <= n; i++ {
		if i%2 == 0 {
			routes[i] = routeConfig{Kind: "http", Addr: httpUp.addr}
		} else {
			routes[i] = routeConfig{Kind: "closed"}
		}
	}
	for i := 1; i <= n; i++ {
		wg.Add(1)
		go func(seq uint64) {
			defer wg.Done()
			_, _ = m.setRouteSeq("c-1", routes[seq], seq)
		}(uint64(i))
	}
	for i := 0; i < 10; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for j := 0; j < 5; j++ {
				_, _ = rawConnect(port, "canary.lobby-test.invalid:8080")
				_ = seqCounter.Add(1)
			}
		}()
	}
	wg.Wait()
	if st := accountState(t, m, "c-1"); st.Kind != "http" {
		t.Fatalf("final kind %s, want http (highest seq %d)", st.Kind, n)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("final route CONNECT: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
}

// Item 10: closeAccount racing setRoute never installs on a dead
// endpoint and never leaks the slot hold; the account can reopen
// on the same port afterwards.
func TestCloseAccountRacingSetRoute(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	httpUp := startFakeHTTPProxy(t, target.addr)

	var wg sync.WaitGroup
	for i := 0; i < 20; i++ {
		wg.Add(1)
		go func(seq uint64) {
			defer wg.Done()
			_, _ = m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, seq)
		}(uint64(i + 1))
	}
	wg.Add(1)
	go func() {
		defer wg.Done()
		m.closeAccount("c-1")
	}()
	wg.Wait()
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "closed"}, 100); err == nil {
		t.Fatal("setRoute on closed account succeeded")
	}
	// Reopen same id/port/token and route again.
	if err := m.openAccount("c-1", port, testToken, 0); err != nil {
		t.Fatalf("reopen after racing close: %v", err)
	}
	if _, err := m.setRouteSeq("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}, 101); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("reopened CONNECT: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
}

// blockingDialer stalls its dial until released, then fails or
// returns a live conn, to race a route swap against an in-flight
// dial deterministically.
type blockingDialer struct {
	started chan struct{}
	release chan struct{}
	conn    net.Conn
	err     error
	once    sync.Once
}

func (d *blockingDialer) DialContext(ctx context.Context, addr string) (net.Conn, error) {
	d.once.Do(func() { close(d.started) })
	select {
	case <-d.release:
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	return d.conn, d.err
}
func (d *blockingDialer) Close() error { return nil }
func (d *blockingDialer) kind() string { return "http" }

// Item 10: an in-flight dial from a swapped-away upstream can
// neither latch nor activate the new route, and its connection is
// discarded instead of carrying traffic under the new identity.
func TestStaleDialOutcomeIgnored(t *testing.T) {
	for _, succeed := range []bool{false, true} {
		m := newManager()
		port := openTestAccount(t, m, "c-1")
		target := startEcho(t)
		slow := &blockingDialer{started: make(chan struct{}), release: make(chan struct{})}
		if succeed {
			c, err := net.Dial("tcp", target.addr)
			if err != nil {
				t.Fatal(err)
			}
			slow.conn = c
		} else {
			slow.err = errors.New("upstream died")
		}
		m.mu.Lock()
		acct := m.accounts["c-1"]
		m.mu.Unlock()
		acct.ep.swap(slow, true, stateConnecting, nil, true)

		done := make(chan int, 1)
		go func() {
			code, _ := rawConnect(port, "canary.lobby-test.invalid:8080")
			done <- code
		}()
		<-slow.started
		// User switches to closed mid-dial.
		if _, err := m.setRoute("c-1", routeConfig{Kind: "closed"}); err != nil {
			t.Fatal(err)
		}
		close(slow.release)
		<-done
		if st := accountState(t, m, "c-1"); st.State != stateStandby || st.Kind != "closed" {
			t.Fatalf("succeed=%v status %+v, want standby/closed untouched by stale dial", succeed, st)
		}
		if code, _ := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080"); code != 502 {
			t.Fatalf("succeed=%v closed route CONNECT: status %d, want 502", succeed, code)
		}
	}
}

// Item 2 (WireGuard): NXDOMAIN through the tunnel is a target
// error — 502 for that request, tunnel stays active, the next
// good name connects with no user retry in between.
func TestWireGuardNXDOMAINDoesNotKillTunnel(t *testing.T) {
	bindA, bindB, _ := memBindPair()
	peer := startWGPeer(t, bindB)
	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	port := openTestAccount(t, m, "c-1")
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	// First-ever request is NXDOMAIN: the answer came through the
	// tunnel, so the route is proven, not killed.
	if code, _ := proxyConnect(t, port, testToken, "nxdomain.lobby-test.invalid:8080"); code != 502 {
		t.Fatalf("NXDOMAIN CONNECT: status %d, want 502", code)
	}
	if st := accountState(t, m, "c-1"); st.State == stateFailClosed {
		t.Fatalf("tunnel latched fail_closed on NXDOMAIN (err %q)", st.LastError)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("good CONNECT after NXDOMAIN: status %d, want 200 without retry", code)
	}
	if body := getThroughTunnel(t, conn, "canary.lobby-test.invalid"); !strings.Contains(body, "via-wireguard") {
		t.Fatalf("body: %q", body)
	}
	if st := accountState(t, m, "c-1"); st.State != stateActive || st.LatencyMs == nil {
		t.Fatalf("status %+v, want active with latency", st)
	}
	// NODATA and NXDOMAIN while active: still no latch.
	for _, host := range []string{"nodata.lobby-test.invalid:8080", "nxdomain.lobby-test.invalid:8080"} {
		if code, _ := proxyConnect(t, port, testToken, host); code != 502 {
			t.Fatalf("%s CONNECT: status %d, want 502", host, code)
		}
		if st := accountState(t, m, "c-1"); st.State != stateActive {
			t.Fatalf("state %s after %s, want active", st.State, host)
		}
	}
	code, conn = proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("good CONNECT after DNS errors: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
}

// Item 2 (WireGuard): a dead first A record falls back to the
// next answer inside the same dial budget.
func TestWireGuardDeadFirstAddressFallback(t *testing.T) {
	bindA, bindB, _ := memBindPair()
	peer := startWGPeer(t, bindB)
	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	m.wgDialTimeout = 8 * time.Second
	port := openTestAccount(t, m, "c-1")
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	code, conn := proxyConnect(t, port, testToken, "deadfirst.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("dead-first CONNECT: status %d, want 200 via fallback address", code)
	}
	if body := getThroughTunnel(t, conn, "deadfirst.lobby-test.invalid"); !strings.Contains(body, "via-wireguard") {
		t.Fatalf("body: %q", body)
	}
	t.Logf("dead-first fallback connected in %s", time.Since(start).Round(time.Millisecond))
	if st := accountState(t, m, "c-1"); st.State != stateActive {
		t.Fatalf("state %s, want active", st.State)
	}
}

func TestOrderTunnelAddrs(t *testing.T) {
	v6 := netip.MustParseAddr("fd00::2")
	v4 := netip.MustParseAddr("10.0.0.2")
	// IPv4-only tunnel: IPv4 first, IPv6 kept as fallback.
	got := orderTunnelAddrs([]netip.Addr{v6, v4}, []string{"10.2.0.2/32"})
	if got[0] != v4 || got[1] != v6 {
		t.Fatalf("v4 tunnel order %v, want [v4 v6]", got)
	}
	// Dual-stack tunnel: resolver order kept.
	got = orderTunnelAddrs([]netip.Addr{v6, v4}, []string{"10.2.0.2/32", "fd00::1/128"})
	if got[0] != v6 || got[1] != v4 {
		t.Fatalf("dual tunnel order %v, want resolver order", got)
	}
}

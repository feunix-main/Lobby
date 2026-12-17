package main

import (
	"bufio"
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// setRoute is the unsequenced test form; the host always sends
// a sequence via setRouteSeq.
func (m *manager) setRoute(id string, route routeConfig) (routeState, error) {
	return m.setRouteSeq(id, route, 0)
}

const testToken = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

// freePinnedPort finds a free port inside the pinned account range.
func freePinnedPort(t *testing.T) int {
	t.Helper()
	for port := 23100; port < 24000; port++ {
		ln, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", port))
		if err == nil {
			ln.Close()
			return port
		}
	}
	t.Fatal("no free pinned port")
	return 0
}

// echoTarget is a direct-reachable HTTP server counting hits. In
// fail-closed tests its hit count is the leak detector: any direct
// fallback would increment it.
type echoTarget struct {
	addr string
	hits atomic.Int64
	ln   net.Listener
}

func startEcho(t *testing.T) *echoTarget {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	e := &echoTarget{addr: ln.Addr().String(), ln: ln}
	go http.Serve(ln, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		e.hits.Add(1)
		io.WriteString(w, "echo-ok")
	}))
	t.Cleanup(func() { ln.Close() })
	return e
}

// proxyConnect sends one CONNECT through the account endpoint and
// returns the status code and, on 200, the tunnel connection.
func proxyConnect(t *testing.T, port int, token, target string) (int, net.Conn) {
	t.Helper()
	c, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", port), 5*time.Second)
	if err != nil {
		t.Fatalf("dial endpoint: %v", err)
	}
	var auth string
	if token != "" {
		auth = "Proxy-Authorization: Basic " +
			base64.StdEncoding.EncodeToString([]byte("lobby:"+token)) + "\r\n"
	}
	fmt.Fprintf(c, "CONNECT %s HTTP/1.1\r\nHost: %s\r\n%s\r\n", target, target, auth)
	br := bufio.NewReader(c)
	_ = c.SetReadDeadline(time.Now().Add(10 * time.Second))
	statusLine, err := br.ReadString('\n')
	if err != nil {
		c.Close()
		t.Fatalf("read CONNECT status: %v", err)
	}
	for {
		line, err := br.ReadString('\n')
		if err != nil || line == "\r\n" {
			break
		}
	}
	_ = c.SetReadDeadline(time.Time{})
	var code int
	fmt.Sscanf(strings.TrimSpace(statusLine), "HTTP/1.1 %d", &code)
	if code != 200 {
		c.Close()
		return code, nil
	}
	return code, &bufferedConn{Conn: c, r: br}
}

func getThroughTunnel(t *testing.T, c net.Conn, host string) string {
	t.Helper()
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(10 * time.Second))
	fmt.Fprintf(c, "GET / HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n", host)
	body, _ := io.ReadAll(c)
	return string(body)
}

func openTestAccount(t *testing.T, m *manager, id string) int {
	t.Helper()
	port := freePinnedPort(t)
	if err := m.openAccount(id, port, testToken, 0); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { m.closeAccount(id) })
	return port
}

func TestServeStatus(t *testing.T) {
	var out bytes.Buffer
	in := strings.NewReader("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"status\"}\n")
	if err := serve(in, &out, newManager()); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out.String(), `"accounts":[]`) {
		t.Fatalf("unexpected output: %s", out.String())
	}
}

// Wrong token and missing token (the unauthenticated background
// WebView2 service CONNECT case) both get 407 with no dial: the
// direct target must see zero hits until the correct token arrives.
func TestWrongTokenAndBackgroundConnect407(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	// Working upstream behind the endpoint. (Direct to the
	// loopback echo is SSRF-blocked since Gate C item 14, so the
	// success leg rides a fake HTTP proxy like a real pool would.)
	httpUp := startFakeHTTPProxy(t, target.addr)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, "wrong-token-wrong-token-wrong-token-00", target.addr); code != 407 {
		t.Fatalf("wrong token: status %d, want 407", code)
	}
	// Background service CONNECT: no Proxy-Authorization at all.
	if code, _ := proxyConnect(t, port, "", "background-service.example:443"); code != 407 {
		t.Fatalf("unauthenticated background CONNECT: status %d, want 407", code)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("target hit %d times before valid auth (leak)", hits)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("correct token: status %d, want 200", code)
	}
	if body := getThroughTunnel(t, conn, "canary.lobby-test.invalid"); !strings.Contains(body, "echo-ok") {
		t.Fatalf("tunnel body: %q", body)
	}
}

// A fresh account is closed by default (standby). Even with the
// correct token, CONNECT and absolute-form requests fail and the
// direct target is never touched.
func TestClosedRouteNeverDirect(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("closed route CONNECT: status %d, want 502", code)
	}
	// Absolute-form GET, as WebView2 sends for plain HTTP.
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
		t.Fatalf("closed route absolute-form: %q", resp)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("closed route leaked direct: %d target hits", hits)
	}
	if st := m.status()["accounts"].([]accountStatus); st[0].State != stateStandby {
		t.Fatalf("state %s, want standby", st[0].State)
	}
}

// Tunnel down (upstream proxy accepts then dies): first CONNECT
// fails, state latches fail_closed, and a second CONNECT does not
// even retry the upstream (no silent auto-reconnect) and never goes
// direct.
func TestTunnelDownFailClosedNoRetryNoDirect(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)

	var upstreamHits atomic.Int64
	upLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer upLn.Close()
	go func() {
		for {
			c, err := upLn.Accept()
			if err != nil {
				return
			}
			upstreamHits.Add(1)
			c.Close() // tunnel down
		}
	}()

	if _, err := m.setRoute("c-1", routeConfig{Kind: "http", Addr: upLn.Addr().String()}); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("tunnel down CONNECT: status %d, want 502", code)
	}
	st := m.status()["accounts"].([]accountStatus)[0]
	if st.State != stateFailClosed {
		t.Fatalf("state %s, want fail_closed (err %q)", st.State, st.LastError)
	}
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("latched CONNECT: status %d, want 502", code)
	}
	if n := upstreamHits.Load(); n != 1 {
		t.Fatalf("upstream retried silently: %d hits, want 1", n)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("tunnel down leaked direct: %d target hits", hits)
	}
	// Explicit retry (user action) installs a working route on the
	// same endpoint port + token.
	httpUp := startFakeHTTPProxy(t, target.addr)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("after retry: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
}

// Hot-swap behind the stable endpoint: SOCKS5 (domain form, remote
// DNS) -> HTTP CONNECT upstream (hostname authority) -> direct ->
// closed, all on the same port with the same token. A proven
// HTTP/SOCKS5 upstream reads active with real latency, never stuck
// in connecting (Gate C item 10); direct to loopback is blocked
// (item 14).
func TestHotSwapUpstreamsStableEndpoint(t *testing.T) {
	m := newManager()
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)

	socks := startFakeSocks5(t, target.addr)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "socks5", Addr: socks.addr}); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("socks5 route: status %d, want 200", code)
	}
	if body := getThroughTunnel(t, conn, "canary.lobby-test.invalid"); !strings.Contains(body, "echo-ok") {
		t.Fatalf("socks5 tunnel body: %q", body)
	}
	if got := socks.lastDomain(); got != "canary.lobby-test.invalid" {
		t.Fatalf("socks5 received %q, want unresolved hostname (remote DNS)", got)
	}
	if st := m.status()["accounts"].([]accountStatus)[0]; st.State != stateActive || st.Kind != "socks5" || st.LatencyMs == nil {
		t.Fatalf("socks5 status %+v, want active socks5 with latency", st)
	}

	httpUp := startFakeHTTPProxy(t, target.addr)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "http", Addr: httpUp.addr}); err != nil {
		t.Fatal(err)
	}
	code, conn = proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("http route: status %d, want 200", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
	if got := httpUp.lastAuthority(); got != "canary.lobby-test.invalid:8080" {
		t.Fatalf("http upstream authority %q, want unresolved hostname", got)
	}
	if st := m.status()["accounts"].([]accountStatus)[0]; st.State != stateActive || st.Kind != "http" || st.LatencyMs == nil {
		t.Fatalf("http status %+v, want active http with latency", st)
	}

	// Direct: the loopback echo is now a blocked non-public
	// target (item 14) — 502, zero new hits, state stays direct
	// (a blocked target never latches the route).
	hitsDirect := target.hits.Load()
	if _, err := m.setRoute("c-1", routeConfig{Kind: "direct"}); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("direct route to loopback: status %d, want 502 blocked", code)
	}
	if target.hits.Load() != hitsDirect {
		t.Fatal("direct route reached loopback target (SSRF guard failed)")
	}
	if st := m.status()["accounts"].([]accountStatus)[0]; st.State != stateDirect {
		t.Fatalf("direct status %+v, want direct after blocked target", st)
	}

	hitsBefore := target.hits.Load()
	if _, err := m.setRoute("c-1", routeConfig{Kind: "closed"}); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("closed after swap: status %d, want 502", code)
	}
	if target.hits.Load() != hitsBefore {
		t.Fatal("closed route leaked direct after hot-swap")
	}
}

// Exclusive bind: a second endpoint on the same port fails cleanly
// and never moves; after close, the same port rebinds.
func TestExclusiveBindPortPinning(t *testing.T) {
	port := freePinnedPort(t)
	ep1, err := listenEndpoint("c-1", port, testToken)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := listenEndpoint("c-2", port, testToken); err == nil {
		t.Fatal("second bind on pinned port unexpectedly succeeded")
	}
	ep1.close()
	ep2, err := listenEndpoint("c-1", port, testToken)
	if err != nil {
		t.Fatalf("rebind same port after close: %v", err)
	}
	ep2.close()
	// Ephemeral-range ports are rejected outright.
	if _, err := listenEndpoint("c-3", 50000, testToken); err == nil {
		t.Fatal("ephemeral-range port accepted")
	}
}

// Daemon subprocess: descriptor isolation (stdout is pure NDJSON),
// crash/restart rebinds the same port with the same token, and port
// theft produces a clean bind error instead of a silent move.
func TestDaemonRestartSamePortTokenAndTheft(t *testing.T) {
	bin := buildDaemon(t)
	port := freePinnedPort(t)
	target := startEcho(t)
	httpUp := startFakeHTTPProxy(t, target.addr)

	d1 := startDaemon(t, bin)
	if r := d1.call(t, "open_account", map[string]any{"id": "c-1", "port": port, "token": testToken}); r.Error != nil {
		t.Fatalf("open_account: %+v", r.Error)
	}
	if r := d1.call(t, "set_route", map[string]any{"id": "c-1", "seq": 7, "route": map[string]any{"kind": "http", "addr": httpUp.addr}}); r.Error != nil {
		t.Fatalf("set_route: %+v", r.Error)
	}
	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("before crash: status %d", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")

	// Crash, then restart: same port, same token must work.
	d1.cmd.Process.Kill()
	d1.cmd.Wait()
	d2 := startDaemon(t, bin)
	defer d2.cmd.Process.Kill()
	if r := d2.call(t, "open_account", map[string]any{"id": "c-1", "port": port, "token": testToken}); r.Error != nil {
		t.Fatalf("reopen after crash: %+v", r.Error)
	}
	if r := d2.call(t, "set_route", map[string]any{"id": "c-1", "seq": 8, "route": map[string]any{"kind": "http", "addr": httpUp.addr}}); r.Error != nil {
		t.Fatalf("set_route after crash: %+v", r.Error)
	}
	code, conn = proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("after restart same port/token: status %d", code)
	}
	getThroughTunnel(t, conn, "canary.lobby-test.invalid")
	d2.call(t, "shutdown", nil)
	d2.cmd.Wait()

	// Port theft: another process holds the port; open must error.
	thief, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", port))
	if err != nil {
		t.Fatal(err)
	}
	defer thief.Close()
	d3 := startDaemon(t, bin)
	defer d3.cmd.Process.Kill()
	r := d3.call(t, "open_account", map[string]any{"id": "c-1", "port": port, "token": testToken})
	if r.Error == nil || !strings.Contains(r.Error.Message, "bind") {
		t.Fatalf("expected clean bind error on stolen port, got %+v", r)
	}
	d3.call(t, "shutdown", nil)
}

// ---------- fake upstreams ----------

type fakeSocks5 struct {
	addr string
	mu   sync.Mutex
	dom  string
}

func (f *fakeSocks5) lastDomain() string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.dom
}

func startFakeSocks5(t *testing.T, target string) *fakeSocks5 {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	f := &fakeSocks5{addr: ln.Addr().String()}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func(c net.Conn) {
				defer c.Close()
				head := make([]byte, 2)
				if _, err := io.ReadFull(c, head); err != nil {
					return
				}
				methods := make([]byte, int(head[1]))
				io.ReadFull(c, methods)
				c.Write([]byte{0x05, 0x00})
				req := make([]byte, 4)
				if _, err := io.ReadFull(c, req); err != nil {
					return
				}
				if req[3] == 0x03 {
					l := make([]byte, 1)
					io.ReadFull(c, l)
					dom := make([]byte, int(l[0])+2)
					io.ReadFull(c, dom)
					f.mu.Lock()
					f.dom = string(dom[:len(dom)-2])
					domStr := f.dom
					f.mu.Unlock()
					// Gate C: target refusal (proxy-side
					// NXDOMAIN) must not latch the route.
					if strings.Contains(domStr, "nxdomain") {
						c.Write([]byte{0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0})
						return
					}
				}
				up, err := net.Dial("tcp", target)
				if err != nil {
					return
				}
				defer up.Close()
				c.Write([]byte{0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0})
				go io.Copy(up, c)
				io.Copy(c, up)
			}(c)
		}
	}()
	return f
}

type fakeHTTPProxy struct {
	addr string
	mu   sync.Mutex
	auth string
}

func (f *fakeHTTPProxy) lastAuthority() string {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.auth
}

func startFakeHTTPProxy(t *testing.T, target string) *fakeHTTPProxy {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	f := &fakeHTTPProxy{addr: ln.Addr().String()}
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func(c net.Conn) {
				defer c.Close()
				br := bufio.NewReader(c)
				req, err := http.ReadRequest(br)
				if err != nil {
					return
				}
				f.mu.Lock()
				f.auth = req.Host
				f.mu.Unlock()
				// Gate C: target refusal (proxy-side NXDOMAIN)
				// must not latch the route.
				if strings.Contains(req.Host, "nxdomain") {
					fmt.Fprintf(c, "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
					return
				}
				up, err := net.Dial("tcp", target)
				if err != nil {
					return
				}
				defer up.Close()
				fmt.Fprintf(c, "HTTP/1.1 200 Connection Established\r\n\r\n")
				go io.Copy(up, br)
				io.Copy(c, up)
			}(c)
		}
	}()
	return f
}

// ---------- daemon subprocess ----------

type rpcReply struct {
	Result json.RawMessage `json:"result"`
	Error  *struct {
		Code    int    `json:"code"`
		Message string `json:"message"`
	} `json:"error"`
}

type daemon struct {
	cmd   *exec.Cmd
	stdin io.WriteCloser
	lines chan string
	id    int
}

func buildDaemon(t *testing.T) string {
	t.Helper()
	name := "lobby-netd-test"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	bin := filepath.Join(t.TempDir(), name)
	out, err := exec.Command("go", "build", "-o", bin, ".").CombinedOutput()
	if err != nil {
		t.Fatalf("build daemon: %v\n%s", err, out)
	}
	return bin
}

func startDaemon(t *testing.T, bin string) *daemon {
	t.Helper()
	cmd := exec.Command(bin)
	stdin, _ := cmd.StdinPipe()
	stdout, _ := cmd.StdoutPipe()
	cmd.Stderr = io.Discard
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	d := &daemon{cmd: cmd, stdin: stdin, lines: make(chan string, 64)}
	go func() {
		sc := bufio.NewScanner(stdout)
		for sc.Scan() {
			d.lines <- sc.Text()
		}
		close(d.lines)
	}()
	return d
}

func (d *daemon) call(t *testing.T, method string, params any) rpcReply {
	t.Helper()
	d.id++
	req := map[string]any{"jsonrpc": "2.0", "id": d.id, "method": method}
	if params != nil {
		req["params"] = params
	}
	raw, _ := json.Marshal(req)
	fmt.Fprintln(d.stdin, string(raw))
	select {
	case line, ok := <-d.lines:
		if !ok {
			t.Fatalf("daemon stdout closed waiting for %s", method)
		}
		var resp rpcReply
		if err := json.Unmarshal([]byte(line), &resp); err != nil {
			t.Fatalf("protocol stream corrupted by non-JSON line %q: %v", line, err)
		}
		return resp
	case <-time.After(10 * time.Second):
		t.Fatalf("timeout waiting for %s", method)
	}
	return rpcReply{}
}

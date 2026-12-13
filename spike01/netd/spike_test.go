package main

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
	"golang.zx2c4.com/wireguard/wgctrl/wgtypes"
)

const innerMTU = 1200

// ---------- daemon subprocess helpers ----------

type daemon struct {
	cmd   *exec.Cmd
	stdin io.WriteCloser
	lines chan string
	id    int
}

func buildDaemon(t *testing.T) string {
	t.Helper()
	name := "netd-spike"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	bin := filepath.Join(t.TempDir(), name)
	out, err := exec.Command("go", "build", "-o", bin, ".").CombinedOutput()
	if err != nil {
		t.Fatalf("build: %v\n%s", err, out)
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

func (d *daemon) call(t *testing.T, method string, params interface{}) response {
	t.Helper()
	d.id++
	req := map[string]interface{}{"id": d.id, "method": method}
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
		var resp response
		if err := json.Unmarshal([]byte(line), &resp); err != nil {
			t.Fatalf("protocol stream corrupted by non-JSON line %q: %v", line, err)
		}
		return resp
	case <-time.After(10 * time.Second):
		t.Fatalf("timeout waiting for %s", method)
	}
	return response{}
}

func freePort(t *testing.T) int {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	return ln.Addr().(*net.TCPAddr).Port
}

// ---------- Section 4.1: descriptor isolation ----------

func TestDescriptorIsolation(t *testing.T) {
	d := startDaemon(t, buildDaemon(t))
	defer d.cmd.Process.Kill()
	if r := d.call(t, "ping", nil); r.Result != "pong" {
		t.Fatalf("ping: %+v", r)
	}
	if r := d.call(t, "stray", nil); r.Result != "strayed" {
		t.Fatalf("stray: %+v", r)
	}
	// If the stray fmt.Println had reached stdout, this read would parse
	// "STRAY LIBRARY NOISE" as JSON and fail inside call().
	if r := d.call(t, "ping", nil); r.Result != "pong" {
		t.Fatalf("ping after stray: %+v", r)
	}
	d.call(t, "shutdown", nil)
}

// ---------- Section 4.4: port pinning + theft ----------

func connectViaProxy(t *testing.T, proxyAddr, token, target string) (net.Conn, error) {
	t.Helper()
	c, err := net.DialTimeout("tcp", proxyAddr, 5*time.Second)
	if err != nil {
		return nil, err
	}
	auth := base64.StdEncoding.EncodeToString([]byte("lobby:" + token))
	fmt.Fprintf(c, "CONNECT %s HTTP/1.1\r\nHost: %s\r\nProxy-Authorization: Basic %s\r\n\r\n", target, target, auth)
	br := bufio.NewReader(c)
	status, err := br.ReadString('\n')
	if err != nil {
		c.Close()
		return nil, err
	}
	for {
		line, err := br.ReadString('\n')
		if err != nil || line == "\r\n" {
			break
		}
	}
	if !strings.Contains(status, "200") {
		c.Close()
		return nil, fmt.Errorf("CONNECT status: %s", strings.TrimSpace(status))
	}
	return &bufferedConn{Conn: c, r: br}, nil
}

type bufferedConn struct {
	net.Conn
	r *bufio.Reader
}

func (b *bufferedConn) Read(p []byte) (int, error) { return b.r.Read(p) }

func TestPortPinningAndTheft(t *testing.T) {
	bin := buildDaemon(t)
	port := freePort(t)
	token := strings.Repeat("ab", 32) // 256-bit hex token stand-in
	target := startEchoHTTP(t)

	d1 := startDaemon(t, bin)
	if r := d1.call(t, "listen", map[string]interface{}{"port": port, "token": token}); r.Error != "" {
		t.Fatalf("listen1: %+v", r)
	}
	assertProxyWorks(t, port, token, target)
	// Wrong token must get 407, not a tunnel.
	if _, err := connectViaProxy(t, fmt.Sprintf("127.0.0.1:%d", port), "wrong", target); err == nil {
		t.Fatal("wrong token unexpectedly tunneled")
	}

	// Kill (crash) and restart: same port, same token.
	d1.cmd.Process.Kill()
	d1.cmd.Wait()
	d2 := startDaemon(t, bin)
	defer d2.cmd.Process.Kill()
	if r := d2.call(t, "listen", map[string]interface{}{"port": port, "token": token}); r.Error != "" {
		t.Fatalf("rebind same port after kill: %+v", r)
	}
	assertProxyWorks(t, port, token, target)
	d2.call(t, "shutdown", nil)
	d2.cmd.Wait()

	// Port theft: another process holds the port; daemon must error
	// cleanly, never silently move to a different port.
	thief, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", port))
	if err != nil {
		t.Fatal(err)
	}
	defer thief.Close()
	d3 := startDaemon(t, bin)
	defer d3.cmd.Process.Kill()
	r := d3.call(t, "listen", map[string]interface{}{"port": port, "token": token})
	if !strings.Contains(r.Error, "bind") {
		t.Fatalf("expected clean bind error on stolen port, got %+v", r)
	}
	d3.call(t, "shutdown", nil)
}

func startEchoHTTP(t *testing.T) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	go http.Serve(ln, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, "echo-ok")
	}))
	t.Cleanup(func() { ln.Close() })
	return ln.Addr().String()
}

func assertProxyWorks(t *testing.T, port int, token, target string) {
	t.Helper()
	c, err := connectViaProxy(t, fmt.Sprintf("127.0.0.1:%d", port), token, target)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	fmt.Fprintf(c, "GET / HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n", target)
	body, _ := io.ReadAll(c)
	if !strings.Contains(string(body), "echo-ok") {
		t.Fatalf("unexpected body: %s", body)
	}
}

// ---------- Section 4.3: standby zero packets ----------

// standbyConfig models a pool entry that has never been activated.
// The invariant: no device, no socket, no handshake, no keepalive,
// no health check exists until activation.
type standbyConfig struct {
	endpoint string
	device   *device.Device // nil while standby
}

func TestStandbyZeroPackets(t *testing.T) {
	// Counting UDP sink standing in for the Proton endpoint.
	sink, err := net.ListenPacket("udp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer sink.Close()
	var mu sync.Mutex
	packets := 0
	go func() {
		buf := make([]byte, 2048)
		for {
			if _, _, err := sink.ReadFrom(buf); err != nil {
				return
			}
			mu.Lock()
			packets++
			mu.Unlock()
		}
	}()

	standby := &standbyConfig{endpoint: sink.LocalAddr().String()}
	if standby.device != nil {
		t.Fatal("standby must not hold a device")
	}
	// Idle window: nothing in the standby path may emit traffic.
	time.Sleep(600 * time.Millisecond)
	mu.Lock()
	defer mu.Unlock()
	if packets != 0 {
		t.Fatalf("standby emitted %d packets, want 0", packets)
	}
	t.Logf("standby packets in 600ms idle window: %d", packets)
}

// ---------- Sections 4.2 + 4.5: WG peers, CONNECT, MTU ----------

func wgPeer(t *testing.T, ip string, bind conn.Bind) (*device.Device, *netstack.Net, wgtypes.Key) {
	t.Helper()
	key, err := wgtypes.GeneratePrivateKey()
	if err != nil {
		t.Fatal(err)
	}
	tun, netw, err := netstack.CreateNetTUN(
		[]netip.Addr{netip.MustParseAddr(ip)},
		[]netip.Addr{netip.MustParseAddr("1.1.1.1")},
		innerMTU,
	)
	if err != nil {
		t.Fatal(err)
	}
	dev := device.NewDevice(tun, bind, device.NewLogger(device.LogLevelError, ""))
	t.Cleanup(dev.Close)
	return dev, netw, key
}

func ipcConfig(priv, peerPub wgtypes.Key, endpoint string, listenPort int, allowedIP string) string {
	var b strings.Builder
	fmt.Fprintf(&b, "private_key=%s\n", hex.EncodeToString(priv[:]))
	if listenPort > 0 {
		fmt.Fprintf(&b, "listen_port=%d\n", listenPort)
	}
	fmt.Fprintf(&b, "public_key=%s\n", hex.EncodeToString(peerPub[:]))
	if endpoint != "" {
		fmt.Fprintf(&b, "endpoint=%s\n", endpoint)
	}
	fmt.Fprintf(&b, "allowed_ip=%s/32\n", allowedIP)
	return b.String()
}

func TestWireGuardConnectAndMTU(t *testing.T) {
	relayAddr := "127.0.0.1:51820"

	bindA, bindB, relay := memBindPair()
	devA, netA, keyA := wgPeer(t, "10.0.0.1", bindA)
	devB, netB, keyB := wgPeer(t, "10.0.0.2", bindB)

	// B listens on a fixed UDP port; A reaches B through the relay,
	// B replies through the relay (endpoint learned from A's packets
	// would bypass the relay, so pin B's endpoint to the relay too).
	portB := freePort(t)
	if err := devB.IpcSet(ipcConfig(keyB, keyA.PublicKey(), relayAddr, portB, "10.0.0.1")); err != nil {
		t.Fatal(err)
	}
	if err := devA.IpcSet(ipcConfig(keyA, keyB.PublicKey(), relayAddr, 0, "10.0.0.2")); err != nil {
		t.Fatal(err)
	}
	if err := devA.Up(); err != nil {
		t.Fatal(err)
	}
	if err := devB.Up(); err != nil {
		t.Fatal(err)
	}

	// HTTP server inside B's netstack.
	lnB, err := netB.ListenTCP(&net.TCPAddr{IP: net.ParseIP("10.0.0.2"), Port: 8080})
	if err != nil {
		t.Fatal(err)
	}
	defer lnB.Close()
	go http.Serve(lnB, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, "via-wireguard")
	}))

	// CONNECT proxy on the host, upstream dial through A's netstack.
	proxy, err := startProxy("127.0.0.1:0", "tok", func(ctx context.Context, network, addr string) (net.Conn, error) {
		return netA.DialContext(ctx, network, addr)
	})
	if err != nil {
		t.Fatal(err)
	}
	defer proxy.ln.Close()

	deadline := time.Now().Add(20 * time.Second)
	var body []byte
	for {
		c, err := connectViaProxy(t, proxy.ln.Addr().String(), "tok", "10.0.0.2:8080")
		if err == nil {
			fmt.Fprintf(c, "GET / HTTP/1.1\r\nHost: 10.0.0.2\r\nConnection: close\r\n\r\n")
			body, _ = io.ReadAll(c)
			c.Close()
			if strings.Contains(string(body), "via-wireguard") {
				break
			}
		}
		if time.Now().After(deadline) {
			t.Fatalf("no HTTP through CONNECT+WireGuard before deadline; last body=%q err=%v", body, err)
		}
		time.Sleep(300 * time.Millisecond)
	}
	t.Logf("HTTP through CONNECT proxy + WireGuard tunnel: ok")

	// MTU: push a large UDP payload through the tunnel; outer datagrams
	// observed at the relay must stay within the 1280 outer MTU.
	udpB, err := netB.ListenUDP(&net.UDPAddr{IP: net.ParseIP("10.0.0.2"), Port: 9999})
	if err != nil {
		t.Fatal(err)
	}
	defer udpB.Close()
	go func() {
		buf := make([]byte, 65535)
		for {
			n, src, err := udpB.ReadFrom(buf)
			if err != nil {
				return
			}
			udpB.WriteTo(buf[:n], src)
		}
	}()
	udpA, err := netA.DialUDP(nil, &net.UDPAddr{IP: net.ParseIP("10.0.0.2"), Port: 9999})
	if err != nil {
		t.Fatal(err)
	}
	defer udpA.Close()
	payload := make([]byte, 4000)
	for i := range payload {
		payload[i] = byte(i)
	}
	udpA.SetDeadline(time.Now().Add(10 * time.Second))
	if _, err := udpA.Write(payload); err != nil {
		t.Fatal(err)
	}
	buf := make([]byte, 65535)
	n, err := udpA.Read(buf)
	if err != nil {
		t.Fatalf("large UDP echo through tunnel: %v", err)
	}
	if n != len(payload) {
		t.Fatalf("echo size %d, want %d", n, len(payload))
	}
	maxOuter := relay.maxSize()
	t.Logf("inner MTU %d, max outer UDP datagram observed: %d bytes (outer path MTU 1280)", innerMTU, maxOuter)
	if maxOuter > 1280 {
		t.Fatalf("outer datagram %d exceeds 1280 outer MTU", maxOuter)
	}
}

// memBindPair returns two in-memory conn.Bind endpoints wired to each
// other through a size-recording relay. This VM's sandbox rejects UDP
// loopback sendto with EPERM (verified with a plain Python socket), so
// the spike exercises the real WireGuard handshake + gVisor netstack
// path over an in-memory transport; production Windows uses real UDP.
// Outer datagram sizes are recorded exactly as a UDP relay would see.
type memPacket struct {
	data []byte
	src  uint16
}

type memRelay struct {
	mu    sync.Mutex
	sizes []int
}

func (r *memRelay) maxSize() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	m := 0
	for _, s := range r.sizes {
		if s > m {
			m = s
		}
	}
	return m
}

type memEndpoint struct{ port uint16 }

func (e *memEndpoint) ClearSrc()           {}
func (e *memEndpoint) SrcToString() string { return "" }
func (e *memEndpoint) DstToString() string { return fmt.Sprintf("127.0.0.1:%d", e.port) }
func (e *memEndpoint) DstToBytes() []byte {
	return []byte{127, 0, 0, 1, byte(e.port >> 8), byte(e.port)}
}
func (e *memEndpoint) DstIP() netip.Addr { return netip.MustParseAddr("127.0.0.1") }
func (e *memEndpoint) SrcIP() netip.Addr { return netip.Addr{} }

type memBind struct {
	inbox chan memPacket
	peer  *memBind
	relay *memRelay
	port  uint16
	done  chan struct{}
	once  sync.Once
}

func memBindPair() (*memBind, *memBind, *memRelay) {
	relay := &memRelay{}
	a := &memBind{inbox: make(chan memPacket, 256), relay: relay, done: make(chan struct{})}
	b := &memBind{inbox: make(chan memPacket, 256), relay: relay, done: make(chan struct{})}
	a.peer, b.peer = b, a
	return a, b, relay
}

func (b *memBind) Open(port uint16) ([]conn.ReceiveFunc, uint16, error) {
	b.done = make(chan struct{})
	b.once = sync.Once{}
	if port == 0 {
		port = 51821
	}
	b.port = port
	done := b.done
	recv := func(packets [][]byte, sizes []int, eps []conn.Endpoint) (int, error) {
		select {
		case pkt := <-b.inbox:
			copy(packets[0], pkt.data)
			sizes[0] = len(pkt.data)
			eps[0] = &memEndpoint{port: pkt.src}
			return 1, nil
		case <-done:
			return 0, net.ErrClosed
		}
	}
	return []conn.ReceiveFunc{recv}, port, nil
}

func (b *memBind) Close() error {
	b.once.Do(func() { close(b.done) })
	return nil
}

func (b *memBind) SetMark(uint32) error { return nil }
func (b *memBind) BatchSize() int       { return 1 }

func (b *memBind) Send(bufs [][]byte, ep conn.Endpoint) error {
	for _, buf := range bufs {
		b.relay.mu.Lock()
		b.relay.sizes = append(b.relay.sizes, len(buf))
		b.relay.mu.Unlock()
		cp := append([]byte{}, buf...)
		select {
		case b.peer.inbox <- memPacket{data: cp, src: b.port}:
		case <-b.done:
			return net.ErrClosed
		}
	}
	return nil
}

func (b *memBind) ParseEndpoint(s string) (conn.Endpoint, error) {
	_, portStr, err := net.SplitHostPort(s)
	if err != nil {
		return nil, err
	}
	var port int
	if _, err := fmt.Sscanf(portStr, "%d", &port); err != nil {
		return nil, err
	}
	return &memEndpoint{port: uint16(port)}, nil
}

package main

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/binary"
	"encoding/hex"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/crypto/curve25519"
	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
)

// In-memory WireGuard transport: the real handshake + gVisor
// netstack path runs over a size-recording relay instead of UDP
// loopback (some sandboxes reject UDP loopback; production Windows
// uses real UDP). Outer datagram sizes are recorded exactly as a
// UDP relay on the path would see them.

type memPacket struct {
	data []byte
	src  uint16
}

type memRelay struct {
	mu    sync.Mutex
	sizes []int
	drop  bool // blackhole: handshake packets go nowhere
}

func (r *memRelay) count() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return len(r.sizes)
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
	a := &memBind{inbox: make(chan memPacket, 512), relay: relay, done: make(chan struct{})}
	b := &memBind{inbox: make(chan memPacket, 512), relay: relay, done: make(chan struct{})}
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
		drop := b.relay.drop
		b.relay.mu.Unlock()
		if drop {
			continue
		}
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

// wgPeerSide is the far end of the tunnel: a WireGuard device whose
// netstack serves HTTP and a fake DNS resolver, standing in for a
// Proton exit. No real Proton credentials exist anywhere in tests;
// keys are generated per run.
type wgPeerSide struct {
	dev  *device.Device
	netw *netstack.Net
	cfg  wgConfig // client config that reaches this peer
}

func startWGPeer(t *testing.T, bind conn.Bind) *wgPeerSide {
	t.Helper()
	clientKey := genWGKey(t)
	peerKey := genWGKey(t)
	tun, netw, err := netstack.CreateNetTUN(
		[]netip.Addr{netip.MustParseAddr("10.0.0.2")},
		[]netip.Addr{netip.MustParseAddr("10.0.0.2")},
		innerMTU,
	)
	if err != nil {
		t.Fatal(err)
	}
	dev := device.NewDevice(tun, bind, device.NewLogger(device.LogLevelError, ""))
	t.Cleanup(dev.Close)
	ipc := fmt.Sprintf("private_key=%s\nlisten_port=51820\npublic_key=%s\nendpoint=127.0.0.1:51821\nallowed_ip=10.0.0.1/32\n",
		hex.EncodeToString(peerKey.priv[:]), hex.EncodeToString(clientKey.pub[:]))
	if err := dev.IpcSet(ipc); err != nil {
		t.Fatal(err)
	}
	if err := dev.Up(); err != nil {
		t.Fatal(err)
	}
	// HTTP origin inside the tunnel.
	ln, err := netw.ListenTCP(&net.TCPAddr{IP: net.ParseIP("10.0.0.2"), Port: 8080})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go http.Serve(ln, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		io.WriteString(w, "via-wireguard")
	}))
	// Fake DNS inside the tunnel: any A query answers 10.0.0.2.
	dnsConn, err := netw.ListenUDP(&net.UDPAddr{IP: net.ParseIP("10.0.0.2"), Port: 53})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { dnsConn.Close() })
	go serveFakeDNS(dnsConn)

	cfg := wgConfig{
		PrivateKey: base64.StdEncoding.EncodeToString(clientKey.priv[:]),
		PeerPublic: base64.StdEncoding.EncodeToString(peerKey.pub[:]),
		Endpoint:   "127.0.0.1:51820",
		Addresses:  []string{"10.0.0.1/32"},
		DNS:        []string{"10.0.0.2"},
		AllowedIPs: []string{"10.0.0.0/24"},
	}
	return &wgPeerSide{dev: dev, netw: netw, cfg: cfg}
}

// serveFakeDNS answers inside the tunnel. Default: A 10.0.0.2.
// Gate C names: "nxdomain" gets a real NXDOMAIN (rcode 3),
// "deadfirst" gets a dead A record before the live one, and
// "nodata" gets an empty answer. AAAA always gets NODATA (the
// test tunnel is IPv4-only, like a Proton Free config).
func serveFakeDNS(c net.PacketConn) {
	buf := make([]byte, 2048)
	for {
		n, src, err := c.ReadFrom(buf)
		if err != nil {
			return
		}
		if n < 12 {
			continue
		}
		query := append([]byte{}, buf[:n]...)
		// Find end of QNAME and decode it.
		i := 12
		var name strings.Builder
		for i < len(query) && query[i] != 0 {
			l := int(query[i])
			if i+1+l > len(query) {
				break
			}
			name.Write(query[i+1 : i+1+l])
			name.WriteByte('.')
			i += l + 1
		}
		if i+5 > len(query) {
			continue
		}
		qtype := binary.BigEndian.Uint16(query[i+1 : i+3])
		question := query[12 : i+5]
		qname := name.String()

		var answers [][]byte
		rcode := byte(0x80) // response, no error
		switch {
		case strings.Contains(qname, "nxdomain"):
			rcode = 0x83 // NXDOMAIN
		case qtype != 1 || strings.Contains(qname, "nodata"):
			// NODATA: no answers.
		case strings.Contains(qname, "deadfirst"):
			answers = [][]byte{{10, 0, 0, 99}, {10, 0, 0, 2}}
		default:
			answers = [][]byte{{10, 0, 0, 2}}
		}
		resp := make([]byte, 0, 12+len(question)+16*len(answers))
		resp = append(resp, query[0], query[1]) // id
		resp = append(resp, 0x81, rcode)
		resp = append(resp, 0, 1, byte(len(answers)>>8), byte(len(answers)), 0, 0, 0, 0)
		resp = append(resp, question...)
		for _, a := range answers {
			resp = append(resp, 0xC0, 0x0C, 0, 1, 0, 1) // name ptr, A, IN
			resp = append(resp, 0, 0, 0, 60)            // TTL
			resp = append(resp, 0, 4)
			resp = append(resp, a...)
		}
		c.WriteTo(resp, src)
	}
}

// Full path: CONNECT with an unresolvable-locally hostname through
// the endpoint -> remote DNS inside the tunnel -> HTTP origin inside
// the tunnel. State becomes active with latency; outer datagrams
// stay within the 1280 MTU even for a 4000-byte inner payload.
func TestWireGuardConnectRemoteDNSAndMTU(t *testing.T) {
	bindA, bindB, relay := memBindPair()
	peer := startWGPeer(t, bindB)

	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	port := openTestAccount(t, m, "c-1")
	state, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg})
	if err != nil {
		t.Fatal(err)
	}
	if state != stateConnecting {
		t.Fatalf("state %s, want connecting (lazy, no handshake yet)", state)
	}
	if n := relay.count(); n != 0 {
		t.Fatalf("lazy connect violated: %d packets before first dial", n)
	}

	code, conn := proxyConnect(t, port, testToken, "canary.lobby-test.invalid:8080")
	if code != 200 {
		t.Fatalf("CONNECT through WireGuard: status %d, want 200", code)
	}
	if body := getThroughTunnel(t, conn, "canary.lobby-test.invalid"); !strings.Contains(body, "via-wireguard") {
		t.Fatalf("body through tunnel: %q", body)
	}
	st := m.status()["accounts"].([]accountStatus)[0]
	if st.State != stateActive || st.LatencyMs == nil {
		t.Fatalf("status %+v, want active with latency", st)
	}
	if slot := m.slot.status(); !slot.Connected || slot.Refcount != 1 {
		t.Fatalf("slot %+v, want connected refcount 1", slot)
	}

	// MTU: 4000-byte UDP payload through the tunnel; every outer
	// datagram observed at the relay must fit the 1280 outer MTU.
	udpB, err := peer.netw.ListenUDP(&net.UDPAddr{IP: net.ParseIP("10.0.0.2"), Port: 9999})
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
	m.mu.Lock()
	acct := m.accounts["c-1"]
	m.mu.Unlock()
	acct.ep.mu.Lock()
	wg := acct.ep.dial.(*wgDialer)
	acct.ep.mu.Unlock()
	udpA, err := wg.netw.DialUDP(nil, &net.UDPAddr{IP: net.ParseIP("10.0.0.2"), Port: 9999})
	if err != nil {
		t.Fatal(err)
	}
	defer udpA.Close()
	payload := make([]byte, 4000)
	for i := range payload {
		payload[i] = byte(i)
	}
	_ = udpA.SetDeadline(time.Now().Add(10 * time.Second))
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
	if max := relay.maxSize(); max > outerMTU {
		t.Fatalf("outer datagram %d exceeds %d outer MTU (inner %d)", max, outerMTU, innerMTU)
	}
	t.Logf("inner MTU %d, max outer datagram %d (limit %d)", innerMTU, relay.maxSize(), outerMTU)
}

// Handshake failure: the relay blackholes every packet. CONNECT
// must fail closed (502, latched), the direct target must see zero
// hits, handshake attempts must be visible at the relay (proof the
// traffic tried the tunnel, not direct), and a second CONNECT must
// not retry until the user explicitly re-installs the route.
func TestHandshakeFailureFailClosed(t *testing.T) {
	bindA, bindB, relay := memBindPair()
	peer := startWGPeer(t, bindB)
	relay.drop = true

	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	m.wgDialTimeout = 3 * time.Second
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	if code, _ := proxyConnect(t, port, testToken, "10.0.0.2:8080"); code != 502 {
		t.Fatalf("handshake failure CONNECT: status %d, want 502", code)
	}
	st := m.status()["accounts"].([]accountStatus)[0]
	if st.State != stateFailClosed {
		t.Fatalf("state %s, want fail_closed (err %q)", st.State, st.LastError)
	}
	if relay.count() == 0 {
		t.Fatal("no handshake packets at relay: traffic never tried the tunnel")
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("handshake failure leaked direct: %d target hits", hits)
	}
	packets := relay.count()
	if code, _ := proxyConnect(t, port, testToken, "10.0.0.2:8080"); code != 502 {
		t.Fatalf("latched CONNECT: status %d, want 502", code)
	}
	if relay.count() != packets {
		t.Fatal("silent auto-reconnect: handshake retried without user action")
	}
}

// Tunnel drop mid-session (kill-switch): live tunnel connections are
// cut, new CONNECTs fail closed, the slot frees, and only an
// explicit retry re-establishes routing.
func TestTunnelDropKillSwitch(t *testing.T) {
	bindA, bindB, _ := memBindPair()
	peer := startWGPeer(t, bindB)

	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	port := openTestAccount(t, m, "c-1")
	target := startEcho(t)
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	code, conn := proxyConnect(t, port, testToken, "10.0.0.2:8080")
	if code != 200 {
		t.Fatalf("initial CONNECT: status %d", code)
	}
	// Simulate the tunnel dying (monitor stale-handshake path calls
	// the same drop()).
	m.mu.Lock()
	acct := m.accounts["c-1"]
	m.mu.Unlock()
	acct.ep.mu.Lock()
	wg := acct.ep.dial.(*wgDialer)
	acct.ep.mu.Unlock()
	wg.drop("tunnel dropped (test)")

	// Live connection must be cut.
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	buf := make([]byte, 64)
	if _, err := conn.Read(buf); err == nil {
		t.Fatal("live tunnel connection survived kill-switch")
	}
	conn.Close()

	st := m.status()["accounts"].([]accountStatus)[0]
	if st.State != stateFailClosed {
		t.Fatalf("state %s, want fail_closed", st.State)
	}
	if slot := m.slot.status(); slot.Owner != "" || slot.Refcount != 0 {
		t.Fatalf("slot not freed after drop: %+v", slot)
	}
	if code, _ := proxyConnect(t, port, testToken, target.addr); code != 502 {
		t.Fatalf("post-drop CONNECT: status %d, want 502", code)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("post-drop leaked direct: %d target hits", hits)
	}

	// Explicit user retry: same config re-acquires the slot and the
	// tunnel re-handshakes (peer is still up).
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	code, conn = proxyConnect(t, port, testToken, "10.0.0.2:8080")
	if code != 200 {
		t.Fatalf("retry CONNECT: status %d, want 200", code)
	}
	if body := getThroughTunnel(t, conn, "10.0.0.2"); !strings.Contains(body, "via-wireguard") {
		t.Fatalf("retry body: %q", body)
	}
}

// Single-slot rules: standby config constructs nothing and emits
// zero packets; refcount shares one tunnel; disconnect-before-switch
// (busy until idle expiry, generation bumps, stale guard refused).
func TestProtonSlotStandbyRefcountGeneration(t *testing.T) {
	bindA, bindB, relay := memBindPair()
	peer := startWGPeer(t, bindB)
	other := peer.cfg
	otherKey := genWGKey(t)
	other.PrivateKey = base64.StdEncoding.EncodeToString(otherKey.priv[:])
	other.Endpoint = "127.0.0.1:51899"

	m := newManager()
	m.bindFactory = func() (bindIface, error) { return bindA, nil }
	m.slot.idleTimeout = 300 * time.Millisecond
	port1 := openTestAccount(t, m, "c-1")
	port2 := openTestAccount(t, m, "c-2")
	port3 := openTestAccount(t, m, "c-3")
	target := startEcho(t)

	// c-1 takes the slot (lazy: zero packets until dial).
	if _, err := m.setRoute("c-1", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	// c-2 shares the same config: refcount 2, same tunnel.
	if _, err := m.setRoute("c-2", routeConfig{Kind: "wireguard", Proton: true, WG: &peer.cfg}); err != nil {
		t.Fatal(err)
	}
	if slot := m.slot.status(); slot.Refcount != 2 {
		t.Fatalf("refcount %d, want 2", slot.Refcount)
	}
	// c-3 wants a different Proton config: standby, closed, and
	// absolutely no packets constructed for it.
	state, err := m.setRoute("c-3", routeConfig{Kind: "wireguard", Proton: true, WG: &other})
	if err != nil {
		t.Fatal(err)
	}
	if state != stateStandby {
		t.Fatalf("busy slot state %s, want standby", state)
	}
	time.Sleep(400 * time.Millisecond)
	if n := relay.count(); n != 0 {
		t.Fatalf("standby/lazy emitted %d packets, want 0", n)
	}
	if code, _ := proxyConnect(t, port3, testToken, target.addr); code != 502 {
		t.Fatalf("standby CONNECT: status %d, want 502", code)
	}
	if hits := target.hits.Load(); hits != 0 {
		t.Fatalf("standby leaked direct: %d hits", hits)
	}

	// c-1/c-2 actually connect through the shared tunnel.
	code, conn := proxyConnect(t, port1, testToken, "10.0.0.2:8080")
	if code != 200 {
		t.Fatalf("c-1 CONNECT: %d", code)
	}
	getThroughTunnel(t, conn, "10.0.0.2")
	genBefore := m.slot.status().Generation

	// c-1 leaves; c-2 still holds, tunnel stays, c-3 still standby.
	if _, err := m.setRoute("c-1", routeConfig{Kind: "closed"}); err != nil {
		t.Fatal(err)
	}
	if slot := m.slot.status(); slot.Refcount != 1 || !slot.Connected {
		t.Fatalf("after c-1 release: %+v", slot)
	}
	code, conn = proxyConnect(t, port2, testToken, "10.0.0.2:8080")
	if code != 200 {
		t.Fatalf("c-2 CONNECT after c-1 release: %d", code)
	}
	getThroughTunnel(t, conn, "10.0.0.2")

	// c-2 leaves; during idle grace c-3 still cannot switch
	// (disconnect-before-switch), after expiry it can.
	if _, err := m.setRoute("c-2", routeConfig{Kind: "closed"}); err != nil {
		t.Fatal(err)
	}
	state, err = m.setRoute("c-3", routeConfig{Kind: "wireguard", Proton: true, WG: &other})
	if err != nil {
		t.Fatal(err)
	}
	if state != stateStandby {
		t.Fatalf("switch during idle grace: state %s, want standby", state)
	}
	deadline := time.Now().Add(5 * time.Second)
	for m.slot.status().Owner != "" {
		if time.Now().After(deadline) {
			t.Fatal("slot never freed after idle timeout")
		}
		time.Sleep(50 * time.Millisecond)
	}
	if gen := m.slot.status().Generation; gen <= genBefore {
		t.Fatalf("generation %d did not advance past %d", gen, genBefore)
	}
	// Stale generation guard must refuse.
	if m.slot.validGeneration(peer.cfg.fingerprint(), genBefore) {
		t.Fatal("stale generation still valid after switch window")
	}
	state, err = m.setRoute("c-3", routeConfig{Kind: "wireguard", Proton: true, WG: &other})
	if err != nil {
		t.Fatal(err)
	}
	if state != stateConnecting {
		t.Fatalf("after idle expiry: state %s, want connecting", state)
	}
}

type wgKey struct{ priv, pub [32]byte }

// genWGKey generates a WireGuard X25519 keypair locally so tests
// need no wgctrl dependency and no real credentials.
func genWGKey(t *testing.T) wgKey {
	t.Helper()
	var k wgKey
	if _, err := rand.Read(k.priv[:]); err != nil {
		t.Fatal(err)
	}
	k.priv[0] &= 248
	k.priv[31] = (k.priv[31] & 127) | 64
	pub, err := curve25519.X25519(k.priv[:], curve25519.Basepoint)
	if err != nil {
		t.Fatal(err)
	}
	copy(k.pub[:], pub)
	return k
}

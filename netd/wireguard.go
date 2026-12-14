package main

// WireGuard upstream: wireguard-go device over a gVisor netstack TUN
// (inner MTU 1200, so outer UDP datagrams stay within a 1280 path
// MTU). Lazy by construction: building a wgDialer creates no socket,
// no device, no handshake, no keepalive, and no health check. The
// device exists only after the first dial, which is the single-slot
// Proton standby invariant (zero traffic while standby).
//
// DNS is remote: hostnames resolve through the tunnel's configured
// DNS servers inside the netstack, never the local resolver. The
// WireGuard endpoint itself must be an IP literal; resolving an
// endpoint hostname locally would leak, so it fails closed instead.

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"strconv"
	"strings"
	"sync"
	"time"

	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
)

const (
	innerMTU       = 1200
	outerMTU       = 1280
	defaultDialTO  = 15 * time.Second
	handshakeStale = 180 * time.Second
	monitorEvery   = 5 * time.Second
)

// wgConfig is one WireGuard peer configuration (a Proton Free config
// or any other WireGuard upstream). Keys are base64, as in wg-quick.
type wgConfig struct {
	PrivateKey   string   `json:"private_key"`
	PeerPublic   string   `json:"peer_public_key"`
	PresharedKey string   `json:"preshared_key,omitempty"`
	Endpoint     string   `json:"endpoint"` // IP literal host:port
	AllowedIPs   []string `json:"allowed_ips,omitempty"`
	Addresses    []string `json:"addresses"` // tunnel addresses, CIDR or bare
	DNS          []string `json:"dns,omitempty"`
	Keepalive    int      `json:"keepalive_seconds,omitempty"`
}

// fingerprint identifies a config for single-slot ownership without
// exposing key material in status output.
func (c wgConfig) fingerprint() string {
	h := sha256.Sum256([]byte(c.PrivateKey + "|" + c.PeerPublic + "|" + c.Endpoint))
	return hex.EncodeToString(h[:8])
}

func (c wgConfig) validate() error {
	if _, err := decodeKey(c.PrivateKey); err != nil {
		return fmt.Errorf("private_key: %w", err)
	}
	if _, err := decodeKey(c.PeerPublic); err != nil {
		return fmt.Errorf("peer_public_key: %w", err)
	}
	if c.PresharedKey != "" {
		if _, err := decodeKey(c.PresharedKey); err != nil {
			return fmt.Errorf("preshared_key: %w", err)
		}
	}
	host, portStr, err := net.SplitHostPort(c.Endpoint)
	if err != nil {
		return fmt.Errorf("endpoint: %w", err)
	}
	if _, err := netip.ParseAddr(host); err != nil {
		return errors.New("endpoint host must be an IP literal (local DNS resolution would leak)")
	}
	if port, err := strconv.Atoi(portStr); err != nil || port < 1 || port > 65535 {
		return fmt.Errorf("endpoint port %q", portStr)
	}
	if len(c.Addresses) == 0 {
		return errors.New("addresses: at least one tunnel address required")
	}
	for _, a := range c.Addresses {
		if _, err := parseAddrOrPrefix(a); err != nil {
			return fmt.Errorf("addresses %q: %w", a, err)
		}
	}
	for _, d := range c.DNS {
		if _, err := netip.ParseAddr(d); err != nil {
			return fmt.Errorf("dns %q: not an IP literal", d)
		}
	}
	return nil
}

func decodeKey(s string) ([]byte, error) {
	raw, err := base64.StdEncoding.DecodeString(strings.TrimSpace(s))
	if err != nil {
		return nil, err
	}
	if len(raw) != 32 {
		return nil, fmt.Errorf("key length %d, want 32", len(raw))
	}
	return raw, nil
}

func parseAddrOrPrefix(s string) (netip.Addr, error) {
	if p, err := netip.ParsePrefix(s); err == nil {
		return p.Addr(), nil
	}
	return netip.ParseAddr(s)
}

type bindIface = conn.Bind

type wgDialer struct {
	cfg  wgConfig
	bind conn.Bind // nil: platform default UDP bind

	// Test-tunable timing; zero values take the defaults.
	dialTimeout time.Duration
	staleAfter  time.Duration
	monitorTick time.Duration
	onDrop      func(reason string)
	onHandshake func()
	mu          sync.Mutex
	dev         *device.Device
	netw        *netstack.Net
	started     bool
	closed      bool
	handshaked  bool
	lastDialMs  int64
	monitorStop chan struct{}
	monitorDone chan struct{}
}

func newWGDialer(cfg wgConfig) *wgDialer { return &wgDialer{cfg: cfg} }

func (d *wgDialer) kind() string { return "wireguard" }

// connected reports whether the device exists and has handshaked.
func (d *wgDialer) connected() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.started && d.handshaked && !d.closed
}

func (d *wgDialer) lastDialMillis() int64 {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.lastDialMs
}

// ensureStarted builds the netstack + device on first use. This is
// the only place a socket comes into existence.
func (d *wgDialer) ensureStarted() error {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.closed {
		return errFailClosed
	}
	if d.started {
		return nil
	}
	if err := d.cfg.validate(); err != nil {
		return err
	}
	addrs := make([]netip.Addr, 0, len(d.cfg.Addresses))
	for _, a := range d.cfg.Addresses {
		addr, _ := parseAddrOrPrefix(a)
		addrs = append(addrs, addr)
	}
	dns := make([]netip.Addr, 0, len(d.cfg.DNS))
	for _, s := range d.cfg.DNS {
		addr, _ := netip.ParseAddr(s)
		dns = append(dns, addr)
	}
	tun, netw, err := netstack.CreateNetTUN(addrs, dns, innerMTU)
	if err != nil {
		return fmt.Errorf("netstack: %w", err)
	}
	bind := d.bind
	if bind == nil {
		bind = conn.NewDefaultBind()
	}
	dev := device.NewDevice(tun, bind, device.NewLogger(device.LogLevelError, "lobby-netd wg: "))
	if err := dev.IpcSet(d.ipcConfig()); err != nil {
		dev.Close()
		return fmt.Errorf("wireguard config: %w", err)
	}
	if err := dev.Up(); err != nil {
		dev.Close()
		return fmt.Errorf("wireguard up: %w", err)
	}
	d.dev, d.netw, d.started = dev, netw, true
	d.monitorStop = make(chan struct{})
	d.monitorDone = make(chan struct{})
	go d.monitor(d.monitorStop, d.monitorDone)
	return nil
}

func (d *wgDialer) ipcConfig() string {
	priv, _ := decodeKey(d.cfg.PrivateKey)
	pub, _ := decodeKey(d.cfg.PeerPublic)
	var b strings.Builder
	fmt.Fprintf(&b, "private_key=%s\n", hex.EncodeToString(priv))
	fmt.Fprintf(&b, "public_key=%s\n", hex.EncodeToString(pub))
	if d.cfg.PresharedKey != "" {
		psk, _ := decodeKey(d.cfg.PresharedKey)
		fmt.Fprintf(&b, "preshared_key=%s\n", hex.EncodeToString(psk))
	}
	fmt.Fprintf(&b, "endpoint=%s\n", d.cfg.Endpoint)
	allowed := d.cfg.AllowedIPs
	if len(allowed) == 0 {
		allowed = []string{"0.0.0.0/0", "::/0"}
	}
	for _, a := range allowed {
		fmt.Fprintf(&b, "allowed_ip=%s\n", a)
	}
	if d.cfg.Keepalive > 0 {
		fmt.Fprintf(&b, "persistent_keepalive_interval=%d\n", d.cfg.Keepalive)
	}
	return b.String()
}

// handshakeAge reads the peer's last handshake time from the device.
func (d *wgDialer) handshakeAge() (time.Duration, bool) {
	d.mu.Lock()
	dev := d.dev
	d.mu.Unlock()
	if dev == nil {
		return 0, false
	}
	out, err := dev.IpcGet()
	if err != nil {
		return 0, false
	}
	var sec int64
	for _, line := range strings.Split(out, "\n") {
		if v, ok := strings.CutPrefix(line, "last_handshake_time_sec="); ok {
			sec, _ = strconv.ParseInt(strings.TrimSpace(v), 10, 64)
		}
	}
	if sec == 0 {
		return 0, false
	}
	return time.Since(time.Unix(sec, 0)), true
}

func (d *wgDialer) DialContext(ctx context.Context, addr string) (net.Conn, error) {
	if err := d.ensureStarted(); err != nil {
		return nil, err
	}
	host, portStr, err := net.SplitHostPort(addr)
	if err != nil {
		return nil, fmt.Errorf("wireguard target: %w", err)
	}
	port, err := strconv.Atoi(portStr)
	if err != nil || port < 1 || port > 65535 {
		return nil, fmt.Errorf("wireguard target port %q", portStr)
	}
	timeout := d.dialTimeout
	if timeout == 0 {
		timeout = defaultDialTO
	}
	ctx, cancel := context.WithTimeout(ctx, timeout)
	defer cancel()
	start := time.Now()

	ip, err := netip.ParseAddr(host)
	if err != nil {
		// Remote DNS through the tunnel. A lookup failure is a dial
		// failure; there is no local-resolver fallback.
		type lookupResult struct {
			addrs []string
			err   error
		}
		ch := make(chan lookupResult, 1)
		go func() {
			addrs, err := d.netw.LookupHost(host)
			ch <- lookupResult{addrs, err}
		}()
		var addrs []string
		var lerr error
		select {
		case r := <-ch:
			addrs, lerr = r.addrs, r.err
		case <-ctx.Done():
			lerr = ctx.Err()
		}
		if lerr != nil {
			return nil, fmt.Errorf("wireguard remote DNS for %s: %w", host, lerr)
		}
		if len(addrs) == 0 {
			return nil, fmt.Errorf("wireguard remote DNS for %s: no addresses", host)
		}
		ip, err = netip.ParseAddr(addrs[0])
		if err != nil {
			return nil, fmt.Errorf("wireguard remote DNS for %s: bad address %q", host, addrs[0])
		}
	}
	c, err := d.netw.DialContextTCPAddrPort(ctx, netip.AddrPortFrom(ip, uint16(port)))
	if err != nil {
		if _, ok := d.handshakeAge(); !ok {
			return nil, fmt.Errorf("wireguard handshake failed (fail-closed): %w", err)
		}
		return nil, fmt.Errorf("%w: wireguard dial: %v", errTarget, err)
	}
	d.mu.Lock()
	wasHandshaked := d.handshaked
	d.handshaked = true
	d.lastDialMs = time.Since(start).Milliseconds()
	d.mu.Unlock()
	if !wasHandshaked && d.onHandshake != nil {
		d.onHandshake()
	}
	return c, nil
}

// monitor watches handshake freshness after the first handshake. A
// stale handshake means the tunnel dropped: tear the device down and
// fire onDrop so the endpoint kill-switches to closed. No traffic is
// generated by the monitor itself (IpcGet is local state only).
func (d *wgDialer) monitor(stop, done chan struct{}) {
	defer close(done)
	tick := d.monitorTick
	if tick == 0 {
		tick = monitorEvery
	}
	stale := d.staleAfter
	if stale == 0 {
		stale = handshakeStale
	}
	t := time.NewTicker(tick)
	defer t.Stop()
	for {
		select {
		case <-stop:
			return
		case <-t.C:
		}
		d.mu.Lock()
		handshaked, closed := d.handshaked, d.closed
		d.mu.Unlock()
		if closed || !handshaked {
			continue
		}
		age, ok := d.handshakeAge()
		if ok && age > stale {
			d.drop(fmt.Sprintf("tunnel handshake stale (%s)", age.Round(time.Second)))
			return
		}
	}
}

// drop tears the tunnel down and notifies. Idempotent.
func (d *wgDialer) drop(reason string) {
	d.mu.Lock()
	if d.closed {
		d.mu.Unlock()
		return
	}
	d.closed = true
	dev, stop := d.dev, d.monitorStop
	onDrop := d.onDrop
	d.mu.Unlock()
	if stop != nil {
		close(stop)
	}
	if dev != nil {
		dev.Close()
	}
	if onDrop != nil {
		onDrop(reason)
	}
}

// Close disconnects the tunnel. Used by slot release / idle timeout /
// disconnect-before-switch; it does not fire onDrop (a planned
// disconnect is not a drop).
func (d *wgDialer) Close() error {
	d.mu.Lock()
	if d.closed {
		d.mu.Unlock()
		return nil
	}
	d.closed = true
	dev, stop := d.dev, d.monitorStop
	d.mu.Unlock()
	if stop != nil {
		close(stop)
	}
	if dev != nil {
		dev.Close()
	}
	return nil
}

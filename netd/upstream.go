package main

// Upstream dialers behind one account's stable CONNECT endpoint.
// Hot-swap replaces the dialer; the endpoint (port + token) never
// changes, so the WebView2 proxy configuration stays valid across
// WireGuard / HTTP / SOCKS5 / direct switches and netd restarts.
//
// Fail-closed rule: every dialer either reaches the target through
// its own upstream or returns an error. No dialer ever falls back to
// a direct connection, and the default dialer for a fresh account is
// closedDialer, which always errors.

import (
	"bufio"
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"strconv"
	"strings"
	"time"
)

// dialer reaches host:port targets. The hostname is passed through
// unresolved wherever the upstream supports it (CONNECT authority,
// SOCKS5 domain form, WireGuard netstack DNS), so DNS resolution
// happens remotely, never on the local resolver.
type dialer interface {
	DialContext(ctx context.Context, addr string) (net.Conn, error)
	Close() error
	kind() string
}

var errFailClosed = errors.New("routing closed (fail-closed)")

// errTarget marks a failure to reach the target through a tunnel
// that is itself healthy (handshake done). It returns 502 without
// latching fail-closed. Every other upstream failure latches
// fail-closed until the user explicitly retries: no silent
// auto-reconnect, no direct fallback.
var errTarget = errors.New("target unreachable through tunnel")

// closedDialer is the fail-closed state: every dial errors. It is the
// default for new accounts, the standby state while the Proton slot
// is busy, and the kill-switch state after a tunnel drop.
type closedDialer struct{ reason string }

func (d closedDialer) DialContext(context.Context, string) (net.Conn, error) {
	if d.reason != "" {
		return nil, fmt.Errorf("%w: %s", errFailClosed, d.reason)
	}
	return nil, errFailClosed
}
func (d closedDialer) Close() error { return nil }
func (d closedDialer) kind() string { return "closed" }

// directDialer is only ever installed by an explicit user route
// choice. It is never a fallback.
//
// SSRF guard (Gate C item 14): a web page in a Direct Character
// must never reach loopback, LAN, link-local, or other non-public
// addresses through Lobby — that would turn the account browser
// into a probe of Feunix's own machine and home network (router
// admin, Tailscale peers in 100.64.0.0/10, cloud metadata at
// 169.254.169.254). Hostnames resolve locally (direct means local
// DNS by definition), every answer is checked, and the dial pins
// the checked IP literal, so a rebinding second answer can never
// smuggle a private address past the guard. Public answers are
// tried in order until one connects (Gate C item 2 fallback).
// The guard applies only to direct: through a proxy or tunnel the
// same address names the remote network, not this machine.
type directDialer struct {
	d net.Dialer
	// Test seams; nil in production.
	lookup func(ctx context.Context, host string) ([]netip.Addr, error)
	dialIP func(ctx context.Context, addr netip.AddrPort) (net.Conn, error)
}

// nonPublicPrefixes are the special-use ranges netip's IsPrivate /
// IsLoopback / IsLinkLocal* do not cover but that must still never
// be dialed directly: "this host", CGNAT/shared (incl. Tailscale),
// protocol assignments, documentation, benchmarking, reserved,
// NAT64/Teredo embeddings of IPv4, and discard/ORCHID space.
var nonPublicPrefixes = []netip.Prefix{
	netip.MustParsePrefix("0.0.0.0/8"),
	netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("192.0.0.0/24"),
	netip.MustParsePrefix("192.0.2.0/24"),
	netip.MustParsePrefix("198.18.0.0/15"),
	netip.MustParsePrefix("198.51.100.0/24"),
	netip.MustParsePrefix("203.0.113.0/24"),
	netip.MustParsePrefix("240.0.0.0/4"),
	netip.MustParsePrefix("64:ff9b::/96"),
	netip.MustParsePrefix("64:ff9b:1::/48"),
	netip.MustParsePrefix("100::/64"),
	netip.MustParsePrefix("2001::/32"),
	netip.MustParsePrefix("2001:2::/48"),
	netip.MustParsePrefix("2001:db8::/32"),
	netip.MustParsePrefix("2001:10::/28"),
	netip.MustParsePrefix("fec0::/10"),
}

// isPublicAddr reports whether ip is a globally routable unicast
// address a Direct route may dial.
func isPublicAddr(ip netip.Addr) bool {
	ip = ip.Unmap()
	if !ip.IsValid() || ip.IsUnspecified() || ip.IsLoopback() ||
		ip.IsPrivate() || ip.IsLinkLocalUnicast() ||
		ip.IsLinkLocalMulticast() || ip.IsMulticast() {
		return false
	}
	for _, p := range nonPublicPrefixes {
		if p.Contains(ip) {
			return false
		}
	}
	return true
}

func (d *directDialer) DialContext(ctx context.Context, addr string) (net.Conn, error) {
	host, portStr, err := net.SplitHostPort(addr)
	if err != nil {
		return nil, fmt.Errorf("direct target: %w", err)
	}
	port, err := strconv.Atoi(portStr)
	if err != nil || port < 1 || port > 65535 {
		return nil, fmt.Errorf("direct target port %q", portStr)
	}
	var addrs []netip.Addr
	if ip, err := netip.ParseAddr(host); err == nil {
		addrs = []netip.Addr{ip.Unmap()}
	} else {
		lookup := d.lookup
		if lookup == nil {
			lookup = func(ctx context.Context, host string) ([]netip.Addr, error) {
				return net.DefaultResolver.LookupNetIP(ctx, "ip", host)
			}
		}
		addrs, err = lookup(ctx, host)
		if err != nil {
			// One DNS error (NXDOMAIN included) fails this dial
			// only; it never latches the route (item 2).
			return nil, fmt.Errorf("%w: direct DNS for %s: %v", errTarget, host, err)
		}
	}
	public := make([]netip.Addr, 0, len(addrs))
	seen := map[netip.Addr]bool{}
	for _, ip := range addrs {
		ip = ip.Unmap()
		if isPublicAddr(ip) && !seen[ip] {
			seen[ip] = true
			public = append(public, ip)
		}
	}
	if len(public) == 0 {
		return nil, fmt.Errorf("%w: direct route blocked non-public target %s", errTarget, host)
	}
	if len(public) > maxDialAttempts {
		public = public[:maxDialAttempts]
	}
	dialIP := d.dialIP
	if dialIP == nil {
		dialIP = func(ctx context.Context, addr netip.AddrPort) (net.Conn, error) {
			return d.d.DialContext(ctx, "tcp", addr.String())
		}
	}
	var lastErr error
	for i, ip := range public {
		attemptCtx, cancel := attemptContext(ctx, len(public)-i)
		c, err := dialIP(attemptCtx, netip.AddrPortFrom(ip, uint16(port)))
		cancel()
		if err == nil {
			return c, nil
		}
		lastErr = err
		if ctx.Err() != nil {
			break
		}
	}
	return nil, fmt.Errorf("%w: direct dial %s: %v", errTarget, host, lastErr)
}
func (d *directDialer) Close() error { return nil }
func (d *directDialer) kind() string { return "direct" }

// maxDialAttempts bounds address fallback so a hostname with many
// answers cannot stretch one dial past its budget.
const maxDialAttempts = 4

// attemptContext slices the remaining deadline across the attempts
// still to come, so a dead first address cannot starve the
// fallback addresses behind it (item 2). One attempt is capped at
// 5s while fallbacks remain: a live address answers far sooner,
// and a slow first handshake still gets the remaining budget on
// the next attempt.
func attemptContext(ctx context.Context, attemptsLeft int) (context.Context, context.CancelFunc) {
	deadline, ok := ctx.Deadline()
	if !ok || attemptsLeft <= 1 {
		return ctx, func() {}
	}
	remaining := time.Until(deadline)
	if remaining <= 0 {
		return ctx, func() {}
	}
	slice := remaining / time.Duration(attemptsLeft)
	if slice > 5*time.Second {
		slice = 5 * time.Second
	}
	return context.WithTimeout(ctx, slice)
}

// httpDialer tunnels through an upstream HTTP CONNECT proxy. The
// target hostname goes in the CONNECT authority unresolved.
type httpDialer struct {
	addr     string // upstream proxy host:port
	username string
	password string
	d        net.Dialer
}

func (d *httpDialer) DialContext(ctx context.Context, addr string) (net.Conn, error) {
	c, err := d.d.DialContext(ctx, "tcp", d.addr)
	if err != nil {
		return nil, fmt.Errorf("http upstream dial: %w", err)
	}
	if deadline, ok := ctx.Deadline(); ok {
		_ = c.SetDeadline(deadline)
	}
	var b strings.Builder
	fmt.Fprintf(&b, "CONNECT %s HTTP/1.1\r\nHost: %s\r\n", addr, addr)
	if d.username != "" {
		cred := base64.StdEncoding.EncodeToString([]byte(d.username + ":" + d.password))
		fmt.Fprintf(&b, "Proxy-Authorization: Basic %s\r\n", cred)
	}
	b.WriteString("\r\n")
	if _, err := io.WriteString(c, b.String()); err != nil {
		c.Close()
		return nil, fmt.Errorf("http upstream CONNECT write: %w", err)
	}
	br := bufio.NewReader(c)
	status, err := readHTTPStatus(br)
	if err != nil {
		c.Close()
		return nil, fmt.Errorf("http upstream CONNECT read: %w", err)
	}
	if status != 200 {
		c.Close()
		// The proxy answered and refused the target (its DNS
		// NXDOMAIN, target down): a target failure, not a dead
		// tunnel. It must not latch fail-closed (item 2); only
		// losing the proxy itself does.
		return nil, fmt.Errorf("%w: http upstream CONNECT refused: status %d", errTarget, status)
	}
	_ = c.SetDeadline(time.Time{})
	return &bufferedConn{Conn: c, r: br}, nil
}
func (d *httpDialer) Close() error { return nil }
func (d *httpDialer) kind() string { return "http" }

// socks5Dialer tunnels through an upstream SOCKS5 proxy using the
// domain-name address form, so the proxy resolves the hostname.
type socks5Dialer struct {
	addr     string
	username string
	password string
	d        net.Dialer
}

func (d *socks5Dialer) DialContext(ctx context.Context, addr string) (net.Conn, error) {
	host, portStr, err := net.SplitHostPort(addr)
	if err != nil {
		return nil, fmt.Errorf("socks5 target: %w", err)
	}
	port, err := strconv.Atoi(portStr)
	if err != nil || port < 1 || port > 65535 {
		return nil, fmt.Errorf("socks5 target port %q", portStr)
	}
	if len(host) > 255 {
		return nil, errors.New("socks5 target hostname too long")
	}
	c, err := d.d.DialContext(ctx, "tcp", d.addr)
	if err != nil {
		return nil, fmt.Errorf("socks5 upstream dial: %w", err)
	}
	fail := func(err error) (net.Conn, error) {
		c.Close()
		return nil, err
	}
	if deadline, ok := ctx.Deadline(); ok {
		_ = c.SetDeadline(deadline)
	}
	// Greeting: version 5, no-auth always offered, user/pass when set.
	methods := []byte{0x05, 0x01, 0x00}
	if d.username != "" {
		methods = []byte{0x05, 0x02, 0x00, 0x02}
	}
	if _, err := c.Write(methods); err != nil {
		return fail(fmt.Errorf("socks5 greeting: %w", err))
	}
	reply := make([]byte, 2)
	if _, err := io.ReadFull(c, reply); err != nil {
		return fail(fmt.Errorf("socks5 greeting reply: %w", err))
	}
	if reply[0] != 0x05 {
		return fail(fmt.Errorf("socks5 greeting: version %d", reply[0]))
	}
	switch reply[1] {
	case 0x00:
	case 0x02:
		if d.username == "" {
			return fail(errors.New("socks5 upstream demands auth, none configured"))
		}
		auth := []byte{0x01, byte(len(d.username))}
		auth = append(auth, d.username...)
		auth = append(auth, byte(len(d.password)))
		auth = append(auth, d.password...)
		if _, err := c.Write(auth); err != nil {
			return fail(fmt.Errorf("socks5 auth: %w", err))
		}
		if _, err := io.ReadFull(c, reply); err != nil {
			return fail(fmt.Errorf("socks5 auth reply: %w", err))
		}
		if reply[1] != 0x00 {
			return fail(errors.New("socks5 upstream auth refused"))
		}
	default:
		return fail(fmt.Errorf("socks5 greeting: method %d", reply[1]))
	}
	// CONNECT with domain-name address form (remote DNS).
	req := []byte{0x05, 0x01, 0x00, 0x03, byte(len(host))}
	req = append(req, host...)
	req = append(req, byte(port>>8), byte(port))
	if _, err := c.Write(req); err != nil {
		return fail(fmt.Errorf("socks5 connect: %w", err))
	}
	head := make([]byte, 4)
	if _, err := io.ReadFull(c, head); err != nil {
		return fail(fmt.Errorf("socks5 connect reply: %w", err))
	}
	if head[0] != 0x05 || head[1] != 0x00 {
		// As with HTTP CONNECT refusal: the proxy is alive and
		// refused the target (e.g. its DNS NXDOMAIN), so this is
		// a target failure and must not latch fail-closed.
		return fail(fmt.Errorf("%w: socks5 connect refused: reply %d", errTarget, head[1]))
	}
	// Skip bound address + port.
	var skip int
	switch head[3] {
	case 0x01:
		skip = 4 + 2
	case 0x03:
		l := make([]byte, 1)
		if _, err := io.ReadFull(c, l); err != nil {
			return fail(fmt.Errorf("socks5 bound addr: %w", err))
		}
		skip = int(l[0]) + 2
	case 0x04:
		skip = 16 + 2
	default:
		return fail(fmt.Errorf("socks5 bound addr type %d", head[3]))
	}
	if _, err := io.CopyN(io.Discard, c, int64(skip)); err != nil {
		return fail(fmt.Errorf("socks5 bound addr: %w", err))
	}
	_ = c.SetDeadline(time.Time{})
	return c, nil
}
func (d *socks5Dialer) Close() error { return nil }
func (d *socks5Dialer) kind() string { return "socks5" }

// bufferedConn preserves bytes the CONNECT response reader buffered
// past the header terminator.
type bufferedConn struct {
	net.Conn
	r *bufio.Reader
}

func (b *bufferedConn) Read(p []byte) (int, error) { return b.r.Read(p) }

// readHTTPStatus reads a status line plus headers, returning the
// numeric status code.
func readHTTPStatus(br *bufio.Reader) (int, error) {
	line, err := br.ReadString('\n')
	if err != nil {
		return 0, err
	}
	parts := strings.SplitN(strings.TrimSpace(line), " ", 3)
	if len(parts) < 2 {
		return 0, fmt.Errorf("bad status line %q", strings.TrimSpace(line))
	}
	code, err := strconv.Atoi(parts[1])
	if err != nil {
		return 0, fmt.Errorf("bad status code %q", parts[1])
	}
	for {
		h, err := br.ReadString('\n')
		if err != nil {
			return 0, err
		}
		if h == "\r\n" || h == "\n" {
			return code, nil
		}
	}
}

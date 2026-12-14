# PR4 routing: lobby-netd, single Proton slot, fail-closed

PR4 makes routing real. Every Character webview points at a stable
loopback proxy endpoint owned by `lobby-netd` (Go sidecar); the
upstream behind that endpoint hot-swaps between WireGuard, HTTP
CONNECT, SOCKS5, direct, and closed. There is no fallback path: a
failed or dropped tunnel is fail-closed until the user explicitly
retries.

## Endpoint identity

- One endpoint per Character: `127.0.0.1:<port>`, port pinned per
  Character (persisted in `roster.json`, allocated from 23100
  upward, always below the Windows ephemeral range 49152-65535 so
  an outbound connection can never squat on it).
- Exclusive bind: `SO_EXCLUSIVEADDRUSE` on Windows; no
  `SO_REUSEPORT` elsewhere (active-listener exclusive, TIME_WAIT
  rebind allowed for crash restart). A bind failure is a clean
  error; the endpoint never silently moves to another port. After a
  netd crash the host re-opens the same port with a bind-retry
  window that covers Windows TIME_WAIT drain.
- 256-bit token per Character, generated per app launch
  (`BCryptGenRandom` on Windows), held only in host memory. The
  WebView2 host answers `BasicAuthenticationRequested` only when
  the request URI is exactly this Character's loopback endpoint
  (strict whitelist of the two canonical forms), so a website 401
  can never receive the token. netd checks the token before any
  dial: missing or wrong token is `407` with no upstream attempt.
  Background WebView2 service CONNECTs never present the token
  (Spike 01 finding) and therefore fail closed at `407` instead of
  bypassing the tunnel.

## Upstreams

- WireGuard: wireguard-go device over a gVisor netstack TUN, inner
  MTU 1200 so outer UDP datagrams stay within a 1280 path MTU
  (measured max 1232 bytes in tests). Hostnames resolve through
  the tunnel's DNS servers inside the netstack (remote DNS); the
  WireGuard endpoint must be an IP literal, because resolving an
  endpoint hostname locally would leak.
- HTTP CONNECT and SOCKS5: the target hostname is passed through
  unresolved (CONNECT authority / SOCKS5 domain form), so DNS
  resolution happens at the upstream.
- Direct: only ever an explicit user route choice, never a
  fallback.
- Closed: the default for every new Character (standby, zero
  traffic) and the latched state after any upstream failure.

## Single-slot Proton invariant

Exactly one Proton WireGuard config may hold the slot
(`netd/slot.go`):

- Standby configs construct nothing: zero sockets, zero
  handshakes, zero keepalives, zero health checks.
- Lazy connect: acquiring the slot builds the dialer; the device
  and socket exist only after the first dial.
- Refcount: Characters sharing one config share one tunnel; it
  lives until the last holder releases.
- Disconnect-before-switch: a different config stays standby
  (closed endpoint) until the previous tunnel is fully closed,
  including the idle grace (60 s after the last release).
- Generation counter: every ownership change bumps the
  generation; endpoints refuse to dial, or keep a just-dialed
  connection, under a stale generation.
- Idle timeout disconnects the tunnel and frees the slot.

No real Proton credentials exist in the repo or tests; WireGuard
tests generate keys per run and peer with an in-process device.

## Fail-closed behavior

- Tunnel down, handshake failure, upstream refusal: CONNECT gets
  `502`, the endpoint latches closed (live connections are cut),
  state reads `fail_closed`, and later requests do not retry the
  upstream. Only the info-bar **Retry connection** action (or an
  explicit route change) installs a new route. No silent
  auto-reconnect, no direct fallback.
- Tunnel drop mid-session (stale handshake monitor): kill-switch
  cuts live tunnel connections, frees the Proton slot, and latches
  fail-closed.
- netd crash: the host respawns the sidecar, re-opens every
  account on the same pinned port with the same token, and
  re-applies stored route intent. While netd is down, webviews
  keep pointing at the dead pinned endpoint (connection refused =
  blocked) and every Character reads fail-closed.
- The info-bar alert uses the locked copy "Tunnel dropped ·
  Session paused — direct traffic blocked" on the permanent 32px
  reserve strip, with Retry as the one visible action. The sidebar
  shows the text label `Fail-Closed`; tier and routing stay two
  separate axes.

## Host integration

- `lobby-netd` ships as a Tauri `externalBin` sidecar beside the
  app. On Windows the host assigns it to a Job Object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so it cannot outlive the
  host even on a host crash.
- Control channel: NDJSON JSON-RPC over stdio with descriptor
  isolation (real stdout saved, `os.Stdout` redirected to stderr
  before anything prints).
- Route intent and credentials live in host memory only in PR4;
  pool assignment UI and vault persistence are later work. The
  `set_route` / `retry_route` host commands are the integration
  surface.

## Proof tests (CI)

`netd` tests run on Ubuntu (race) and Windows (exclusive-bind path)
in the `ci` workflow; the Spike 01 STUN/QUIC/DNS leak gate and
proxy-auth navigation harness keep running in `spike-windows`.

- `TestWrongTokenAndBackgroundConnect407` — wrong token and
  unauthenticated background CONNECT both `407`, direct target
  sees zero hits.
- `TestClosedRouteNeverDirect` — default closed route: CONNECT and
  absolute-form fail, zero direct hits.
- `TestTunnelDownFailClosedNoRetryNoDirect` — upstream dies:
  `502`, latched `fail_closed`, no silent retry, zero direct hits,
  explicit retry recovers on the same endpoint.
- `TestHandshakeFailureFailClosed` — blackholed relay: handshake
  packets visible at the relay (traffic tried the tunnel), `502`
  latched, zero direct hits, no auto-reconnect.
- `TestTunnelDropKillSwitch` — live connection cut on drop, slot
  freed, new CONNECTs blocked, explicit retry re-handshakes.
- `TestProtonSlotStandbyRefcountGeneration` — standby zero
  packets, refcount sharing, disconnect-before-switch across the
  idle grace, generation advance, stale guard refused.
- `TestWireGuardConnectRemoteDNSAndMTU` — CONNECT hostname
  resolved by in-tunnel DNS, HTTP through the tunnel, latency only
  when active, outer datagrams within 1280.
- `TestHotSwapUpstreamsStableEndpoint` — SOCKS5 domain form, HTTP
  CONNECT authority, direct, closed, all behind one pinned
  endpoint with hostname pass-through.
- `TestExclusiveBindPortPinning` and
  `TestDaemonRestartSamePortTokenAndTheft` — second bind fails,
  crash/restart rebinds same port + token, port theft is a clean
  bind error, protocol stdout stays pure NDJSON.

## Binding pre-release gate (not done in PR4)

Recorded here as a binding gate before the first release, per
Feunix: real HWND capture at 100% and 125% scaling, and a
from-zero install on Windows 10 IoT Enterprise LTSC Build 19044
(including the NSIS WebView2 bootstrapper path with the netd
sidecar present). PR4 screenshots are headless built-UI renders
and do not claim either. Signing and offline/failed-download
bootstrapper behavior remain pre-release gates as before.

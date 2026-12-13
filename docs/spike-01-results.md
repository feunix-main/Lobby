# Spike 01 Results

Date: 2026-12-13. ADR-0001 sanctioned by Feunix 2026-12-13 (amended,
no further amendments). Code: `~/workspace/lobby-engine/spike01/`
(not pushed to GitHub yet; workflow ready to push).
Toolchains installed user-local in the VM: Go 1.25.5, Rust 1.100.1
(minimal profile). VM RAM is tight (~390 MiB available at start);
`GOCACHE`/`CARGO_TARGET_DIR` live under `~/workspace/toolchains/`
because `/tmp` is a 512 MiB tmpfs that filled during race linking.

## Section 4 — netd invariants (Ubuntu): PASS (4/4)

`go vet ./... && go test -race -v -count=1 ./...` in `spike01/netd`
(wireguard-go + gVisor netstack via `tun/netstack`, MIT/Apache-2.0):

```
=== RUN   TestDescriptorIsolation
--- PASS: TestDescriptorIsolation (1.10s)
=== RUN   TestPortPinningAndTheft
--- PASS: TestPortPinningAndTheft (0.74s)
=== RUN   TestStandbyZeroPackets
    standby packets in 600ms idle window: 0
--- PASS: TestStandbyZeroPackets (0.60s)
=== RUN   TestWireGuardConnectAndMTU
    HTTP through CONNECT proxy + WireGuard tunnel: ok
    inner MTU 1200, max outer UDP datagram observed: 1232 bytes (outer path MTU 1280)
--- PASS: TestWireGuardConnectAndMTU (0.04s)
PASS ok lobby/spike01/netd 3.526s
```

- Descriptor isolation: daemon keeps real stdout as protocol writer and
  repoints `os.Stdout` to stderr at startup; a stray `fmt.Println`
  between two pings does not corrupt the NDJSON stream (test parses
  every stdout line as JSON).
- Port pinning: kill + restart rebinds the same loopback port with the
  same 256-bit token; wrong token gets 407, not a tunnel; simulated
  port theft returns a clean `bind:` error, never a silent port move.
- Standby zero packets: standby config holds no device/socket; counting
  UDP sink at the endpoint address observed 0 packets in 600 ms idle.
- WireGuard + CONNECT: two in-process peers (10.0.0.1/10.0.0.2, inner
  MTU 1200), HTTP served inside peer B's netstack, fetched through the
  token-guarded CONNECT proxy dialing via peer A's netstack.
- MTU: 4000-byte UDP payload echoed through the tunnel; largest outer
  datagram observed 1232 bytes (1200 inner + 32 WireGuard overhead),
  inside the 1280 outer MTU. Inner MTU 1200 default confirmed safe.

Honest limitation: this VM's sandbox rejects UDP loopback `sendto`
with EPERM (verified with a plain Python socket, not just Go), so the
peer transport in the test is an in-memory `conn.Bind` pair with a
size-recording relay instead of real UDP sockets. The WireGuard
handshake, netstack TCP/UDP, CONNECT proxy, and outer-size accounting
are all real; only the outer socket is substituted. Production
Windows uses real UDP; the CI workflow also runs `go test -race` on
windows-latest. A real-UDP loopback variant should be added when the
test runs somewhere UDP is permitted.

## Section 1 — Child webview + COM hooks: SCAFFOLDED, NOT YET MEASURED

`spike01/tauri-spike/` contains the spike app: Tauri v2 `unstable`
multi-webview, all create/destroy commands `async fn`, all Tauri/COM
types confined to `src-tauri/src/webview_host.rs`, 14 child webviews
with separate `data_directory` and per-account
`--proxy-server=http://127.0.0.1:<port>` (ports from 23100, outside the
Windows ephemeral range), runtime `cast()` to `ICoreWebView2_3` /
`ICoreWebView2_19` logged to stderr behind `cfg(windows)`,
`BasicAuthenticationRequested` answering the token only on exact
loopback-endpoint URI match, airspace hide via `show()`/`hide()`,
square account area inset after the 272px sidebar + 32px reserve
strip, NSIS `downloadBootstrapper` for the WebView2 Runtime on LTSC.

Verified on Linux: `rustfmt` parses/formats both Rust files;
`tauri.conf.json` is valid JSON; dependency resolution pins
tauri 2.13.1 + wry 0.58.2 + webview2-com 0.39.1 + windows 0.62.2
(COM pins match what wry resolves — the ADR coupling rule).
`cargo check` on the Linux host fails at `gdk-sys` (no GTK/WebKitGTK
system libraries in the VM) before reaching our code, so host compile
is NOT evidence either way. Runtime cast, airspace, geometry at
100%/125%, and the LTSC install check remain unmeasured until the
workflow runs on windows-latest / Feunix's laptop.

`spike01/.github/workflows/spike01-windows.yml` is ready to push:
windows-latest, netd race tests, clippy, NSIS build, runtime COM cast
smoke asserting the cast log lines, artifact upload. Actions still
need SHA pinning before first push (marked TODO in the file, ADR rule).

## Section 2 — RAM benchmark: NOT MEASURED

No numbers yet. Requires windows-latest smoke + the real machine
(Lenovo 82XA, N100, 7.7 GB): runtime version + idle baseline, settle
time, repeat runs, summed `PrivateUsage` per tier under the
1 Active + max 2 Warm cap, browser/GPU overhead separated from
renderer, telemetry poll cost. The 0.8–1.5 GB range stays a hypothesis.

## Section 3 — Leak gates: PARTIAL (code only)

Browser args `--disable-quic` + WebRTC flag are wired in
`webview_host.rs`. Preferences pre-write, STUN/QUIC leak test, DNS
canary, and `NewWindowRequested` behavior are not yet implemented or
measured; the workflow carries an explicit non-blocking placeholder
step so the gate is visible, not silently absent.

## Exit criteria status

- Section 4 evidence: complete (above), with the UDP-sandbox caveat.
- Sections 1–3: scaffold + CI ready; measurements pending a push to
  `feunix-main/Lobby` (needs Feunix go-ahead; nothing pushed yet) and
  a run on Feunix's laptop for RAM/LTSC numbers.
- No ADR-0001 amendment is forced by the evidence so far. Inner MTU
  1200 and the stdio/port-pinning/standby invariants held under test.
- Go/no-go for product code: not yet — waits on Windows measurements.

## Windows CI update (2026-12-13, windows-latest)

Pushed to `feunix-main/Lobby` main with Feunix approval. Actions pinned
by full SHA (checkout, rust-toolchain stable, setup-go, upload-artifact).
Git HTTPS auth with the Vault surrogate was rejected, so commits were
created through the GitHub Git Data API with the surrogate helper.

- Run 49086287974 (c6479c7): FAIL at netd race tests on Windows —
  daemon binary built without `.exe` suffix
  (`executable file not found in %PATH%`). Standby + WireGuard/MTU
  tests passed. Fixed in spike_test.go (runtime.GOOS suffix).
- Run 49086744970 (b77d902): netd race PASS on Windows; clippy FAIL —
  `icons/icon.ico` missing for tauri-build Windows resource. Fixed
  with a minimal generated icon.
- Run 49087192581 (bc29651): clippy FAIL —
  `BasicAuthenticationRequestedEventHandler` not in scope and no
  `add_BasicAuthenticationRequested` on `ICoreWebView2` (it lives on
  `ICoreWebView2_10`; handler type is at the webview2-com crate root).
  Fixed both.
- Run 49087612220 (9a5659b): netd race PASS, clippy PASS, NSIS build
  PASS; runtime smoke FAIL — `spawn_accounts` was never invoked and
  the release build used the windows subsystem, so no cast evidence
  reached stderr. Fixed: setup hook spawns accounts, spike build
  keeps the console subsystem.
- Run 49089425432 (ae140b7): **SUCCESS, all steps green**
  https://github.com/feunix-main/Lobby/actions/runs/49089425432
  - netd invariants (race) on Windows: 4/4 PASS.
  - clippy --all-targets -D warnings: PASS.
  - NSIS build (WebView2 downloadBootstrapper): PASS; artifact
    `spike01-nsis` 1,845,489 bytes.
  - Runtime COM cast smoke: PASS with evidence — log shows
    `cast ICoreWebView2_3 ok` x15 and `cast ICoreWebView2_19 ok` x15
    (main webview + 14 account child webviews),
    `SetMemoryUsageTargetLevel(Low) -> Ok(())`,
    `add_BasicAuthenticationRequested -> Ok(())`, and
    `spawned 14 account webviews`.
  - STUN/QUIC step remains the explicit non-blocking placeholder.

Still NOT measured: 14-environment RAM (runner + Feunix laptop),
airspace/geometry visual QA at 100%/125%, LTSC 19044 install without
preinstalled WebView2 Runtime, STUN/QUIC/DNS leak gates,
NewWindowRequested behavior. No ADR-0001 amendment forced so far.

## RAM + leak harness (2026-12-13, windows-latest) — MEASURED

Harness in `spike01/tauri-spike/src-tauri/src/harness.rs`, gate step
replaces the placeholder; CI fails on leak (exit code). Page per
account: local heavy page on 127.0.0.1 (24 MiB JS heap + 6000 DOM
rows + canvas), no external logins. Metric: summed PrivateUsage of
each account browser process tree (BrowserProcessId + one
CreateToolhelp32Snapshot map + GetProcessMemoryInfo), 6 processes
per account (browser root ~29-34 MiB, descendants ~90-111 MiB).
WebView2 runtime 158.0.4370.61. Two passes per phase, stable
within ~8 MiB total.

| Phase | Accounts MiB | Host MiB | Main chrome MiB |
|---|---|---|---|
| Baseline chrome only | 0 | 5.3 | 86.7 |
| All 14 Normal pass1/pass2 | 1911 / 1919 | 8.1 | 89 |
| 1 Active + 2 Warm(Low) + 11 Suspended pass1/pass2 | 1767 / 1767 | 8.0 | 86 |
| 11 Discarded (closed), 1 Active + 2 Warm | 385 | 7.9 | 87 |

Per account: Normal ~131-145 MiB; Warm ~127-130; Suspended
(IsSuspended=true verified, TrySuspend completed ok) ~121-130.
Suspend saves only ~10 MiB/account vs Normal; the environment
overhead dominates. Discard is the real lever: 1 Active + 2 Warm
+ chrome + host = ~480 MiB total. The 1 Active + max 2 Warm cap
holds comfortably IF the rest are Discarded, not merely Suspended;
14 live environments = ~2.0 GiB total, too much beside other apps
on 7.7 GB. ADR implication: lifecycle default for idle accounts
should be Discard (profile on disk, reload on switch), Suspended
only as a short grace tier. windows-latest is not Feunix's N100
LTSC laptop; real-machine number still pending.

Leak gate (run 49099696004, commit 3ee88a0, SUCCESS; also
49098995867): WebRTC ICE candidates [] (none gathered under
disable_non_proxied_udp flag + pre-written Preferences), no
non-loopback UDP endpoints owned by browser process trees, DNS
canary hostname arrived at the token-guarded CONNECT proxy
(407 then authenticated GET), HTTPS canary arrived as TCP CONNECT
under --disable-quic (no HTTP/3 server in harness; method limit),
window.open fired NewWindowRequested and was handled in-account
(no system browser). Finding: WebView2 background service CONNECTs
(config.edge.skype.com, edge.microsoft.com) reached the proxy but
never presented the token (41x 407, no authenticated retry) while
page fetch auth worked; product must verify proxy auth on real
site navigation and background requests before relying on it.

## Proxy-auth navigation (2026-12-13, windows-latest) — PASS

Run 49105995264 (commit 3ec9aaa) SUCCESS, all gates green
(netd race, clippy -D warnings, release build, RAM + leak +
proxy-auth harness). Two earlier runs failed clippy only
(unused mut; chunks_exact lint), one harness run exposed report
routing bugs (Private Network Access blocked page->loopback report;
WebSocket tunnels via CONNECT, not absolute-form) — fixed in
harness, not product findings.

Method: local HTTP origin on 127.0.0.1 behind fake
*.lobby-spike.invalid hostnames; per-account token proxy forwards
absolute-form requests and tunnels CONNECT. No TLS origin; HTTPS
evidence is the authenticated CONNECT itself. WebView2 runtime
158.0.4370.61.

Token presented (proxy log OK) for every class: top-level
navigation, 302 redirect chain to a second hostname, subresource
script + img, fetch, XHR, POST with body echoed intact
(post-echo:post-body-42), WebSocket (CONNECT tunnel to origin
port, upgrade + echo msg:ws-echo:ping-auth), HTTPS CONNECT
canary. Negatives: wrong token rejected 407; origin 401 Basic
challenge returned status 401 to the page and the proxy token
never appeared in any origin Authorization header
(proxy_token_leaked=false on all origin requests) — strict URI
validation in BasicAuthenticationRequested holds.

Background services: 43 proxy 407s, 0 authenticated, from
WebView2 background CONNECTs (config.edge.skype.com,
edge.microsoft.com, nav-edge.smartscreen.microsoft.com) — they
never present the token. Product implication: background service
traffic cannot traverse the token proxy; it must be blocked or
allowed to fail closed, never bypassed direct. Page/navigation
traffic is unaffected.

RAM this run (repeat): 14 Normal 1921.7/1926.9 MiB; 1 Active +
2 Warm + 11 Suspended 1774.5/1774.0; 11 Discarded 334.9.
Consistent with the Discard-as-default-idle amendment recorded
in ADR-0001 (385 vs 1767 MiB in run 49099696004).

Still pending: Feunix LTSC 19044 laptop installer test + real
RAM number, airspace/geometry QA 100%/125%.

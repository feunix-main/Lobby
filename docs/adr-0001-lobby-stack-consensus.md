# ADR-0001: Lobby Stack & Invariants

Status: Accepted — sanctioned by Feunix on 2026-12-13 as amended, without
further amendments.
Date: 2026-12-12; amended 2026-12-13 to record the resolved Lobby · Clean
Test (v31) technical rules and the corrected target OS; sanctioned by Feunix
on 2026-12-13.
Project: `feunix-main/Lobby` (public, MIT, 100% clean-room)

## Decision

| Layer | Decision |
|---|---|
| Target OS | Feunix's daily laptop: Windows 10 IoT Enterprise LTSC Build 19044 x86_64 (corrected 2026-12-13; do not assume Windows 11). WebView2 Evergreen Runtime must not be assumed preinstalled on LTSC — the NSIS installer bootstraps it. macOS/Linux only if they cost no Windows quality or maintenance |
| Shell | Tauri v2.13 (Rust + Web UI), direct WebView2 COM hooks via `with_webview`, single adapter `webview_host.rs`, async commands for create/destroy webview |
| v31 geometry (hard rules, Zen–Lux resolved 2026-12-13) | Account WebView2 HWND stays square, inset inside the Paper B frame — never clipped to the frame radius. All specs in DPI logical px, visual QA at 100% and 125% scaling. Permanent 32px info-bar reserve-strip (no dynamic push-down reflow, no HTML overlay). Native chrome scrollbar (`::-webkit-scrollbar`); account-page scrollbar belongs to the site. Frosted material without `backdrop-filter`. Dropdowns only in chrome views. Feasible as-is: fixed 272px sidebar, full-area chrome views, nav history, all state invariants. Lux finalizes `DESIGN.md` v7.0.0 + `tokens.css` carrying these rules; Zen reviews briefly, then implementation order + PR visual QA P0–P3 are locked |
| UI | React 19 + TypeScript strict + Vite + Tailwind v4 + Biome, pnpm 11+; zero-overlap chrome; Settings/Pools/Logs as full-area tabs with account webview `IsVisible=false` (no resize/reflow, no snapshot). No `dip/cmdk`, hotkeys, or command palette (Feunix, 2026-12-12): all actions visible in UI, native HTML Tab/Enter/Escape only. Sidebar fixed 272px in v1 (no collapse); flat chrome, no blur/layered shadows/expensive animation. `sonner` toasts locked bottom-left inside the 272px sidebar (1 line + max 1 action, container inside sidebar region, not a full-viewport fixed portal); account menus/dropdowns/tooltips open upward or stay within sidebar width; all confirmations (Proton Free slot kick, system-browser link, account deletion, vault export/import) are full-area chrome views, no floating modal |
| Accounts | 1 WebView2 environment + 1 `data_directory` per account; lifecycle Normal -> Low (`MemoryUsageTargetLevel`) -> `TrySuspend` -> Discarded. Hardware target: Lenovo 82XA, Intel N100 (4C/4T), 7.7 GB RAM; cap 1 Active + at most 2 Warm; idle default is Discarded (profile on disk), Suspended only as a short grace tier — see empirical amendment 2026-12-13 below |
| Telemetry | Per-account RAM polled every 5s: each `CoreWebView2` `BrowserProcessId`, one `CreateToolhelp32Snapshot` to map the process tree, sum `PrivateUsage` via `GetProcessMemoryInfo` (not `WorkingSetSize`, which double-counts shared pages; not a Job Object per environment, whose accounting is peak-only and child assignment unreliable; not PDH, query overhead). Latency reported only for the Active Tunnel; standby pool returns `null` with zero traffic |
| Local proxy | HTTP CONNECT on `127.0.0.1:<port>` outside the Windows ephemeral range (49152-65535), 256-bit token via 407 / `BasicAuthenticationRequested` with URI validation, `SO_EXCLUSIVEADDRUSE` (never `SO_REUSEADDR`), port pinning across `lobby-netd` restarts, token not rotated on daemon restart |
| Network daemon | Monorepo `netd/` in Go: `wireguard-go` (MIT) + gVisor `netstack` (Apache-2.0), inner MTU 1200, hot-swap upstream (WireGuard / HTTP / SOCKS5 / direct) behind a stable loopback endpoint |
| IPC | stdio NDJSON JSON-RPC (stdout descriptor isolated at daemon start), Windows Job Object `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, `tauri-plugin-single-instance` registered first |
| Proton invariant | 1 active WireGuard connection per free account: standby = zero socket/handshake/keepalive/health-check; lazy connect, refcount, disconnect-before-switch, generation counter |
| Leak gate | `--disable-quic` + WebRTC flag + pre-written `webrtc.ip_handling_policy=disable_non_proxied_udp` in profile Preferences + STUN/QUIC leak test in CI; `NewWindowRequested` always `Handled=true`, popups stay in the same account environment/proxy |
| Storage/secrets | SQLite WAL via `rusqlite` (bundled); DPAPI file vault + passphrase export (Argon2id + ChaCha20) for migration/backup |
| Updater | `tauri-plugin-updater` (minisign Ed25519), NSIS + `latest.json` on GitHub Releases; publishing the draft release is the Feunix approval gate |
| CI | Ubuntu: cargo/go/biome/vitest/cargo-deny/go-licenses/pnpm license check; Windows: clippy, runtime COM `cast()` test, STUN/QUIC leak test, Playwright CDP smoke; CodeQL (rust, go, javascript-typescript, actions), Dependabot atomic `tauri-ecosystem` group, all actions pinned by SHA |

## Rejected alternatives (with reason)

- Electron / CEF: bundle and RAM cost, no suspend API, Chromium patch burden.
- .NET 10 + WPF: blind UI development from the Ubuntu VM, self-contained footprint, no trimming path.
- Wails v3: `WebviewUserDataPath`/`AdditionalBrowserArgs` are app-level for all windows; no per-account data directory, per-account proxy, or raw `ICoreWebView2` handle.
- sing-box / mihomo: GPL-3.0, incompatible with bundling in an MIT product.
- SOCKS5 local endpoint: Chromium/WebView2 supports no SOCKS5 authentication and ignores inline credentials; HTTP CONNECT keeps DNS remote and supports 407 token auth.
- Named Pipe IPC: local attack surface and DACL complexity; stdio gives EOF death detection and identical Linux/Windows tests.
- Velopack + custom Ed25519 layer: manifest/package mismatch (TOCTOU) risk; integrated minisign verification preferred.
- Single-environment named profiles (`profile_identifier`): deferred post-v1; proxy-auth cache isolation between profiles is undocumented, and Tier 3+4 lifecycle bounds RAM without it. Revisit only if real 14-environment RAM benchmarks exceed budget on Feunix's laptop.
- Credential Manager for secrets: 2,560-byte per-entry limit and vault clutter; DPAPI file vault instead.
- `dip/cmdk` / hotkeys / command palette: Feunix does not use them; visible UI actions + native accessibility only.
- Sidebar collapse in v1: even snap-collapse forces a full web-app reflow and doubles toast/menu/tooltip layout states; fixed 272px first.

## Mandatory corrections carried into implementation

1. Release ownership: release-please owns version/changelog/tag/draft; tauri-action runs in the same workflow after it, targeting the existing `releaseId`, only building/signing/uploading. `extra-files` must cover `tauri.conf.json`, `Cargo.toml`, `ui/package.json`.
2. License gates cover all three ecosystems (cargo-deny, go-licenses, pnpm), not Rust only. TruffleHog is CI tooling only, never vendored.
3. Actions pinned by SHA; harden-runner starts `egress-policy: audit`, `block` on the release job holding the signing key.
4. Daemon restart: confirm old `lobby-netd` fully exited before spawning a replacement (protects the Proton 1-slot), replay desired state idempotently with generation counter, backoff max 3/minute then circuit-breaker with a clear UI error. Bind failure means the port was taken: mark the account for clean reload to a new port, never silently move ports.
5. Sleep/roaming recovery: hidden top-level window for `WM_POWERBROADCAST`, recover on `PBT_APMRESUMEAUTOMATIC`, `RegisterSuspendResumeNotification` for Modern Standby, `NotifyIpInterfaceChange` with debounce; re-resolve endpoint, force rehandshake, verify fresh handshake — active tunnels only, standby untouched.

## Empirical amendment 2026-12-13 (Spike 01 RAM, windows-latest)

Measured on windows-latest (WebView2 runtime 158.0.4370.61, summed
PrivateUsage per account process tree, local heavy page, two passes;
run 49099696004). Not Feunix's N100 LTSC laptop — real-machine number
still pending, but the tier ordering is decisive:

- All 14 Normal: 1911/1919 MiB. 1 Active + 2 Warm (Low) + 11
  Suspended: 1767 MiB. 11 Discarded, 1 Active + 2 Warm: 385 MiB
  (~480 MiB including main chrome + host).
- Suspend saves only ~10 MiB/account vs Normal (Suspended ~121-130
  MiB, Normal ~131-145 MiB); environment overhead dominates.
- Lifecycle amended: idle accounts default to Discard (close
  controller, profile on disk, reload on switch). Suspended is a
  short grace tier only, never the resting state for the pool.
  Cap stands: 1 Active + max 2 Warm.

## Empirical risks (not settled by debate)

- RAM of 14 separate WebView2 environments on Feunix's N100 LTSC
  laptop (windows-latest numbers above; laptop install/RAM pending).
- Real-world effectiveness of WebRTC controls in current WebView2 Evergreen.
- Tauri unstable child-webview API behavior on Windows (deadlock, airspace, bounds).

Each has a CI gate above; none should be claimed solved before measurement.

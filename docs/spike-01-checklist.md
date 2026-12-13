# Spike 01 Checklist (ADR-0001 sanctioned by Feunix 2026-12-13; credentials done 2026-12-13)

Goal: answer the three empirical risks before product code. No product features,
no public naming, no release, no paid cost without Feunix approval.

## 0. Preconditions

- [x] Feunix sanctions ADR-0001 as amended 2026-12-13, without further
      amendments (2026-12-13). Spike 01 is open.
- [x] Ark Brain + GitHub credentials installed through the secure flow
      (2026-12-13: `custom.ark-brain` verified via `GET /api/brief`,
      `custom.github-lobby` verified reading the public MIT repo).
- [x] Repo state confirmed 2026-12-13: `feunix-main/Lobby` public, MIT,
      branch `main`. Nothing pushed; no production code before the v31
      confirmation with Lux — which resolved 2026-12-13 (all five technical
      adjustments agreed, thread resolved with a decision summary for Eva).
- [ ] Lux's final `DESIGN.md` v7.0.0 + `tokens.css` received and briefly
      reviewed by Zen (parallel track; locks implementation order + PR
      visual QA P0–P3, does not block the empirical spike measurements).

## 1. Child webview + COM hooks (windows-latest)

- [ ] Tauri v2 app with the `unstable` multi-webview feature, all create/destroy
      commands `async fn`, all Tauri types confined to `webview_host.rs`.
- [ ] Create 14 child webviews, each with its own `data_directory` and
      `--proxy-server=http://127.0.0.1:<port>` argument.
- [ ] Runtime `cast()` to `ICoreWebView2_3` (`TrySuspend`/`Resume`) and
      `ICoreWebView2_19` (`SetMemoryUsageTargetLevel`) — compile success is
      not evidence; log the runtime result.
- [ ] `BasicAuthenticationRequested` handler answers only when the request URI
      equals that account's loopback endpoint; verify a website 401 never
      receives the proxy token.
- [ ] Airspace check: full-area Settings tab hides the account webview
      (`IsVisible=false`) with zero resize of the underlying page.
- [ ] Airspace check: `sonner` toast, account menu/dropdown, and tooltip all
      render fully inside the fixed 272px sidebar (toast bottom-left, 1 line
      + max 1 action); nothing overlays the account webview. Confirmations
      are full-area chrome views, no floating modal.
- [ ] v31 geometry check (hard rules resolved with Lux 2026-12-13): account
      HWND square and inset inside the Paper B frame, never clipped to the
      frame radius; layout in DPI logical px verified at 100% and 125%
      scaling; permanent 32px info-bar reserve-strip with zero push-down
      reflow; native chrome scrollbar; dropdowns only in chrome views;
      frosted material without `backdrop-filter`.
- [ ] LTSC install check: on Windows 10 IoT Enterprise LTSC Build 19044
      without a preinstalled WebView2 Evergreen Runtime, the NSIS installer
      bootstraps the runtime and the app starts clean (no admin/UAC assumed).

## 2. RAM benchmark (windows-latest smoke + Feunix laptop for the real number)

Real-number machine: Lenovo 82XA, Intel N100 (4C/4T), 7.7 GB RAM.

- [ ] Load a representative heavy web app in each account.
- [ ] Record the WebView2 Evergreen runtime version and an idle baseline
      (chrome only, no account webviews) before loading accounts; let each
      tier settle before measuring, and repeat the run so a single noisy
      sample never decides the Warm cap.
- [ ] Measure summed `PrivateUsage` (private commit, not `WorkingSetSize`)
      per tier under the confirmed cap: 1 Active
      (Normal), at most 2 Warm (Low), rest Suspended (`TrySuspend`) or
      Discarded. Only raise the Warm cap if these numbers prove room.
- [ ] Verify per-account RAM telemetry: 5s poll, `BrowserProcessId` +
      one `CreateToolhelp32Snapshot` + summed `PrivateUsage`
      (`GetProcessMemoryInfo`); cross-check against Task Manager and confirm
      poll cost is negligible on the N100. Standby latency must be `null`.
- [ ] Record browser/GPU process overhead per environment separately from
      renderer memory — Suspended is not 0 MB.
- [ ] Compare against the 0.8-1.5 GB target range from Proposal v1; that range
      is a hypothesis to test, not a promise. Budget decision stays with Feunix.
- [ ] Only if budget is exceeded: reopen the named-profiles experiment, gated
      on proving proxy-auth attribution never crosses profiles (Fetch,
      WebSocket, Service Worker).

## 3. Leak gates

- [ ] Pre-write `webrtc.ip_handling_policy=disable_non_proxied_udp` into each
      profile's Preferences before first environment creation, plus
      `--disable-quic` and the WebRTC flag via additional browser arguments.
- [ ] STUN test page must show no non-proxied UDP candidate; QUIC must fall
      back to TCP through the CONNECT tunnel.
- [ ] DNS resolution happens at the proxy (hostname in CONNECT), verified by
      a canary hostname that only the upstream resolver sees.
- [ ] `NewWindowRequested`: OAuth-style popup opens in the same account
      environment/proxy with opener intact; `target="_blank"` opens a tab in
      the same account; nothing opens system Edge automatically.

## 4. netd invariants (Ubuntu VM, no Windows needed)

- [ ] stdio NDJSON: stdout pollution from a stray `fmt.Println` cannot corrupt
      the protocol stream (descriptor isolation test).
- [ ] Two in-process WireGuard peers: handshake + HTTP through CONNECT proxy.
- [ ] Standby Proton config produces zero packets (assert no socket, no
      handshake, no keepalive, no health check).
- [ ] Port pinning: kill and restart the daemon; same port rebinds, token
      unchanged, in-flight account session survives; simulated port theft
      surfaces a clean-reload state instead of silent port move.
- [ ] MTU: inner 1200 default; oversized packet behavior verified against a
      1280 outer MTU path.

## Exit criteria

- [ ] Written results for sections 1-4 with raw measurements, pass/fail per
      item, and any ADR-0001 amendments the evidence forces.
- [ ] Go/no-go for product code goes back to Feunix with the numbers.

# Pre-release gates (binding, after PR5)

PR5 completes the five-PR plan (shell, roster/tier, chrome
views, routing, edge states). None of the gates below is
claimed done by PR5, by CI, or by the headless QA screenshots
in `docs/qa/pr5/`. Each one is binding before the first
release and must not be deferred past it.

## Unproven gates

1. **Live HWND capture at 100% and 125%.** Real window captures
   on Windows (not Edge-headless renders of the built UI):
   square HWND inset with no `SetWindowRgn` clipping, logical
   pixel DPI tolerance, moat/airspace alignment, grain/fringe
   carried from headless QA judged on the real HWND, and
   hover/focus of the info-bar Retry connection action.
2. **LTSC install from zero.** Install the product NSIS build
   on Windows 10 IoT Enterprise LTSC Build 19044 x86_64 with no
   preinstalled WebView2 Runtime, no admin, and no UAC prompt;
   the `downloadBootstrapper` path must bring the runtime up
   and the app must start clean.
3. **Offline / failed-download bootstrapper behavior.** The
   same install with no network: the failure must read clearly
   (runtime-missing copy, addendum A5) and never leave a
   half-installed app or a white screen. Decide
   `downloadBootstrapper` versus `offlineInstaller` from this
   evidence.
4. **Signing.** Authenticode code signing for the
   installer/executable is still absent. The updater minisign
   keypair exists (below) and releases are signed for the
   updater; that is not Authenticode signing.
5. **Grain veil visibility.** The v31 grain veil is not visible
   due to double attenuation in the tokens. Making it visible
   needs a Lux token amendment plus a Feunix decision; PR5 does
   not touch `tokens.css` (canonical 7653 B, sha256
   `ee714375320f62aaa9538e7cc285889b851b0af0358c3d822f2cdd1db045640e`).
6. **Live tier/routing behavior.** Live HWND tier switching,
   real TrySuspend/Low RAM effect, and the runtime-missing
   view reached from a genuinely missing runtime (the main
   webview itself needs the runtime, so the NSIS bootstrapper
   is the primary mechanism and the in-app view is the
   host-reported surface).

## Updater signing key: active since 0.2.0

The updater minisign keypair was generated on 2026-12-16 with
Feunix's approval to activate auto update. The public key is in
`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`,
`bundle.createUpdaterArtifacts` is `true`, and the private key
plus its password live only as GitHub Actions secrets
`TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` on `feunix-main/Lobby`.
They are never committed. There is no second backup copy: if
the Actions secrets are lost, existing installs can no longer
verify updates and one manual install with a new key is needed
again.

Releases publish only through `.github/workflows/release.yml`
on a version tag matching `tauri.conf.json`: it builds the NSIS
installer on windows-latest, signs the updater artifact, and
publishes the installer, its `.sig`, and `latest.json` to
GitHub Releases, matching the configured endpoint. Ordinary CI
builds use `--no-sign` and never see the signing secret.

The first build carrying the public key must be installed
manually once; auto update works from that build to later
releases. Minisign verification is mandatory and there is no
install-anyway path.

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
4. **Signing.** Code signing for the installer/executable and
   the updater minisign keypair (below). No signing keys exist
   yet; nothing is signed and no release is published.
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

## Updater signing key: exact step for Feunix

The updater code path is wired (`tauri-plugin-updater`,
minisign verification mandatory, check/download/install UI
states, no install-anyway path), but `plugins.updater.pubkey`
in `src-tauri/tauri.conf.json` is intentionally empty and no
keypair has been generated or stored. Before the first
release, Feunix (key owner) runs, on a trusted machine:

```text
pnpm dlx @tauri-apps/cli@2 signer generate -w ~/.tauri/lobby.key
```

Then:

1. Put the generated public key string into
   `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`
   (the `.pub` file content) and set
   `bundle.createUpdaterArtifacts` to `true` in the same file.
2. Store the private key file content and its password as
   GitHub Actions secrets `TAURI_SIGNING_PRIVATE_KEY` and
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` on
   `feunix-main/Lobby`. Never commit the private key.
3. Publish releases only through the approved release flow so
   `latest.json` and the signed NSIS artifact land on GitHub
   Releases, matching the configured endpoint.

Until step 1 lands, update checks fail closed into the
"Update tidak terverifikasi — tidak dipasang." state and
nothing is downloaded or installed.

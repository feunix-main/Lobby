# PR5 edge states

Implementation of `docs/design/EDGE-STATES.md` sections 1-9
with addendum A1-A5 folded into that document as sections
11-15 (copy verbatim). The pre-addendum file was 9135 B,
sha256
`3760dcbc154626109d7f3d7f91b4743a1264ca48f5646034516f8c32f6dcbfe8`;
with the addendum folded in it is 11890 B, sha256
`73a816d0221ffb788162a8fb573b92be73aefb3b2f9eb5d3172219c9b198eed2`.
`tokens.css` is untouched (canonical 7653 B, sha256
`ee714375320f62aaa9538e7cc285889b851b0af0358c3d822f2cdd1db045640e`,
CI hash assertion unchanged).

## Surfaces

- Runtime missing (section 9 / A5): full-area view with
  missing, installing, failed, and offline states. The NSIS
  `downloadBootstrapper` is the primary mechanism; the
  in-app install action downloads the Microsoft Evergreen
  bootstrapper with the inbox `curl.exe` and runs it
  silently, and a download failure reads as the offline copy.
- Tunnel dropped (section 4): locked info-bar alert plus the
  full-area fail-closed view ("Koneksi Character terputus
  dengan aman"), actions Coba sambungkan lagi / Pilih config
  lain / Tutup Character. Retry is the only trigger of new
  traffic; no silent auto-reconnect, never Direct.
- Warm cap (section 1): an explicit third Warm asks first in
  a full-area view naming both Warm Characters with RAM; no
  automatic LRU choice on this path. Select-path demotions
  still notify in the info-bar strip.
- Pool import (section 2): real `.conf` file read, atomic,
  safe cause only, duplicate state with Lihat config / Impor
  sebagai salinan, Pilih file lain / Batal. A failed config
  never reaches Standby and triggers no traffic.
- Vault (section 3 / A3 / A4): export passphrase + repeat
  with inline errors; import replace confirmation naming
  counts; passphrase error is the single section-3 message,
  rate-limit copy after three attempts with the button
  disabled and the reason readable.
- Leak-check (section 5): failed / unverified / passed are
  three distinct labels with a micro-diamond; unverified is
  never shown as safe and no real IP appears on the surface.
- Updater (section 6): available / downloading with percent
  / verification-failed / ready-to-restart on the Settings
  surface, mirrored as a single-action info-bar state while
  Settings is closed. `tauri-plugin-updater` minisign
  verification is mandatory; there is no install-anyway path
  and restart is never automatic. No signing keys exist yet:
  see `docs/pre-release-gates.md` for the exact Feunix step.
- Empty roster and search (section 7): first run and
  all-removed share the empty state with visible recovery;
  the host no longer fabricates a seed Character. Search
  with no match shows the section-7 line plus Bersihkan
  pencarian.
- Wake (section 8): Membuka <nama>… row label and calm
  full-area surface; failure is a full-area error with Coba
  lagi / Kembali ke daftar and never marks the Character
  Active.
- Confirmations (A1 kick slot, A2 external link, remove):
  full-area, initial focus on Batal, Escape cancels. The
  host intercepts `NewWindowRequested`, emits the URI to
  chrome, and only the explicit "Buka di browser sistem"
  click opens the system browser (http/https only).
- Network offline: info-bar state "Network offline ·
  Sessions paused — direct traffic blocked" with one Retry
  connection action; priority is fail-closed, offline,
  updater, then demotion notice, always one line and at most
  one action on the permanent 32px reserve strip.
- Info-bar actions have visible hover and focus states with
  a constant border, so the strip never pops or reflows.

## Carried notes

- "Direct Direct" pool label fixed: the row now reads
  "Direct · No proxy".
- Archive RAM baseline is 231 MiB in the preview seed.
- Two-axis label proposal for Lux: tier axis (Active / Warm
  / Suspended / Discarded) versus route axis. Suspended
  reads "Route paused" and Discarded reads "Route off"
  instead of "Proton Standby", because neither holds the
  single Proton slot nor sends packets; "Proton Standby" is
  reserved for Active/Warm Characters whose assigned config
  waits with zero traffic and latency null. Fail-Closed
  overrides every tier.
- Grain veil untouched; grain/fringe are carried to the
  real-HWND pre-release gate.

## Not claimed

Headless screenshots in `docs/qa/pr5/` prove layout and copy
only. Live HWND capture at 100%/125%, LTSC install from
zero, offline bootstrapper behavior, and signing remain
binding pre-release gates in `docs/pre-release-gates.md`.

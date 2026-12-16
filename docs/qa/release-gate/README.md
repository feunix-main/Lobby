# Release-gate CI evidence

Real-window evidence from `.github/workflows/release-gate.yml`
on a GitHub-hosted `windows-latest` runner. This is CI
evidence only. It is not Windows 10 IoT Enterprise LTSC
Build 19044 evidence, and nothing here closes the LTSC gates
in `docs/pre-release-gates.md`.

Method: the workflow builds the product NSIS installer
(WebView2 `downloadBootstrapper`) in one job, then installs
it silently on a second, clean runner with the Microsoft
bootstrapper download hosts blocked by hosts entries
plus an outbound firewall rule on the pre-resolved
addresses (verified by a TCP probe; hosts alone did
not stop the bootstrapper URL on the first gate run),
seeds one roster entry, launches the installed executable,
captures the real main HWND with PrintWindow
(`PW_RENDERFULLCONTENT`, CopyFromScreen fallback recorded
if used), probes the seeded account proxy port with no
token and a wrong token (both must fail closed with 407),
measures process-tree private bytes, attempts 125% scaling
via `LogPixels=120` plus an app relaunch, and uninstalls
silently. Screenshots and `evidence.json` are uploaded as
the `lobby-release-gate-evidence` artifact on every run;
the frames committed here are from the run recorded in
`evidence.json` beside them.

Honest limits, recorded per run in `evidence.json`:

- If the WebView2 Runtime is preinstalled on the runner
  (the usual case), the download bootstrapper is never
  exercised, so offline install from zero is not proven.
  The blocked-network install then proves only that no
  download is needed when the runtime already exists.
- The runner account is an administrator with UAC
  effectively off, so the no-admin/no-UAC install is not
  proven. Per-user install directory and HKCU uninstall
  registration are the recorded currentUser evidence.
- 125% is claimed only if `GetDpiForWindow` reads 120 DPI
  after the attempt; otherwise the second frame is at the
  achieved DPI recorded in `evidence.json`.
- Tier switching is not automated: the app has no smoke
  CLI or seed env interface for tier actions. Smoke
  evidence is cast evidence, a responsive window, and the
  WebView2/netd process tree.
- RAM numbers are this runner, one seeded account, route
  closed. They are not LTSC numbers.

Still unproven before a first release: LTSC 19044 install
from zero without a preinstalled runtime, offline
bootstrapper behaviour from zero, no-UAC install, true
125% HWND geometry if the runner stayed at 96 DPI, live
tier switching and TrySuspend/Low effect, and signing /
updater keys. No release is published by this workflow.

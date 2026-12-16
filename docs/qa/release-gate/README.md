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

## Recorded run

Frames and `evidence.json` committed here are from
release-gate run 49695457546 at commit
43c2af6e16090ee729da81a7a34801cd3e5bfd27:

- Runner: Windows Server 2025 Datacenter build 26100
  (image win25-vs2026), screen 1024x768, administrator
  account. Not LTSC 19044.
- WebView2 Runtime preinstalled: registry `pv`
  158.0.4370.61, Evergreen folder present. Offline
  bootstrapper from zero therefore not proven; the
  verified-blocked install (hosts plus firewall, TCP
  probe refused) exited 0 into the per-user directory
  with HKCU uninstall registration and the netd sidecar
  beside the exe.
- `lobby-hwnd-100.png`: real HWND PrintWindow capture,
  1040x759, GetDpiForWindow 96 (100%).
- `lobby-hwnd-125-attempt.png`: same capture after the
  LogPixels=120 attempt; achieved DPI stayed 96, so this
  frame is also 100%. True 125% HWND geometry is not
  proven by this run.
- Fail-closed probe: no-token and wrong-token CONNECT to
  127.0.0.1:23100 both returned 407.
- RAM private bytes, 3 samples: 207.9 / 207.4 / 207.7 MiB
  total (lobby 6.4, msedgewebview2 about 186, lobby-netd
  13.3, conhost 1.6), one seeded account, route closed.
- Silent uninstall exited 0 and the exe was gone.

# Release-gate evidence script. Runs on a GitHub-hosted
# windows-latest runner from .github/workflows/release-gate.yml.
# CI evidence only; not LTSC 19044 evidence. See
# docs/qa/release-gate/README.md for the honest limits.
$ErrorActionPreference = "Stop"
$evidenceDir = Join-Path $PWD "release-gate-evidence"
New-Item -ItemType Directory -Force $evidenceDir | Out-Null
$ev = [ordered]@{
  schema = "lobby-release-gate-evidence/1"
  scope = "GitHub-hosted windows-latest CI runner only; not Windows 10 IoT Enterprise LTSC Build 19044"
  run_id = $env:GATE_RUN_ID
  commit = if ($env:PR_HEAD_SHA) { $env:PR_HEAD_SHA } else { $env:GATE_SHA }
  image_os = $env:ImageOS
  image_version = $env:ImageVersion
}
$hostsPath = "$env:SystemRoot\System32\drivers\etc\hosts"
$hostsBackup = Get-Content $hostsPath -Raw
$blockedHosts = @("go.microsoft.com", "download.microsoft.com", "edge.microsoft.com", "msedge.api.cdp.microsoft.com")
$appProc = $null
$desktopKey = "HKCU:\Control Panel\Desktop"
$origLogPixels = (Get-ItemProperty $desktopKey -Name LogPixels -ErrorAction SilentlyContinue).LogPixels
$origWin8Dpi = (Get-ItemProperty $desktopKey -Name Win8DpiScaling -ErrorAction SilentlyContinue).Win8DpiScaling

Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class LobbyGateNative {
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int cmd);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
  [DllImport("user32.dll", CharSet = CharSet.Auto)] public static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, IntPtr wParam, string lParam, uint flags, uint timeout, out IntPtr result);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
}
"@

function Get-WebView2State {
  $guid = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
  $versions = @()
  foreach ($root in @("HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\$guid",
                      "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$guid",
                      "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\$guid")) {
    $pv = (Get-ItemProperty $root -Name pv -ErrorAction SilentlyContinue).pv
    if ($pv) { $versions += [ordered]@{ registry = $root; pv = "$pv" } }
  }
  $folders = @()
  foreach ($base in @("${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application",
                      "$env:ProgramFiles\Microsoft\EdgeWebView\Application",
                      "$env:LOCALAPPDATA\Microsoft\EdgeWebView\Application")) {
    if (Test-Path $base) {
      Get-ChildItem $base -Directory -ErrorAction SilentlyContinue | ForEach-Object {
        $folders += [ordered]@{ path = $_.FullName; exe_present = (Test-Path (Join-Path $_.FullName "msedgewebview2.exe")) }
      }
    }
  }
  return [ordered]@{ present = ($versions.Count -gt 0 -or $folders.Count -gt 0); registry = $versions; evergreen_folders = $folders }
}

function Get-Descendants([int]$RootPid) {
  $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name
  $byParent = @{}
  foreach ($p in $all) {
    $key = [int]$p.ParentProcessId
    if (-not $byParent.ContainsKey($key)) { $byParent[$key] = @() }
    $byParent[$key] += $p
  }
  $found = @()
  $queue = @($RootPid)
  while ($queue.Count -gt 0) {
    $next = @()
    foreach ($pid0 in $queue) {
      foreach ($child in @($byParent[[int]$pid0])) {
        if ($child) { $found += $child; $next += [int]$child.ProcessId }
      }
    }
    $queue = $next
  }
  return $found
}

function Get-TreeRam([int]$RootPid) {
  $rows = @()
  $ids = @($RootPid) + @(Get-Descendants $RootPid | ForEach-Object { [int]$_.ProcessId })
  foreach ($id in $ids) {
    $proc = Get-Process -Id $id -ErrorAction SilentlyContinue
    if ($proc) {
      $rows += [ordered]@{ pid = $id; name = $proc.ProcessName; private_mib = [Math]::Round($proc.PrivateMemorySize64 / 1MB, 1) }
    }
  }
  $byName = [ordered]@{}
  foreach ($r in $rows) {
    if (-not $byName.Contains($r.name)) { $byName[$r.name] = 0.0 }
    $byName[$r.name] = [Math]::Round($byName[$r.name] + $r.private_mib, 1)
  }
  $total = [Math]::Round(($rows | ForEach-Object { $_.private_mib } | Measure-Object -Sum).Sum, 1)
  return [ordered]@{ metric = "PrivateMemorySize64 (private bytes) per process, summed"; total_private_mib = $total; by_name_mib = $byName; processes = $rows }
}

function Read-SharedLog($path) {
  try {
    $fs = [System.IO.File]::Open($path, "Open", "Read", "ReadWrite")
    $sr = New-Object System.IO.StreamReader($fs)
    try { return $sr.ReadToEnd() } finally { $sr.Dispose() }
  } catch { return "" }
}

function Start-LobbyAndWait($exe, $logName) {
  $log = Join-Path $evidenceDir $logName
  $p = Start-Process $exe -PassThru -RedirectStandardError $log
  $deadline = (Get-Date).AddSeconds(90)
  $cast = $false
  while ((Get-Date) -lt $deadline) {
    if ($p.HasExited) { break }
    $text = Read-SharedLog $log
    if ($text -match "event=panel.cast interface=ICoreWebView2_3 ok=true" -and $text -match "event=panel.cast interface=ICoreWebView2_19 ok=true") { $cast = $true; break }
    Start-Sleep -Seconds 2
  }
  if ($p.HasExited) { throw "installed lobby.exe exited early (code $($p.ExitCode)); log: $(Read-SharedLog $log)" }
  if (-not $cast) { throw "cast evidence not seen within 90s; log: $(Read-SharedLog $log)" }
  $deadline = (Get-Date).AddSeconds(30)
  do {
    Start-Sleep -Seconds 1
    $p.Refresh()
  } while ($p.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline)
  if ($p.MainWindowHandle -eq 0) { throw "main window handle never appeared" }
  Start-Sleep -Seconds 5
  return $p
}

function Stop-LobbyTree($p) {
  if ($null -eq $p) { return }
  foreach ($child in @(Get-Descendants $p.Id)) {
    Stop-Process -Id $child.ProcessId -Force -ErrorAction SilentlyContinue
  }
  if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue; $p.WaitForExit() }
}

function Capture-Window($p, $fileName) {
  $p.Refresh()
  $hwnd = $p.MainWindowHandle
  [LobbyGateNative]::ShowWindow($hwnd, 9) | Out-Null
  [LobbyGateNative]::SetForegroundWindow($hwnd) | Out-Null
  Start-Sleep -Seconds 2
  $rect = New-Object LobbyGateNative+RECT
  if (-not [LobbyGateNative]::GetWindowRect($hwnd, [ref]$rect)) { throw "GetWindowRect failed" }
  $w = $rect.Right - $rect.Left
  $h = $rect.Bottom - $rect.Top
  if ($w -le 0 -or $h -le 0) { throw "window rect is empty: ${w}x${h}" }
  $dpi = [LobbyGateNative]::GetDpiForWindow($hwnd)
  $path = Join-Path $evidenceDir $fileName
  $method = "PrintWindow PW_RENDERFULLCONTENT"
  $bmp = New-Object System.Drawing.Bitmap($w, $h)
  try {
    $gfx = [System.Drawing.Graphics]::FromImage($bmp)
    try {
      $hdc = $gfx.GetHdc()
      try { $ok = [LobbyGateNative]::PrintWindow($hwnd, $hdc, 2) } finally { $gfx.ReleaseHdc($hdc) }
    } finally { $gfx.Dispose() }
    if (-not $ok) { throw "PrintWindow returned false" }
    $colors = @{}
    for ($y = 0; $y -lt $h; $y += 16) {
      for ($x = 0; $x -lt $w; $x += 16) { $colors[$bmp.GetPixel($x, $y).ToArgb()] = $true }
    }
    if ($colors.Count -le 2) {
      $method = "CopyFromScreen fallback (PrintWindow frame was blank)"
      $gfx2 = [System.Drawing.Graphics]::FromImage($bmp)
      try { $gfx2.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size($w, $h))) } finally { $gfx2.Dispose() }
      $colors = @{}
      for ($y = 0; $y -lt $h; $y += 16) {
        for ($x = 0; $x -lt $w; $x += 16) { $colors[$bmp.GetPixel($x, $y).ToArgb()] = $true }
      }
    }
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  } finally { $bmp.Dispose() }
  if ($colors.Count -le 2) { throw "screenshot $fileName is blank ($($colors.Count) sampled colours)" }
  return [ordered]@{
    file = $fileName; method = $method; dpi = [int]$dpi
    scale_percent = [Math]::Round($dpi / 96 * 100)
    window_rect = [ordered]@{ left = $rect.Left; top = $rect.Top; width = $w; height = $h }
    sampled_unique_colours = $colors.Count
    bytes = (Get-Item $path).Length
  }
}

function Probe-Proxy([int]$Port, $AuthHeader) {
  $client = New-Object System.Net.Sockets.TcpClient
  try {
    $client.Connect("127.0.0.1", $Port)
    $stream = $client.GetStream()
    $stream.ReadTimeout = 10000
    $lines = @("CONNECT example.com:443 HTTP/1.1", "Host: example.com:443")
    if ($AuthHeader) { $lines += "Proxy-Authorization: $AuthHeader" }
    $request = ($lines -join "`r`n") + "`r`n`r`n"
    $bytes = [System.Text.Encoding]::ASCII.GetBytes($request)
    $stream.Write($bytes, 0, $bytes.Length)
    $buffer = New-Object byte[] 4096
    $read = $stream.Read($buffer, 0, $buffer.Length)
    $response = [System.Text.Encoding]::ASCII.GetString($buffer, 0, $read)
    return ($response -split "`r`n")[0]
  } finally { $client.Close() }
}

function Find-InstalledExe {
  foreach ($candidate in @("$env:LOCALAPPDATA\Lobby\lobby.exe", "$env:LOCALAPPDATA\Lobby\Lobby.exe",
                           "$env:ProgramFiles\Lobby\lobby.exe", "${env:ProgramFiles(x86)}\Lobby\lobby.exe")) {
    if (Test-Path $candidate) { return $candidate }
  }
  return $null
}

try {
  $os = Get-CimInstance Win32_OperatingSystem
  $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
  $ev.os = [ordered]@{ caption = $os.Caption; build = $os.BuildNumber; version = $os.Version }
  $ev.account = [ordered]@{
    user = "$env:USERDOMAIN\$env:USERNAME"
    is_administrator = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    note = "GitHub-hosted Windows runners run as administrator with UAC effectively off, so a silent install here cannot prove the no-admin/no-UAC LTSC gate. Per-user install directory plus HKCU uninstall registration is the evidence recorded for currentUser install mode."
  }
  $ev.screen = [ordered]@{ width = [LobbyGateNative]::GetSystemMetrics(0); height = [LobbyGateNative]::GetSystemMetrics(1) }
  $ev.webview2_before_install = Get-WebView2State
  $runtimePreinstalled = [bool]$ev.webview2_before_install.present

  $priorExe = Find-InstalledExe
  $appDataDir = Join-Path $env:APPDATA "asia.moderator.lobby"
  $ev.from_zero = [ordered]@{
    prior_installed_exe = $priorExe
    prior_app_data_present = (Test-Path $appDataDir)
  }
  if ($priorExe) { throw "Lobby already installed at $priorExe; not a from-zero runner" }
  if (Test-Path $appDataDir) { Remove-Item $appDataDir -Recurse -Force }

  $installer = Get-ChildItem installer -Filter *.exe | Select-Object -First 1
  if (-not $installer) { throw "installer artifact missing" }
  $ev.installer = [ordered]@{ name = $installer.Name; bytes = $installer.Length }

  # Block the WebView2 bootstrapper download path, then
  # install silently. If the runtime is preinstalled the
  # NSIS bootstrapper is never invoked, so success here
  # proves only that no download is needed when the
  # runtime exists; it does not prove offline-from-zero.
  # Resolve first, then block by hosts entry and by
  # outbound firewall rule on the resolved addresses.
  # Hosts alone was not sufficient on the first gate
  # run (49692536470: the bootstrapper URL still
  # answered 301), so the block is verified by a TCP
  # probe and the gate fails rather than claim a
  # blocked install that was not blocked.
  $blockedIps = @()
  foreach ($h in $blockedHosts) {
    foreach ($type in @("A", "AAAA")) {
      try {
        $blockedIps += @(Resolve-DnsName $h -Type $type -ErrorAction Stop | ForEach-Object { $_.IPAddress })
      } catch { Write-Host "resolve $h $type failed: $($_.Exception.Message)" }
    }
    try {
      $blockedIps += @([System.Net.Dns]::GetHostAddresses($h) | ForEach-Object { $_.IPAddressToString })
    } catch { Write-Host "GetHostAddresses $h failed: $($_.Exception.Message)" }
  }
  $blockedIps = @($blockedIps | Where-Object { $_ } | Sort-Object -Unique)
  # Both families: run 49694445939 still connected with only
  # IPv4 blocked, consistent with an IPv6 path bypassing the
  # 0.0.0.0 hosts entry.
  $blockLines = (($blockedHosts | ForEach-Object { "0.0.0.0 $_" }) + ($blockedHosts | ForEach-Object { "::1 $_" })) -join "`r`n"
  Set-Content $hostsPath ($hostsBackup + "`r`n" + $blockLines + "`r`n") -Encoding ascii
  ipconfig /flushdns | Out-Null
  if ($blockedIps.Count -gt 0) {
    New-NetFirewallRule -DisplayName "LobbyReleaseGateBlock" -Direction Outbound -Action Block -RemoteAddress $blockedIps | Out-Null
  }
  # CDN answers rotate: an address resolved after the first
  # firewall rule can bypass it (main run 49852271940 reached
  # go.microsoft.com on a fresh address). Re-resolve every
  # blocked host, widen the firewall rule to the union, and
  # probe again, up to four rounds, before failing the gate.
  $probeResult = "not attempted"
  $seenAddresses = @()
  foreach ($round in 1..4) {
    $probeClient = New-Object System.Net.Sockets.TcpClient
    try {
      $connect = $probeClient.ConnectAsync("go.microsoft.com", 443)
      if ($connect.Wait(8000) -and $probeClient.Connected) {
        $probeResult = "reachable: TCP connect to go.microsoft.com:443 succeeded despite block"
      } else {
        $probeResult = "blocked: TCP connect to go.microsoft.com:443 timed out"
      }
    } catch {
      $probeResult = "blocked: $($_.Exception.GetBaseException().Message)"
    } finally { $probeClient.Close() }
    try { $seenAddresses = @([System.Net.Dns]::GetHostAddresses("go.microsoft.com") | ForEach-Object { $_.IPAddressToString }) } catch { $seenAddresses = @("error: $($_.Exception.Message)") }
    if ($probeResult -like "blocked:*") { break }
    $freshIps = @()
    foreach ($h in $blockedHosts) {
      foreach ($type in @("A", "AAAA")) {
        try {
          $freshIps += @(Resolve-DnsName $h -Type $type -ErrorAction Stop | ForEach-Object { $_.IPAddress })
        } catch { Write-Host "re-resolve $h $type failed: $($_.Exception.Message)" }
      }
      try {
        $freshIps += @([System.Net.Dns]::GetHostAddresses($h) | ForEach-Object { $_.IPAddressToString })
      } catch { Write-Host "re-resolve GetHostAddresses $h failed: $($_.Exception.Message)" }
    }
    $blockedIps = @($blockedIps + $freshIps | Where-Object { $_ } | Sort-Object -Unique)
    ipconfig /flushdns | Out-Null
    if ($blockedIps.Count -gt 0) {
      Set-NetFirewallRule -DisplayName "LobbyReleaseGateBlock" -RemoteAddress $blockedIps | Out-Null
    }
    Write-Host "network block round $round still reachable; widened firewall rule to $($blockedIps.Count) addresses"
  }
  $ev.network_block = [ordered]@{
    method = "hosts file 0.0.0.0 entries plus outbound firewall block on resolved addresses (widened across CDN rotation until the TCP probe is blocked), added by the runner account (administrator), removed after install"
    hosts = $blockedHosts
    blocked_addresses = $blockedIps
    bootstrapper_tcp_probe = $probeResult
    addresses_seen_after_block = $seenAddresses
  }
  if ($probeResult -notlike "blocked:*") { throw "network block verification failed: $probeResult" }

  $installProc = Start-Process $installer.FullName -ArgumentList "/S" -Wait -PassThru
  $ev.blocked_install = [ordered]@{
    exit_code = $installProc.ExitCode
    runtime_preinstalled = $runtimePreinstalled
    installed_exe_after = (Find-InstalledExe)
  }
  Set-Content $hostsPath $hostsBackup -Encoding ascii
  ipconfig /flushdns | Out-Null
  Remove-NetFirewallRule -DisplayName "LobbyReleaseGateBlock" -ErrorAction SilentlyContinue

  if ($runtimePreinstalled) {
    $ev.offline_bootstrapper = "NOT PROVEN from zero: WebView2 Runtime was preinstalled on this runner, so the downloadBootstrapper path was never exercised. The blocked-network install succeeding proves only that installation needs no download when the runtime already exists."
    if ($installProc.ExitCode -ne 0) { throw "blocked-network install failed with preinstalled runtime (exit $($installProc.ExitCode))" }
  } else {
    $ev.offline_bootstrapper = "Runtime was absent, so the blocked install above exercised the failed-download path; its exit code and any half-installed exe are recorded in blocked_install. Reinstalling with network restored to continue the gate."
    $retry = Start-Process $installer.FullName -ArgumentList "/S" -Wait -PassThru
    $ev.online_reinstall = [ordered]@{ exit_code = $retry.ExitCode }
    if ($retry.ExitCode -ne 0) { throw "online install failed (exit $($retry.ExitCode))" }
  }
  $ev.webview2_after_install = Get-WebView2State

  $exe = Find-InstalledExe
  if (-not $exe) { throw "installed lobby.exe not found after silent install" }
  $installDir = Split-Path $exe
  $sidecar = Join-Path $installDir "lobby-netd.exe"
  $uninstallKey = Get-ChildItem "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall" -ErrorAction SilentlyContinue |
    ForEach-Object { Get-ItemProperty $_.PsPath -ErrorAction SilentlyContinue } |
    Where-Object { $_.DisplayName -eq "Lobby" } | Select-Object -First 1
  $ev.install = [ordered]@{
    exe = $exe
    exe_bytes = (Get-Item $exe).Length
    netd_sidecar_present = (Test-Path $sidecar)
    per_user_directory = $exe.StartsWith($env:LOCALAPPDATA)
    hkcu_uninstall_registered = [bool]$uninstallKey
    uninstall_string = if ($uninstallKey) { "$($uninstallKey.UninstallString)" } else { $null }
  }
  if (-not (Test-Path $sidecar)) { throw "lobby-netd.exe sidecar missing beside installed exe" }

  # Seed one roster entry the same way ci.yml does, so
  # the account webview cast evidence is exercised.
  New-Item -ItemType Directory -Force $appDataDir | Out-Null
  Set-Content -Path (Join-Path $appDataDir "roster.json") -Value '[{"id":"c-1","name":"Research","port":23100}]' -Encoding utf8
  $ev.seed = "roster.json with one entry (Research, port 23100) written to %APPDATA%\asia.moderator.lobby before first launch; the app has no smoke CLI or seed env var"

  $appProc = Start-LobbyAndWait $exe "lobby-stderr-100.log"
  $ev.launch_100 = [ordered]@{ pid = $appProc.Id; cast_evidence = "event=panel.cast ICoreWebView2_3/19 ok=true in stderr"; responsive = $appProc.Responding }
  $descendants = @(Get-Descendants $appProc.Id)
  $ev.process_tree = @($descendants | ForEach-Object { [ordered]@{ pid = [int]$_.ProcessId; parent_pid = [int]$_.ParentProcessId; name = $_.Name } })
  $webview2Count = @($descendants | Where-Object { $_.Name -eq "msedgewebview2.exe" }).Count
  $netdCount = @($descendants | Where-Object { $_.Name -eq "lobby-netd.exe" }).Count
  $ev.tier_switching = [ordered]@{
    automated = $false
    note = "No smoke/seed CLI or env interface exists for tier actions, so no UI automation is claimed. Smoke evidence is limited to cast evidence, a responsive main window, and the process tree below."
    msedgewebview2_children = $webview2Count
    lobby_netd_children = $netdCount
  }
  if ($webview2Count -lt 1) { throw "no msedgewebview2.exe child processes under installed app" }
  if ($netdCount -lt 1) { throw "no lobby-netd.exe child process under installed app" }
  if (-not $appProc.Responding) { throw "main window not responding" }

  $ev.screenshot_100 = Capture-Window $appProc "lobby-hwnd-100.png"

  $wrongAuth = "Basic " + [Convert]::ToBase64String([System.Text.Encoding]::ASCII.GetBytes("lobby:wrong-token-for-gate-probe"))
  $ev.netd_fail_closed = [ordered]@{
    endpoint = "127.0.0.1:23100 (seeded account port, route closed/standby)"
    no_token_response = (Probe-Proxy 23100 $null)
    wrong_token_response = (Probe-Proxy 23100 $wrongAuth)
    suite = "netd go vet + go test ran in the build-installer job of this workflow run"
  }
  if ($ev.netd_fail_closed.no_token_response -notmatch "407") { throw "no-token CONNECT did not fail closed with 407: $($ev.netd_fail_closed.no_token_response)" }
  if ($ev.netd_fail_closed.wrong_token_response -notmatch "407") { throw "wrong-token CONNECT did not fail closed with 407: $($ev.netd_fail_closed.wrong_token_response)" }

  $samples = @()
  foreach ($i in 1..3) {
    $samples += Get-TreeRam $appProc.Id
    Start-Sleep -Seconds 5
  }
  $ev.ram = [ordered]@{ samples = $samples; note = "Seeded single account, Active webview cast evidenced, route closed. Not comparable to the LTSC Discarded/Suspended/Normal measurements." }

  Stop-LobbyTree $appProc
  $appProc = $null

  # Attempt 125% scaling: LogPixels 120 plus a settings
  # broadcast, then relaunch and read the DPI the window
  # actually reports. Hosted runners commonly stay at
  # 96 DPI without a logoff; whatever is achieved is
  # recorded, and 125% is claimed only if 120 is read.
  Set-ItemProperty $desktopKey -Name LogPixels -Value 120 -Type DWord
  Set-ItemProperty $desktopKey -Name Win8DpiScaling -Value 1 -Type DWord
  $result = [IntPtr]::Zero
  [LobbyGateNative]::SendMessageTimeout([IntPtr]0xffff, 0x001A, [IntPtr]::Zero, "intl", 2, 1000, [ref]$result) | Out-Null
  $appProc = Start-LobbyAndWait $exe "lobby-stderr-125.log"
  $ev.screenshot_125_attempt = Capture-Window $appProc "lobby-hwnd-125-attempt.png"
  $ev.dpi_125_attempt = [ordered]@{
    method = "HKCU Control Panel Desktop LogPixels=120, Win8DpiScaling=1, WM_SETTINGCHANGE broadcast, app relaunch (no explorer restart, no logoff)"
    achieved_dpi = $ev.screenshot_125_attempt.dpi
    achieved_scale_percent = $ev.screenshot_125_attempt.scale_percent
    claim = if ($ev.screenshot_125_attempt.dpi -eq 120) { "125% achieved on this runner" } else { "125% NOT achieved on this runner; screenshot is at the achieved DPI recorded here" }
  }
  Stop-LobbyTree $appProc
  $appProc = $null

  $uninstaller = Get-ChildItem $installDir -Filter "uninstall*.exe" | Select-Object -First 1
  if ($uninstaller) {
    $un = Start-Process $uninstaller.FullName -ArgumentList "/S" -Wait -PassThru
    Start-Sleep -Seconds 3
    $ev.uninstall = [ordered]@{ uninstaller = $uninstaller.Name; exit_code = $un.ExitCode; exe_gone = (-not (Test-Path $exe)) }
    if ($un.ExitCode -ne 0) { throw "silent uninstall failed (exit $($un.ExitCode))" }
    if (Test-Path $exe) { throw "installed exe still present after silent uninstall" }
  } else {
    $ev.uninstall = [ordered]@{ uninstaller = $null; note = "no uninstaller found in install directory" }
    throw "no uninstaller found in $installDir"
  }

  $ev.unproven_on_ltsc = @(
    "LTSC 19044 install from zero with no preinstalled WebView2 Runtime (runner OS and runtime state differ)",
    "offline / failed-download bootstrapper behaviour from zero when the runtime is preinstalled on the runner",
    "no-admin / no-UAC install (runner account is administrator)",
    "live HWND geometry at a true 125% scaling if the runner stayed at 96 DPI",
    "live tier switching, TrySuspend/Low RAM effect, and LTSC RAM numbers",
    "signing and updater keys (none created, no release published)"
  )
} catch {
  $ev.failure = "$($_.Exception.Message)"
  throw
} finally {
  if ($appProc) { Stop-LobbyTree $appProc }
  Remove-NetFirewallRule -DisplayName "LobbyReleaseGateBlock" -ErrorAction SilentlyContinue
  Set-Content $hostsPath $hostsBackup -Encoding ascii
  if ($null -eq $origLogPixels) { Remove-ItemProperty $desktopKey -Name LogPixels -ErrorAction SilentlyContinue }
  else { Set-ItemProperty $desktopKey -Name LogPixels -Value $origLogPixels -Type DWord }
  if ($null -eq $origWin8Dpi) { Remove-ItemProperty $desktopKey -Name Win8DpiScaling -ErrorAction SilentlyContinue }
  else { Set-ItemProperty $desktopKey -Name Win8DpiScaling -Value $origWin8Dpi -Type DWord }
  $json = $ev | ConvertTo-Json -Depth 8
  Set-Content (Join-Path $evidenceDir "evidence.json") $json -Encoding utf8
  Write-Host $json
  $summary = @("## Release gate (windows-latest, not LTSC)", "", '```json', $json, '```') -join "`n"
  Add-Content $env:GITHUB_STEP_SUMMARY $summary -Encoding utf8
}

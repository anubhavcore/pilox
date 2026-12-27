# Behind a full-screen app Pilox does nothing and is back at once (the owner, 2026-12-24), about
# 35 s, with the real glass on the island, the dock, the Settings window and a Clear widget:
#   F1 a full-screen window in front: 0 ms of CPU over 5 s, every glass has ended, private
#      bytes <= 25 MB.
#   F2 the window goes: the glass on the widget is drawn again within 400 ms.
# Pilox takes this script's own black window for a game: the island is set to hide then, so that
# nothing can be seen. What the game strip costs while it shows is game.ps1's G3.
# Exit 1 on a failed gate.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
$fail = $false
function Fail([string]$m) { Write-Host "FAIL: $m"; $script:fail = $true }
function Get-Mine($proc) { $l = @(Read-PiloxLogLines); $at = 0; for ($i = 0; $i -lt $l.Count; $i++) { if ($l[$i] -match "pilox start pid=$($proc.Id) ") { $at = $i } }; return @($l[$at..($l.Count - 1)]) }
[PiloxNative]::PerMonitorAware()
$dataDir = Join-Path $script:Root 'target\pausedata'
New-Item -ItemType Directory -Force $dataDir | Out-Null
$restore = Use-DefaultSettings '{ "real_glass": true, "mochi": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "game_mode": "hide", "taskbar_notch": true, "clocks": [], "widgets": [ { "kind": "clock", "bento": true, "analog": true, "look": { "enabled": true, "plate": "clear", "anchor": { "x": 0.1, "y": 0.2 } } } ] }'
$form = $null; $done = $false
try {
    $p = Start-Pilox @('--view', 'settings', '--data-dir', $dataDir)
    $t0 = Get-Date
    Wait-Pumping 8000
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $form = New-Object System.Windows.Forms.Form
    $form.FormBorderStyle = 'None'; $form.StartPosition = 'Manual'; $form.Bounds = $b; $form.BackColor = 'Black'; $form.ShowInTaskbar = $false
    $form.TopMost = $true; $form.Show(); [PiloxFront]::To($form.Handle); Wait-Pumping 300; Write-Host "front: test window $([PiloxFront]::Is($form.Handle))"
    Wait-Pumping 6000; $a = Get-PiloxSample $p; Wait-Pumping 5000; $c = Get-PiloxSample $p
    $cpu = [math]::Round($c.CpuMs - $a.CpuMs, 1)
    $log = Get-Mine $p
    $on = @($log | Where-Object { $_ -match 'lens: first frame|panes: \d+ drawn after' }).Count; $off = @($log | Where-Object { $_ -match '(lens|panes): off' }).Count
    Write-Host ("F1 behind a full-screen window: CPU {0} ms over 5 s, private {1} MB, working set {2} MB, glasses started {3}, ended {4}" -f $cpu, $c.PrivateMB, $c.WorkingSetMB, $on, $off)
    if (-not @($log | Where-Object { $_ -match 'game: foreground (?!None)' }).Count) { Fail 'the test window did not count as a full-screen app (is another window holding the front?)' }
    if ($cpu -gt 0) { Fail "F1 $cpu ms of CPU while nothing can be seen" }
    if ($on -eq 0 -or $on -ne $off) { Fail 'F1 a glass is still running' }
    if ($c.PrivateMB -gt 25) { Fail 'F1 private bytes over 25 MB' }
    $n = $log.Count
    $form.Close(); $form = $null
    Wait-Pumping 4000
    $new = @(Get-Mine $p | Select-Object -Skip $n)
    $at = { param($re) $x = $new | Where-Object { $_ -match $re } | Select-Object -First 1; if ($x -match '^\[\s*([\d.]+)\]') { [double]$Matches[1] } }
    $gone = & $at 'game: foreground None'; $back = & $at 'panes: \d+ drawn after'
    if ($null -eq $gone -or $null -eq $back) { Fail 'F2 the glass did not come back'; $new | ForEach-Object { Write-Host "log: $_" } }
    else { $ms = [math]::Round(($back - $gone) * 1000); Write-Host "F2 back: glass drawn $ms ms after the window went"; if ($ms -gt 400) { Fail 'F2 too slow' } }
    $new | Where-Object { $_ -match 'lens: first|panes:' } | ForEach-Object { Write-Host "log: $_" }
    $done = $true
}
finally {
    if ($form) { $form.Close() }
    Stop-Pilox
    # The dock hid the Windows taskbar, and a stopped Pilox cannot give it back: the next start does.
    Set-TestSettings '{ "theme": "dark", "clocks": [] }'
    $p = Start-Pilox @('--data-dir', $dataDir); Start-Sleep -Milliseconds 6500; Stop-Pilox
    Remove-Item -Recurse -Force $dataDir -ErrorAction SilentlyContinue
    & $restore
}
if ($fail -or -not $done) { Write-Host 'pause: FAIL'; exit 1 }
Write-Host 'pause: PASS'
exit 0

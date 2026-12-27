# The Clear widgets' Liquid Glass (platform/panes.rs), about 55 s:
#   P1 over a still desktop the glass rests after 5 s: the graphics device is gone (its driver gives
#      the memory back some 8 s later), < 50 ms of CPU over 5 s, private bytes <= 25 MB (the idle
#      budget), working set <= 45 MB.
#   P2 another style: the glass is gone, 0 ms of CPU over 4 s, private bytes <= 25 MB.
#   P3 Clear and back four times more: private bytes stay where P2 left them, handles grow by no more
#      than the graphics driver's own leak (4 a round).
#   P4 no glass failed, every one that started ended, and the first one rested and woke for the drag.
# It looks at the real desktop: a video wallpaper or a busy desktop icon fails P1. The windows
# in front of the desktop do not matter. Exit 1 on a failed gate.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'handles.ps1')
$fail = $false
function Fail([string]$m) { Write-Host "FAIL: $m"; $script:fail = $true }
function Wait-Until($t0, [double]$sec) { $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
$look = { param($k, $x, $y) '{ "kind": "' + $k + '", "bento": true, "look": { "enabled": true, "plate": "clear", "anchor": { "x": ' + $x + ', "y": ' + $y + ' } } }' }
# Away from the pointer: glass it rests on stays awake for a minute.
Add-Type -AssemblyName System.Windows.Forms
$cur = [System.Windows.Forms.Cursor]::Position; $scr = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$spots = @(@(@(0.05, 0.1), @(0.3, 0.1), @(0.95, 0.9)), @(@(0.05, 0.9), @(0.7, 0.9), @(0.95, 0.1)))
$dist = { param($set) ($set | ForEach-Object { [math]::Sqrt([math]::Pow($_[0] - $cur.X / $scr.Width, 2) + [math]::Pow($_[1] - $cur.Y / $scr.Height, 2)) } | Measure-Object -Minimum).Minimum }
$at = if ((& $dist $spots[0]) -ge (& $dist $spots[1])) { $spots[0] } else { $spots[1] }
$widgets = @((& $look 'world' $at[0][0] $at[0][1]), (& $look 'battery' $at[1][0] $at[1][1]), (& $look 'reminders' $at[2][0] $at[2][1])) -join ', '
# The pill is hidden: its own glass is lens.ps1's matter.
$restore = Use-DefaultSettings "{ `"mochi`": false, `"real_glass`": true, `"theme`": `"dark`", `"mode`": `"notch`", `"monitor`": `"primary`", `"island_visibility`": `"auto_hide`", `"game_mode`": `"off`", `"clocks`": [], `"widgets`": [ $widgets ] }"
try {
    $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '45', '--scenario', 'widgetglass'))
    $t0 = Get-Date
    Wait-Until $t0 12; $a = Get-PiloxSample $p
    Wait-Until $t0 17; $b = Get-PiloxSample $p
    Write-Host ("P1 glass over a still desktop: CPU {0} ms over 5 s, working set {1} MB, private {2} MB, threads {3}" -f ($b.CpuMs - $a.CpuMs), $b.WorkingSetMB, $b.PrivateMB, $b.Threads)
    if (($b.CpuMs - $a.CpuMs) -ge 50) { Fail 'P1 the glass works while nothing changes' }
    if ($b.WorkingSetMB -gt 45) { Fail 'P1 working set' }
    if ($b.PrivateMB -gt 25) { Fail 'P1 private bytes: the glass does not rest' }
    Wait-Until $t0 22; $c = Get-PiloxSample $p
    Wait-Until $t0 26; $d = Get-PiloxSample $p
    Write-Host ("P2 another style: CPU {0} ms over 4 s, private {1} MB, handles {2}, threads {3}" -f ($d.CpuMs - $c.CpuMs), $d.PrivateMB, $d.Handles, $d.Threads)
    if (($d.CpuMs - $c.CpuMs) -gt 0) { Fail 'P2 CPU after the glass went' }
    if ($d.PrivateMB -gt 25) { Fail 'P2 private bytes after the glass went' }
    # The pictures of the last glass (seven sections) stay until the next one starts: handles are
    # compared at the same moment of two rounds, 0.9 s after the glass was switched off.
    Wait-Until $t0 29.4; $h1 = Get-PiloxSample $p; $dt = Get-HandleTypes $p.Id
    Wait-Until $t0 36.9; $h2 = Get-PiloxSample $p; $et = Get-HandleTypes $p.Id
    # The graphics driver gives its memory back some seconds after the device went.
    Wait-Until $t0 43; $e = Get-PiloxSample $p
    Write-Host ("P3 after four more rounds: private {0} -> {1} MB, threads {2}; handles after the 2nd and the 5th round {3} -> {4}" -f $d.PrivateMB, $e.PrivateMB, $e.Threads, $h1.Handles, $h2.Handles)
    if ($e.PrivateMB - $d.PrivateMB -gt 1) { Fail 'P3 private bytes grow with every round' }
    # Three a round are the Intel driver's: it leaves one event behind per shader whenever a
    # device that drew is closed (shown without any Pilox code). Keeping the
    # device instead would cost 26 MB at rest.
    if ($h2.Handles - $h1.Handles -gt 12) {
        foreach ($k in $et.Keys) { if ($et[$k] -ne $dt[$k]) { Write-Host "  $k $($dt[$k]) -> $($et[$k])" } }
        Fail 'P3 handles grow with every round'
    }
    if (-not $p.WaitForExit(8000)) { Fail 'the demo did not exit' }
    $l = @(Read-PiloxLogLines); $at = 0
    for ($i = 0; $i -lt $l.Count; $i++) { if ($l[$i] -match "pilox start pid=$($p.Id) ") { $at = $i } }
    $mine = @($l[$at..($l.Count - 1)] | Where-Object { $_ -match 'panes: |lens: ' })
    $mine | ForEach-Object { Write-Host "log: $_" }
    $on = @($mine | Where-Object { $_ -match 'drawn after' }).Count; $off = @($mine | Where-Object { $_ -match 'panes: off' }).Count
    if ($on -ne 5 -or $off -ne 5) { Fail "P4 the glass started $on times and ended $off times, want 5" }
    if (@($mine | Where-Object { $_ -match 'stopped|not started|refused|no rest' }).Count) { Fail 'P4 a glass failed' }
    $rest = @($mine | Where-Object { $_ -match 'panes: at rest' }).Count; $awake = @($mine | Where-Object { $_ -match 'panes: awake' }).Count
    if ($rest -ne 1 -or $awake -ne 1) { Fail "P4 rested $rest times and woke $awake times, want 1 and 1" }
}
finally { Stop-Pilox; & $restore }
if ($fail) { Write-Host 'widgetglass: FAIL'; exit 1 }
Write-Host 'widgetglass: PASS'
exit 0

# The real Liquid Glass's gates (platform/lens.rs), about 95 s:
#   G1 visible at rest over a still desktop: working set <= 150 MB (the active tier) and
#      < 200 ms of CPU over 10 s (it once redrew itself at 80 Hz: 640 ms; Windows wakes it for
#      changes anywhere on the monitor, 94 ms measured beside a busy window).
#   G2 frames: the demo loop with the glass on has no frame longer than twice the refresh.
#   G3 used, then hidden: the lens is gone, 0 ms of CPU over 10 s, private bytes <= 25 MB.
#   G4 no lens failed, and every one that started ended.
# G1 needs a still picture behind the island: the script puts a plain window there. Exit 1 on a
# failed gate, 2 when real user input invalidated the run.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
$fail = $false; $invalid = $false
function Fail([string]$m) { Write-Host "FAIL: $m"; $script:fail = $true }
function Get-RunLog($proc) {
    $l = @(Read-PiloxLogLines); $at = -1
    for ($i = 0; $i -lt $l.Count; $i++) { if ($l[$i] -match "pilox start pid=$($proc.Id) ") { $at = $i } }
    if ($at -lt 0) { return @() }
    $mine = $l[$at..($l.Count - 1)]
    # The reveal demo's own hover logs as a strip dwell.
    if (@($mine | Where-Object { $_ -match $script:UserActivity -and $_ -notmatch 'strip dwell' }).Count) { Write-Host 'INVALID: user input during the run'; $script:invalid = $true }
    if (@($mine | Where-Object { $_ -match 'lens: (stopped|not started|surface refused)' }).Count) { Fail 'G4 a lens failed' }
    $on = @($mine | Where-Object { $_ -match 'lens: first frame' }).Count; $off = @($mine | Where-Object { $_ -match 'lens: off' }).Count
    Write-Host "G4 lenses started $on, ended $off"
    if ($on -eq 0 -or $on -ne $off) { Fail 'G4 lenses started and ended do not match' }
    return $mine
}
$base = '"mochi": false, "real_glass": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "game_mode": "off"'
$off = @('--offset-x', '320')
$restore = Use-DefaultSettings "{ $base, `"island_visibility`": `"always`" }"
$form = $null
try {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $form = New-PatternWindow $b.X $b.Y $b.Width ([int]($b.Height * 0.6)) 'stripes'
    Wait-Pumping 300
    $p = Start-Pilox ($off + @('--demo', '24'))
    # The demo loop first (its settle lines), then a run in which nothing moves the island.
    Wait-Pumping 24500; [void]$p.WaitForExit(5000)
    $log = Get-RunLog $p
    $worst = 0.0; $mean = 0.0
    foreach ($x in $log) { if ($x -match 'settle frames=(\d+) .*mean_ms=([\d.]+) max_ms=([\d.]+)' -and [int]$Matches[1] -gt 5) { $mean = [double]$Matches[2]; $worst = [math]::Max($worst, [double]$Matches[3]) } }
    Write-Host ("G2 frame {0:N2} ms, longest {1:N2} ms" -f $mean, $worst)
    if ($mean -le 0 -or $worst -gt 2 * $mean) { Fail "G2 a frame took $worst ms" }

    # Without the default clock: the island's glass alone is measured.
    Set-TestSettings "{ $base, `"clocks`": [], `"island_visibility`": `"always`" }"
    $p = Start-Pilox $off
    Wait-Pumping 9000; $a = Get-PiloxSample $p; Wait-Pumping 10000; $c = Get-PiloxSample $p
    $cpu = [math]::Round($c.CpuMs - $a.CpuMs)
    Write-Host ("G1 visible at rest: CPU {0} ms over 10 s, working set {1} MB, private {2} MB" -f $cpu, $c.WorkingSetMB, $c.PrivateMB)
    if ($cpu -ge 200) { Fail "G1 $cpu ms of CPU with nothing moving" }
    if ($c.WorkingSetMB -gt 150) { Fail 'G1 working set over 150 MB' }
    Stop-Pilox; $null = Get-RunLog $p
    $form.Close(); $form = $null

    Set-TestSettings "{ $base, `"clocks`": [] }"
    $p = Start-Pilox ($off + @('--demo', '48', '--scenario', 'reveal'))
    Start-Sleep -Milliseconds 34000; $a = Get-PiloxSample $p; Start-Sleep -Milliseconds 10000; $c = Get-PiloxSample $p
    $cpu = [math]::Round($c.CpuMs - $a.CpuMs)
    Write-Host ("G3 used, then hidden: CPU {0} ms over 10 s, working set {1} MB, private {2} MB" -f $cpu, $c.WorkingSetMB, $c.PrivateMB)
    if ($cpu -gt 0) { Fail "G3 $cpu ms of CPU while hidden" }
    if ($c.PrivateMB -gt 25) { Fail 'G3 private bytes over 25 MB' }
    [void]$p.WaitForExit(12000); $null = Get-RunLog $p
}
finally { Stop-Pilox; if ($form) { $form.Close() }; & $restore }
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'lens: FAIL'; exit 1 }
Write-Host 'lens: PASS'

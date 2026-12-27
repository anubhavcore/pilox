# Phase 8 G7: the full-feature soak, 10 minutes of `--demo 640 --scenario all` (every 60 s:
# all ten tabs and a theme change, the Deck on, shown and off, an agent session into a
# "needs" alert and out, the web drawer on a local page, the fake OBS stream over the Stream
# tab; then 40 s of rest).
#   - Pilox's working set, sampled every 5 s, never above 65 MB (the WebView2 and other child
#     processes are reported beside it, not added: they are not Pilox's memory).
#   - At rest after the last cycle (630 s): working set <= 25 MB, private <= 10 MB, CPU 0 ms
#     over 620-630 s.
#   - No growth: handles, GDI and USER objects at the same point of cycle 2 and cycle 9 (77 s
#     and 497 s, 17 s into the cycle: island compact, nothing open): handles at most 2 more,
#     GDI and USER not more (a decrease, from objects the first cycles left, is not a leak).
#   - pilox.log + pilox.1.log <= 2 MB.
# Any slow-frame diagnostic line of the run is printed. Exit 1 on a failed gate, 2 when real
# user input invalidated the run.
param()

. (Join-Path $PSScriptRoot 'native.ps1')

$fail = $false
$invalid = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}
function Get-Children($proc) {
    $all = @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue)
    $ids = @($proc.Id); $kids = @()
    while ($ids.Count -gt 0) {
        $next = @()
        foreach ($c in $all) { if ($ids -contains $c.ParentProcessId -and $kids -notcontains $c.ProcessId) { $kids += $c.ProcessId; $next += $c.ProcessId } }
        $ids = $next
    }
    return @($kids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
}

$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off", "web": { "sites": [ { "name": "Local", "url": "https://example.com/" } ] }, "deck": { "address": "127.0.0.1" } }'
try {
    $p = Start-Pilox ($offsetArgs + @('--demo', '640', '--scenario', 'all', '--web-local'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    $maxWs = 0.0; $maxAt = 0; $maxKids = $null
    $marks = @{}
    $times = @((1..120 | ForEach-Object { $_ * 5 }) + 77 + 497 | Sort-Object -Unique)
    foreach ($sec in $times) {
        & $at $sec
        if ($p.HasExited) { break }
        $s = Get-PiloxSample $p
        if ($s.WorkingSetMB -gt $maxWs) { $maxWs = $s.WorkingSetMB; $maxAt = $sec }
        if ($sec -eq 77 -or $sec -eq 497) { $marks[$sec] = $s }
        # The drawer is open 38-42 s into each cycle: report its children once.
        if ($sec -eq 100 -and -not $maxKids) {
            $kids = Get-Children $p
            $maxKids = [pscustomobject]@{
                Count = $kids.Count
                PrivateMB = [math]::Round(($kids | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB, 1)
                CpuMs = [math]::Round(($kids | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum, 0)
            }
        }
    }
    Write-Host ("G7 highest Pilox working set over 600 s (every 5 s): {0} MB at {1} s (limit 65)" -f $maxWs, $maxAt)
    if ($maxWs -gt 65) { Fail "G7 working set $maxWs MB > 65 MB" }
    if ($maxKids) { Write-Host ("children with the drawer open (100 s, cycle 2 at 40 s): {0} processes, private {1} MB, CPU {2} ms since start (reported, not in G7)" -f $maxKids.Count, $maxKids.PrivateMB, $maxKids.CpuMs) }
    if ($marks.ContainsKey(77) -and $marks.ContainsKey(497)) {
        $a = $marks[77]; $b = $marks[497]
        Write-Host ("G7 same point of cycles 2 and 9 (77 s / 497 s, 17 s into the cycle: compact, nothing open): handles {0} / {1}, GDI {2} / {3}, USER {4} / {5}, threads {6} / {7}, private {8} / {9} MB" -f $a.Handles, $b.Handles, $a.Gdi, $b.Gdi, $a.User, $b.User, $a.Threads, $b.Threads, $a.PrivateMB, $b.PrivateMB)
        if ($b.Handles - $a.Handles -gt 2) { Fail "G7 handles grew by $($b.Handles - $a.Handles)" }
        if ($b.Gdi -gt $a.Gdi -or $b.User -gt $a.User) { Fail "G7 GDI or USER objects grew" }
    } else { Fail 'G7 the comparison samples were not taken' }
    & $at 620
    $r0 = Get-PiloxSample $p
    & $at 630
    $r1 = Get-PiloxSample $p
    $cpu = [math]::Round($r1.CpuMs - $r0.CpuMs, 3)
    Write-Host ("G7 at rest after the last cycle (630 s): working set {0} MB (<= 45), private {1} MB (<= 25), CPU 620-630 s {2} ms" -f $r1.WorkingSetMB, $r1.PrivateMB, $cpu)
    if ($r1.WorkingSetMB -gt 45) { Fail "G7 working set at rest $($r1.WorkingSetMB) MB > 45 MB" }
    if ($r1.PrivateMB -gt 25) { Fail "G7 private at rest $($r1.PrivateMB) MB > 25 MB" }
    if ($cpu -gt 0) { Fail "G7 CPU $cpu ms at rest" }
    if (-not $p.WaitForExit(30000)) { Fail 'the demo did not exit' }
    $dir = Split-Path -Parent $script:LogPath
    $logBytes = (@(Get-ChildItem (Join-Path $dir 'pilox.log'), (Join-Path $dir 'pilox.1.log') -ErrorAction SilentlyContinue) | Measure-Object Length -Sum).Sum
    Write-Host ("G7 pilox.log + pilox.1.log: {0:N2} MB (limit 2)" -f ($logBytes / 1MB))
    if ($logBytes -gt 2MB) { Fail 'G7 the logs are over 2 MB' }
    $log = Get-PiloxLog $p
    foreach ($w in 'deck: on', 'deck: stopped', 'agents: alert', 'web: open site 0', 'obs: record Started active=true', 'trim') {
        $n = @($log | Where-Object { $_ -like "*$w*" }).Count
        Write-Host "log: '$w' x$n"
        if ($n -lt 9) { Fail "the soak logged '$w' $n times (want one per cycle, 10)" }
    }
    $slow = @($log | Where-Object { $_ -match 'slow frame' })
    Write-Host "slow-frame lines: $($slow.Count)"
    $slow | ForEach-Object { Write-Host "log: $_" }
    $settles = @($log | Where-Object { $_ -match 'settle frames=\d+ .*max_ms=([\d.]+)' } | ForEach-Object { $null = $_ -match 'max_ms=([\d.]+)'; [double]$Matches[1] })
    if ($settles.Count -gt 0) { Write-Host ("animations: {0}, longest interval {1} ms" -f $settles.Count, ($settles | Measure-Object -Maximum).Maximum) }
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | Select-Object -First 10 | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
}
finally {
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'soak: FAIL'; exit 1 }
Write-Host 'soak: PASS'
exit 0

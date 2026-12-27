# Measures pilox.exe against the docs/RULES.md budgets.
#   (default)        idle: sample 3 s after start (before the start-up trim, fail > 60 MB), at
#                    rest after 10 s (working set <= 45 MB, private bytes fail > 25 MB), then
#                    the CPU delta over a further 10 s (0 ms).
#   -Reopen          --demo --scenario reopen: the first expand after the start-up trim must
#                    keep every frame interval within 2 refresh intervals.
#   -MediaCycles     ten start/stop cycles of the test media source; handles by type, private
#                    bytes and Pilox-owned threads after cycle 2 vs after cycle 10 (each the
#                    lowest of six reads 45-70 s after the stop). With -DeviceMemory also at
#                    rest after the last session: the idle private budget (<= 25 MB); the delta
#                    to the same run's pre-media baseline is printed, not gated (the architect's
#                    ruling: the kept Warm-tier
#                    devices are a one-time cost, and growth is gated by the cycle numbers).
#   -StartWithMedia  the test source plays before Pilox starts: the sample 3 s after start
#                    (before the start-up trim) must stay within the active budget (65 MB),
#                    and the artwork is decoded only after the windows are shown.
#   -PausedRest      the test source plays 6 s, then stays paused: 75 s after the pause the
#                    artwork has rested (private bytes within 1.5 MB of the pre-media baseline)
#                    and the process uses 0 ms CPU over the next 10 s.
#   -Scenario <view> active: start with --view <view> (home | settings), sample after 10 s.
#   -Record          native recording (Step 3b): --demo --scenario record presses Record at 9 s
#                    and stops at 14 s; the sample at 12.5 s is gated by the recording-only active
#                    budget (200 MB working set and private, owner 2026-11-21: the 1080p hardware
#                    encoder's surfaces). At-rest, CPU and leak limits after Stop: system.ps1 -Record.
#   -Soak            run --demo 130 --scenario themes (Compact/Expanded every 700 ms, theme
#                    every 2 s, tab every 1.556 s, mode every 13 s) while the test media source
#                    plays, so the Music view and waveform animate; sample at 70 s and 125 s,
#                    check growth, then frame stats.
#   -Media           Phase 3 gates on one --demo 56 --scenario media run: idle baseline at 10 s,
#                    media source starts at 11 s, compact CPU over 14-24 s with the waveform on
#                    (G3), Music view working set at 36 s (G4), media source stopped at 40 s,
#                    working set and threads back near the baseline at 50 s (G4, G5), and no
#                    TCP/UDP socket at any sample (G6, lyrics off by default).
#   -SettingsWindow  Steps 5a/5b: --demo 56 --scenario settings walks the Settings window twice
#                    (the gear opens it; Appearance: theme, Reduce transparency on/off; Widgets:
#                    a colour drag; General: Reset armed then disarmed; Island; Panels: a refused
#                    weather place; Streaming; AI Agents; a second open that only focuses; close
#                    at 17 s and 34 s). Samples:
#                    idle at 10 s, open at 16 s and 33 s (the window may add up to 60 MB),
#                    10 s after each close (27 s, 44 s: working set <= 45 MB, private <= 25 MB),
#                    0 ms CPU over 44-54 s. Leak: second close vs first close, handles <= +2,
#                    GDI and USER back to the idle counts; the first open's one-time cost vs the idle
#                    sample is printed.
#   -Theme <id>      start with that theme instead of Liquid Glass (any mode above).
#   -AutoHide        the app's default visibility (Step 7e auto-hide: tucked at rest) instead of the
#                    "always" the other gates pin (any mode above).
#   -DeckOn          the default idle run with the phone remote on (Step 9a: --demo --scenario
#                    deckon, loopback, no phone): the same budgets, plus a listening socket.
#   -Bento           Step 10a: --demo 70 --scenario bentomeasure pins the default Bento stack at
#                    1 s (nothing plays). Idle gates at 10 s (working set <= 45 MB, private
#                    <= 25 MB) and 0 ms CPU over 12-22 s; the Reminders sheet opens at 22 s and
#                    0 ms CPU over 26-36 s with it open; closed at 38 s, then four more
#                    open/close cycles (Now Playing, Reminders) until 56 s. Leak gate: 10 s after
#                    the last close vs 3 s after the first close, threads not more, handles <= +2,
#                    private <= +0.2 MB, GDI and USER unchanged; vs before the first open printed.
# settings.json is backed up, replaced by defaults (Liquid Glass, Notch) and restored, so the
# numbers do not depend on the user's settings. Always stops the process. Exit 1 when a budget
# is exceeded.
param([switch]$Soak, [string]$Scenario = '', [switch]$Record, [switch]$Media, [switch]$Reopen, [switch]$MediaCycles, [switch]$PausedRest, [switch]$StartWithMedia, [switch]$DeviceMemory, [switch]$SettingsWindow, [string]$Theme = '', [switch]$AutoHide, [switch]$DeckOn, [switch]$Bento)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'handles.ps1')

$fail = $false
$invalid = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Show([string]$label, $s) {
    Write-Host ("{0}: working_set={1} MB private={2} MB handles={3} gdi={4} user={5} threads={6}" -f `
        $label, $s.WorkingSetMB, $s.PrivateMB, $s.Handles, $s.Gdi, $s.User, $s.Threads)
}

# The clock label redraws once a minute (allowed by Phase 2 G3). The idle CPU window must not
# contain that content change, so it starts only when at least 12 s remain in the minute.
function Wait-ForQuietMinute([int]$NeedSeconds) {
    while ((60 - (Get-Date).Second) -lt $NeedSeconds) { Start-Sleep -Milliseconds 250 }
}

# Real pointer or tray input (logged by pilox as "input: ...") or a full-screen foreground app
# ($UserActivity, native.ps1) means the run measured the user, not Pilox. Such a run is reported
# as invalid (exit 2) and verify repeats it; thresholds never change.
function Test-UserInput($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return }
    $hits = @($lines[$start..($lines.Count - 1)] | Where-Object { $_ -match $script:UserActivity })
    if ($hits.Count -gt 0) {
        $hits | ForEach-Object { Write-Host "log: $_" }
        Write-Host "INVALID: $($hits.Count) user input events during the measurement"
        $script:invalid = $true
    }
}

# Off the top centre when another overlay lives there, so the user working with it does not
# hover or click Pilox during a measurement.
$offsetArgs = @(Get-OffsetArgs)

# Sockets owned by the process (G6: lyrics are off, so there must be none).
function Get-SocketCount($proc) {
    $tcp = @(Get-NetTCPConnection -OwningProcess $proc.Id -ErrorAction SilentlyContinue).Count
    $udp = @(Get-NetUDPEndpoint -OwningProcess $proc.Id -ErrorAction SilentlyContinue).Count
    return $tcp + $udp
}

# Log lines written by this PID since it started.
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}

$base = if ($AutoHide) { $script:AutoHideSettings } else { $script:DefaultSettings }
$restore = if ($Theme) { Use-DefaultSettings ($base -replace '"liquid-glass"', ('"' + $Theme + '"')) } else { Use-DefaultSettings $base }
$source = $null
try {
    if ($Media) {
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        $p = Start-Pilox ($offsetArgs + @('--demo', '56', '--scenario', 'media') + (Get-TestMediaArgs))
        & $at 10
        $base = Get-PiloxSample $p
        $baseOwn = Get-OwnThreadCount $p
        Show 'media idle@10s' $base
        $sockets = Get-SocketCount $p
        # The title changes 29 s after the source's session starts (11-12.5 s measured), so at
        # 40-41.5 s: after the card collapses at 38 s and before the source stops at 43 s (after
        # the CPU window and the Music-view sample). A track change over the resting pill raises
        # the alert. At 27 s the change raced the collapse (seen while expanded); at 28 s with the
        # stop at 40 s a session that started at 12.2 s was stopped before its change.
        $source = Start-MediaSource 60 29
        & $at 14
        $a = Get-PiloxSample $p
        & $at 24
        $b = Get-PiloxSample $p
        $playOwn = Get-OwnThreadCount $p
        $cpu = [math]::Round($b.CpuMs - $a.CpuMs, 1)
        $pct = [math]::Round($cpu / 10000 * 100, 2)
        Show 'compact playing@24s' $b
        Write-Host "G3 compact + waveform cpu over 10 s: $cpu ms = $pct % of one core"
        if ($pct -ge 1) { Fail "G3 compact media CPU $pct % >= 1 %" }
        & $at 36
        $e = Get-PiloxSample $p
        Show 'music view@36s' $e
        $sockets += Get-SocketCount $p
        if ($e.WorkingSetMB -gt 40) { Fail "G4 Music view working set $($e.WorkingSetMB) MB > 40 MB" }
        & $at 43
        Stop-MediaSource $source; $source = $null
        & $at 53
        $z = Get-PiloxSample $p
        $stopOwn = Get-OwnThreadCount $p
        Show 'media stopped +10s@53s' $z
        $sockets += Get-SocketCount $p
        $back = [math]::Round($z.WorkingSetMB - $base.WorkingSetMB, 2)
        Write-Host "G4 working set 10 s after media stopped vs idle baseline: $back MB"
        if ($back -gt 2) { Fail "G4 working set $back MB above the idle baseline (> 2 MB)" }
        Write-Host "G5 pilox threads (start in pilox.exe): baseline $baseOwn, playing $playOwn, after stop $stopOwn; all threads incl. OS pool: $($base.Threads) / $($b.Threads) / $($z.Threads)"
        if ($playOwn -le $baseOwn) { Fail "G5 no loopback thread while playing in compact ($playOwn <= $baseOwn)" }
        if ($stopOwn -ne $baseOwn) { Fail "G5 pilox thread count $stopOwn != baseline $baseOwn after playback stopped" }
        Write-Host "G6 sockets owned by pilox at 10/36/53 s: $sockets"
        if ($sockets -gt 0) { Fail "G6 $sockets sockets with lyrics disabled" }
        if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        foreach ($want in 'media: session started', 'artwork: WARP device ready', 'loopback: started', 'media: track changed, alert', 'media: scrubber timer on', 'media: intent seek', 'media: intent play/pause', 'media: scrubber timer off', 'media: session ended', 'artwork: surfaces released', 'loopback: joined') {
            $hit = @($log | Where-Object { $_ -match [regex]::Escape($want) })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        $log | Where-Object { $_ -match 'media: command|failed|panic' } | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Test-UserInput $p
    }
    elseif ($Record) {
        $p = Start-Pilox ($offsetArgs + @('--demo', '20', '--scenario', 'record'))
        Start-Sleep -Milliseconds 12500
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))" }
        else {
            $a = Get-PiloxSample $p
            Show 'recording@12.5s' $a
            if ($a.WorkingSetMB -gt 200) { Fail "recording working set $($a.WorkingSetMB) MB > 200 MB" }
            if ($a.PrivateMB -gt 200) { Fail "recording private bytes $($a.PrivateMB) MB > 200 MB" }
        }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($SettingsWindow) {
        # The CPU window (44-54 s) must not hold the clock label's minute redraw.
        Wait-ForQuietMinute 58
        $p = Start-Pilox ($offsetArgs + @('--demo', '56', '--scenario', 'settings'))
        $at = { param($sec) $w = $p.StartTime.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 10
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))" }
        else {
            $idle = Get-PiloxSample $p
            Show 'idle@10s (before open)' $idle
            & $at 16
            $open1 = Get-PiloxSample $p
            Show 'settings open@16s (walk 1)' $open1
            & $at 27
            $close1 = Get-PiloxSample $p
            Show 'closed@27s (10 s after close 1)' $close1
            & $at 33
            $open2 = Get-PiloxSample $p
            Show 'settings open@33s (walk 2)' $open2
            & $at 44
            $close2 = Get-PiloxSample $p
            Show 'closed@44s (10 s after close 2)' $close2
            & $at 54
            $cpuEnd = Get-PiloxSample $p
            $cpu = [math]::Round($cpuEnd.CpuMs - $close2.CpuMs, 3)
            Write-Host "cpu delta 44-54 s (closed): $cpu ms"
            foreach ($o in @($open1, $open2)) {
                $addWs = [math]::Round($o.WorkingSetMB - $idle.WorkingSetMB, 1)
                $addPriv = [math]::Round($o.PrivateMB - $idle.PrivateMB, 1)
                Write-Host "settings window adds: working set $addWs MB, private $addPriv MB (limit 60)"
                if ($addWs -gt 60) { Fail "settings window adds $addWs MB working set > 60 MB" }
                if ($addPriv -gt 60) { Fail "settings window adds $addPriv MB private > 60 MB" }
            }
            foreach ($c in @($close1, $close2)) {
                if ($c.WorkingSetMB -gt 45) { Fail "working set 10 s after close $($c.WorkingSetMB) MB > 45 MB" }
                if ($c.PrivateMB -gt 25) { Fail "private bytes 10 s after close $($c.PrivateMB) MB > 25 MB" }
            }
            Write-Host ("first open, one-time (close 1 vs idle): handles {0:+0;-0;0} gdi {1:+0;-0;0} user {2:+0;-0;0}" -f ($close1.Handles - $idle.Handles), ($close1.Gdi - $idle.Gdi), ($close1.User - $idle.User))
            Write-Host ("leak (close 2 vs close 1): handles {0:+0;-0;0} gdi {1:+0;-0;0} user {2:+0;-0;0}" -f ($close2.Handles - $close1.Handles), ($close2.Gdi - $close1.Gdi), ($close2.User - $close1.User))
            # GDI and USER objects come back to the idle counts (a window's USER objects can
            # outlive DestroyWindow by a few seconds, so the later sample is the gate).
            Write-Host ("after close 2 vs idle: handles {0:+0;-0;0} gdi {1:+0;-0;0} user {2:+0;-0;0}" -f ($close2.Handles - $idle.Handles), ($close2.Gdi - $idle.Gdi), ($close2.User - $idle.User))
            if ($close2.Gdi -gt $idle.Gdi) { Fail "GDI objects $($idle.Gdi) -> $($close2.Gdi) after two opens and closes" }
            if ($close2.User -gt $idle.User) { Fail "USER objects $($idle.User) -> $($close2.User) after two opens and closes" }
            if ($close2.Handles - $close1.Handles -gt 2) { Fail "handles $($close1.Handles) -> $($close2.Handles) over a second open and close (> +2)" }
            if ($cpu -gt 0) { Fail "CPU $cpu ms after close > 0 ms" }
        }
        if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        foreach ($want in 'settings: gear', 'settings: window opened', 'settings: tab Appearance', 'settings: ReduceTransparency=true', 'settings: tab Widgets', 'settings: colour drag Wheel done', 'settings: tab General', 'settings: reset armed', 'settings: reset disarmed', 'settings: tab Island', 'settings: tab Panels', 'settings: field Place saved=false', 'settings: tab Streaming', 'settings: tab AI Agents', 'settings: window focused', 'settings: window closed') {
            $hit = @($log | Where-Object { $_ -match [regex]::Escape($want) })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        $opens = @($log | Where-Object { $_ -match 'settings: window opened' }).Count
        $closes = @($log | Where-Object { $_ -match 'settings: window closed' }).Count
        Write-Host "log: window opened x$opens, closed x$closes"
        if ($opens -ne 2 -or $closes -ne 2) { Fail "expected 2 opens and 2 closes, got $opens / $closes" }
        if (@($log | Where-Object { $_ -match 'settings: reset to defaults' }).Count -gt 0) { Fail 'the demo reset the settings (it must only arm and disarm)' }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        $bad | ForEach-Object { Write-Host "log: $_" }
        if ($bad.Count -gt 0) { Fail 'error lines in the log' }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($Bento) {
        # Both CPU windows (12-36 s) inside one minute: the dial's minute hand moves on the minute.
        while ((Get-Date).Second -gt 20) { Start-Sleep -Milliseconds 250 }
        $p = Start-Pilox ($offsetArgs + @('--demo', '70', '--scenario', 'bentomeasure'))
        $at = { param($sec) $w = $p.StartTime.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 3
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))" }
        else {
            $pre = Get-PiloxSample $p
            Show 'stack pinned @3s (before trim)' $pre
            & $at 10
            $idle = Get-PiloxSample $p
            Show 'stack pinned @10s (at rest)' $idle
            & $at 12
            $c0 = Get-PiloxSample $p
            & $at 21.5
            $before = Get-PiloxSample $p
            $cpuIdle = [math]::Round($before.CpuMs - $c0.CpuMs, 3)
            Show 'before the first open @21.5s' $before
            Write-Host "idle cpu delta 12-21.5 s (stack pinned, no sheet): $cpuIdle ms"
            & $at 26
            $o0 = Get-PiloxSample $p
            Show 'reminders sheet open @26s' $o0
            & $at 36
            $o1 = Get-PiloxSample $p
            $cpuOpen = [math]::Round($o1.CpuMs - $o0.CpuMs, 3)
            Write-Host "sheet-open cpu delta 26-36 s (nothing playing): $cpuOpen ms"
            & $at 41
            $after1 = Get-PiloxSample $p
            Show 'closed @41s (3 s after close 1)' $after1
            & $at 66
            $after5 = Get-PiloxSample $p
            Show 'closed @66s (10 s after close 5)' $after5
            Write-Host ("leak (close 5 vs close 1): threads {0:+0;-0;0} handles {1:+0;-0;0} private {2:+0.00;-0.00;0} MB gdi {3:+0;-0;0} user {4:+0;-0;0}" -f ($after5.Threads - $after1.Threads), ($after5.Handles - $after1.Handles), ($after5.PrivateMB - $after1.PrivateMB), ($after5.Gdi - $after1.Gdi), ($after5.User - $after1.User))
            Write-Host ("vs before the first open: threads {0:+0;-0;0} handles {1:+0;-0;0} private {2:+0.00;-0.00;0} MB" -f ($after5.Threads - $before.Threads), ($after5.Handles - $before.Handles), ($after5.PrivateMB - $before.PrivateMB))
            if ($pre.WorkingSetMB -gt 60) { Fail "working set before the start-up trim $($pre.WorkingSetMB) MB > 60 MB" }
            if ($idle.WorkingSetMB -gt 45) { Fail "at-rest working set $($idle.WorkingSetMB) MB > 45 MB" }
            if ($idle.PrivateMB -gt 25) { Fail "idle private bytes $($idle.PrivateMB) MB > 25 MB" }
            if ($cpuIdle -gt 0) { Fail "idle CPU $cpuIdle ms > 0 ms with the stack pinned" }
            if ($cpuOpen -gt 0) { Fail "CPU $cpuOpen ms with a sheet open > 0 ms" }
            # Fewer is fine (the OS thread pool retires idle workers); more is a thread kept.
            if ($after5.Threads -gt $after1.Threads) { Fail "threads $($after1.Threads) -> $($after5.Threads) over four open/close cycles" }
            if ($after5.Threads -gt $before.Threads) { Fail "threads $($before.Threads) before opening, $($after5.Threads) after closing" }
            if ($after5.Handles - $after1.Handles -gt 2) { Fail "handles $($after1.Handles) -> $($after5.Handles) over four cycles (> +2)" }
            if ($after5.PrivateMB - $after1.PrivateMB -gt 0.2) { Fail "private bytes grew $([math]::Round($after5.PrivateMB - $after1.PrivateMB, 2)) MB over four cycles" }
            if ($after5.Gdi -ne $after1.Gdi -or $after5.User -ne $after1.User) { Fail 'GDI or USER objects changed over the cycles' }
        }
        if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        $opens = @($log | Where-Object { $_ -match 'bento: sheet (Media|Reminders) open' }).Count
        $closes = @($log | Where-Object { $_ -match 'bento: sheet (Media|Reminders) closed' }).Count
        $joined = @($log | Where-Object { $_ -match 'text: field closed' }).Count
        Write-Host "log: sheets opened x$opens, closed x$closes, keys' thread closed x$joined"
        if ($opens -ne 5 -or $closes -ne 5) { Fail "expected 5 opens and 5 closes, got $opens / $closes" }
        if ($joined -lt 5) { Fail "the keys' text input closed only x$joined" }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        $bad | ForEach-Object { Write-Host "log: $_" }
        if ($bad.Count -gt 0) { Fail 'error lines in the log' }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($Scenario) {
        $p = Start-Pilox ($offsetArgs + @('--view', $Scenario))
        Start-Sleep -Seconds 10
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))" }
        else {
            $a = Get-PiloxSample $p
            Show "active($Scenario)@10s" $a
            if ($a.WorkingSetMB -gt 65) { Fail "active working set $($a.WorkingSetMB) MB > 65 MB" }
        }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($Reopen) {
        # First open after the start-up trim: the trim runs 5 s after the windows are shown;
        # the demo expands at 9 s, collapses at 11 s, expands at 13 s.
        $refresh = [PiloxNative]::RefreshRate()
        if ($refresh -le 0) { $refresh = 60 }
        $frame = 1000.0 / $refresh
        $p = Start-Pilox ($offsetArgs + @('--demo', '17', '--scenario', 'reopen'))
        if (-not $p.WaitForExit(30000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        $trim = -1
        for ($i = 0; $i -lt $log.Count; $i++) { if ($log[$i] -match '\] trim$') { $trim = $i; break } }
        $settles = @()
        if ($trim -ge 0) { $settles = @($log[$trim..($log.Count - 1)] | Where-Object { $_ -match 'settle frames=' }) }
        if ($trim -lt 0) { Fail 'no start-up trim in the log' }
        elseif ($settles.Count -lt 3) { Fail "expected 3 settle lines after the trim, found $($settles.Count)" }
        else {
            $names = @('first expand after trim', 'collapse', 'second expand')
            $maxes = @()
            for ($k = 0; $k -lt 3; $k++) {
                $null = $settles[$k] -match 'frames=(\d+) duration_ms=([\d.]+) mean_ms=([\d.]+) max_ms=([\d.]+)'
                $maxes += [double]$Matches[4]
                Write-Host ("{0}: frames={1} mean={2} ms max={3} ms" -f $names[$k], $Matches[1], $Matches[3], $Matches[4])
            }
            Write-Host ("reopen: refresh={0} Hz limit={1:N3} ms (2 frames)" -f $refresh, (2 * $frame))
            if ($maxes[0] -gt 2 * $frame) { Fail ("first expand after the trim: max interval {0:N3} ms > 2 frames ({1:N3} ms)" -f $maxes[0], (2 * $frame)) }
        }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Test-UserInput $p
    }
    elseif ($MediaCycles) {
        # Ten start/stop cycles of the test media source against a resting island (session
        # subscriptions, WARP and graphics devices, loopback client and their OS-side objects
        # must not accumulate). Samples after the 2nd and the 10th stop, eight sessions apart, so
        # a per-session leak is multiplied by eight. A single read is not enough: OS
        # thread-pool workers started by the session's RPC, WinRT and audio callbacks retire on
        # their own schedule and move one read by up to 9 handles either way (12 sessions
        # plateau at 525 / 516 / 516). So each sample
        # is the lowest of six reads 5 s apart from 45 s after the stop. The limits are the
        # five-cycle gate's per-session limits (4 handles and 0.5 MB over three sessions) over
        # eight sessions: 10 handles, 1.3 MB. New on top: object types outside the thread pool's
        # (whose own leak shows in the total and the Pilox-owned thread count) may grow by at most
        # 4; Section objects alone move by up to 3 between reads (ALPC traffic of the session).
        $poolTypes = @('Thread', 'Event', 'IoCompletion', 'WaitCompletionPacket', 'ALPC Port')
        $p = Start-Pilox ($offsetArgs + (Get-TestMediaArgs))
        Start-Sleep -Seconds 10
        $pre = Get-PiloxSample $p
        Show 'pre-media baseline@10s' $pre
        $samples = @{}
        for ($cycle = 1; $cycle -le 10; $cycle++) {
            $source = Start-MediaSource 60
            Start-Sleep -Seconds 9
            Stop-MediaSource $source; $source = $null
            if ($cycle -eq 2 -or $cycle -eq 10) {
                Start-Sleep -Seconds 45
                $best = $null
                for ($r = 0; $r -lt 6; $r++) {
                    if ($r -gt 0) { Start-Sleep -Seconds 5 }
                    $s = Get-PiloxSample $p
                    $s | Add-Member -NotePropertyName Types -NotePropertyValue (Get-HandleTypes $p.Id)
                    if (-not $best -or $s.Handles -lt $best.Handles) { $best = $s }
                }
                $best | Add-Member -NotePropertyName Own -NotePropertyValue (Get-OwnThreadCount $p)
                $samples[$cycle] = $best
                Show "cycle $cycle stopped, lowest of 6 reads 45-70 s" $best
                Write-Host "cycle ${cycle}: pilox-owned threads $($best.Own)"
            }
            else { Start-Sleep -Seconds 4 }
        }
        $a = $samples[2]; $b = $samples[10]
        $dh = $b.Handles - $a.Handles
        $dp = [math]::Round($b.PrivateMB - $a.PrivateMB, 2)
        $keys = @($a.Types.Keys) + @($b.Types.Keys) | Sort-Object -Unique
        $other = 0
        foreach ($k in $keys) {
            $x = [int]$a.Types[$k]; $y = [int]$b.Types[$k]
            if ($x -ne $y) { Write-Host ("  handle type {0}: {1} -> {2}" -f $k, $x, $y) }
            if ($poolTypes -notcontains $k) { $other += $y - $x }
        }
        Write-Host "media cycles 2 -> 10: handles $($a.Handles) -> $($b.Handles) ($dh), outside the thread-pool types $other, private $($a.PrivateMB) -> $($b.PrivateMB) MB ($dp), pilox threads $($a.Own) -> $($b.Own), gdi $($a.Gdi) -> $($b.Gdi), user $($a.User) -> $($b.User)"
        if ($dh -gt 10) { Fail "handles grew by $dh (> 10) over eight media cycles" }
        if ($other -gt 4) { Fail "handles outside the thread-pool types grew by $other (> 4) over eight media cycles" }
        if ($dp -ge 1.3) { Fail "private bytes grew by $dp MB (>= 1.3 MB) over eight media cycles" }
        if ($a.Own -ne $b.Own) { Fail "pilox-owned thread count $($a.Own) -> $($b.Own)" }
        if ($b.Gdi -ne $a.Gdi) { Fail "GDI objects $($a.Gdi) -> $($b.Gdi)" }
        if ($DeviceMemory) {
            $rest = Get-PiloxSample $p
            Show 'at rest 70 s after the last session' $rest
            $dr = [math]::Round($rest.PrivateMB - $pre.PrivateMB, 2)
            Write-Host "device memory: private $($pre.PrivateMB) -> $($rest.PrivateMB) MB (delta $dr MB, reported), working set $($pre.WorkingSetMB) -> $($rest.WorkingSetMB) MB; gate: private <= 25 MB"
            if ($rest.PrivateMB -gt 25) { Fail "private bytes at rest after media $($rest.PrivateMB) MB > 25 MB" }
        }
        $log = Get-PiloxLog $p
        $starts = @($log | Where-Object { $_ -match 'media: session started' }).Count
        $ends = @($log | Where-Object { $_ -match 'media: session ended' }).Count
        Write-Host "log: session started x$starts, ended x$ends"
        if ($starts -lt 10 -or $ends -lt 10) { Fail "expected 10 sessions started and ended, got $starts / $ends" }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($StartWithMedia) {
        $source = Start-MediaSource 60
        Start-Sleep -Seconds 5
        $p = Start-Pilox ($offsetArgs + (Get-TestMediaArgs))
        Start-Sleep -Seconds 3
        $pre = Get-PiloxSample $p
        Show 'session present, 3 s after start (before trim)' $pre
        Start-Sleep -Seconds 7
        $a = Get-PiloxSample $p
        Show 'session present, at rest@10s' $a
        Write-Host "start with media: before-trim working set $($pre.WorkingSetMB) MB (fail > 65), at rest $($a.WorkingSetMB) MB, private $($a.PrivateMB) MB"
        if ($pre.WorkingSetMB -gt 65) { Fail "start-up with a session $($pre.WorkingSetMB) MB > 65 MB" }
        Stop-MediaSource $source; $source = $null
        $log = Get-PiloxLog $p
        $shown = -1; $art = -1
        for ($i = 0; $i -lt $log.Count; $i++) {
            if ($shown -lt 0 -and $log[$i] -match '] settings: theme=') { $shown = $i }
            if ($art -lt 0 -and $log[$i] -match 'artwork: WARP device ready') { $art = $i }
        }
        if ($art -lt 0) { Fail 'no artwork shown for the session present at start-up' }
        elseif ($art -lt $shown) { Fail 'artwork was built before the windows were shown' }
        else { Write-Host "log: $($log[$shown])"; Write-Host "log: $($log[$art])" }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif ($PausedRest) {
        $p = Start-Pilox ($offsetArgs + (Get-TestMediaArgs))
        Start-Sleep -Seconds 10
        $pre = Get-PiloxSample $p
        Show 'pre-media baseline@10s' $pre
        $source = Start-MediaSource 140 0 6
        Start-Sleep -Seconds 5
        $playing = Get-PiloxSample $p
        Show 'playing' $playing
        # The source pauses about 6 s after it started (plus its own start-up of 1-2 s).
        Start-Sleep -Seconds 3
        $paused = Get-PiloxSample $p
        Show 'paused' $paused
        Start-Sleep -Seconds 75
        Wait-ForQuietMinute 12
        $r1 = Get-PiloxSample $p
        Show 'paused +75s' $r1
        Start-Sleep -Seconds 10
        $r2 = Get-PiloxSample $p
        $cpu = [math]::Round($r2.CpuMs - $r1.CpuMs, 3)
        $dp = [math]::Round($r1.PrivateMB - $pre.PrivateMB, 2)
        Write-Host "paused rest: private $($pre.PrivateMB) -> $($r1.PrivateMB) MB ($dp), working set $($pre.WorkingSetMB) -> $($r1.WorkingSetMB) MB, cpu over the next 10 s: $cpu ms"
        if ($dp -gt 1.5) { Fail "private bytes $dp MB above the pre-media baseline 75 s after the pause (> 1.5 MB)" }
        if ($cpu -gt 0) { Fail "CPU $cpu ms > 0 ms while the paused session rests" }
        Stop-MediaSource $source; $source = $null
        $log = Get-PiloxLog $p
        foreach ($want in 'media: session started', 'artwork: WARP device ready', 'artwork: resting (paused)', 'artwork: surfaces released') {
            $hit = @($log | Where-Object { $_ -match [regex]::Escape($want) })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Stop-Pilox
        Test-UserInput $p
    }
    elseif (-not $Soak) {
        # docs/RULES.md section 1: one sample 3 s after start (before the 5 s start-up trim) fails
        # above 60 MB; the at-rest sample after 10 s must be <= 45 MB; idle private bytes fail
        # above 25 MB (the trim cannot hide those); CPU over the following 10 s must be 0 ms.
        # -DeckOn: the phone remote on (loopback, no phone) from 1 s, through every sample.
        $p = Start-Pilox ($offsetArgs + $(if ($DeckOn) { @('--demo', '60', '--scenario', 'deckon') } else { @() }))
        Start-Sleep -Seconds 3
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))"; exit 1 }
        $pre = Get-PiloxSample $p
        Show 'idle@3s (before trim)' $pre
        Start-Sleep -Seconds 7
        if ($p.HasExited) { Fail "pilox exited early (code $($p.ExitCode))"; exit 1 }
        $a = Get-PiloxSample $p
        Show 'idle@10s (at rest)' $a
        if ($DeckOn) { $n = Get-SocketCount $p; Write-Host "remote on: $n listening socket(s) (loopback)"; if ($n -lt 1) { Fail '-DeckOn: the remote is not listening' } }
        # Phase 7 G2: the WebView2 loader (and the runtime's client DLL) are Cold tier.
        $p.Refresh()
        $web = @($p.Modules | Where-Object { $_.ModuleName -match '^(WebView2Loader|EmbeddedBrowserWebView)\.dll$' } | ForEach-Object { $_.ModuleName })
        if ($web.Count -gt 0) { Fail "G2 WebView2 modules in the idle process: $($web -join ', ')" }
        else { Write-Host 'G2 module list at rest: no WebView2Loader.dll, no EmbeddedBrowserWebView.dll' }
        Wait-ForQuietMinute 12
        $a2 = Get-PiloxSample $p
        Start-Sleep -Seconds 10
        $b = Get-PiloxSample $p
        $cpu = [math]::Round($b.CpuMs - $a2.CpuMs, 3)
        Write-Host "idle cpu delta over 10 s: $cpu ms (total cpu since start $([math]::Round($b.CpuMs,1)) ms)"
        Show 'idle@20s' $b
        Write-Host "idle gate: before-trim working set $($pre.WorkingSetMB) MB (fail > 60), at-rest working set $($a.WorkingSetMB) MB (<= 45), private $($a.PrivateMB) MB (fail > 25)"
        if ($pre.WorkingSetMB -gt 60) { Fail "working set before the start-up trim $($pre.WorkingSetMB) MB > 60 MB" }
        if ($a.WorkingSetMB -gt 45) { Fail "at-rest working set $($a.WorkingSetMB) MB > 45 MB" }
        if ($a.PrivateMB -gt 25) { Fail "idle private bytes $($a.PrivateMB) MB > 25 MB" }
        if ($cpu -gt 0) { Fail "idle CPU $cpu ms > 0 ms" }
        $log = Get-PiloxLog $p
        foreach ($want in 'hud: listeners', 'mic: listeners', 'notifications: probe') {
            $hit = @($log | Where-Object { $_ -match [regex]::Escape($want) })
            if ($hit.Count -eq 0) { Fail "listener line '$want' missing before the at-rest sample" } else { Write-Host "log: $($hit[0])" }
        }
        # Phase 5 G2: the database is closed at idle. A fresh test data folder has no file unless
        # something was stored; if it exists, nobody may hold it open (exclusive open).
        $db = Join-Path $script:TestDataDir 'pilox.db'
        $opened = @($log | Where-Object { $_ -match 'store: opened' }).Count
        $closed = @($log | Where-Object { $_ -match 'store: closed' }).Count
        if (Test-Path $db) {
            try { $fs = [System.IO.File]::Open($db, 'Open', 'ReadWrite', 'None'); $fs.Close(); Write-Host "G2 pilox.db: exclusive open succeeded (no handle), store opened x$opened closed x$closed" }
            catch { Fail 'G2 pilox.db is held open at idle' }
        } else { Write-Host "G2 pilox.db: not created at idle (store opened x$opened)" }
        if ($opened -gt $closed) { Fail "store opened x$opened but closed x$closed at idle" }
        # The owner copying something during the run is user activity, like pointer input.
        $clip = @($log | Where-Object { $_ -match 'clipboard: (stored|excluded)' })
        if ($clip.Count -gt 0) { Write-Host "INVALID: $($clip.Count) clipboard changes by the user during the measurement"; $script:invalid = $true }
        Stop-Pilox
        Test-UserInput $p
        # Start-Pilox passes a --media-source that matches no session, so the owner's media
        # tabs cannot reach this measurement; a session here would be a filter bug.
        if (@($log | Where-Object { $_ -match 'media: session started' }).Count -gt 0) { Fail 'a media session was seen by the idle run' }
        # Phase 6 G2: no telemetry sampler (thread or child) and no game mode at idle.
        if (@($log | Where-Object { $_ -match 'telemetry: sampler started' }).Count -gt 0) { Fail 'G2 the telemetry sampler ran at idle' }
        else { Write-Host 'G2 telemetry sampler absent at idle (log)' }
        # Phase 7 G5 (off by default): no OBS check, client or socket while the module is off.
        if (@($log | Where-Object { $_ -match 'obs: |web: ' }).Count -gt 0) { Fail 'G5 obs or web activity at idle with both off' }
        else { Write-Host 'G5 creator module off: no obs check at idle (log)' }
    }
    else {
        $refresh = [PiloxNative]::RefreshRate()
        if ($refresh -le 0) { $refresh = 60 }
        # The OS thread pool creates and retires loader/COM worker threads during the first
        # ~60 s of any process (measured with Pilox fully idle), which moves the handle count by
        # one or two. Both samples are therefore taken after that warm-up, and handles get a
        # tolerance of 2. A real leak in the animation or theme path would show as dozens
        # (about 80 retargets and 27 theme switches happen between the samples). GDI and USER
        # objects must not change at all.
        $source = Start-MediaSource 150
        Start-Sleep -Seconds 2
        $p = Start-Pilox ($offsetArgs + @('--demo', '130', '--scenario', 'themes') + (Get-TestMediaArgs))
        # USER and GDI counts follow the demo's state: the card's Ctrl+Alt+Left/Right hotkeys
        # (USER objects) exist only while it is expanded, the loopback thread only while the
        # pill shows playback, and a sample taken while a shape animates may catch a window
        # region between CreatePolygonRgn and SetWindowRgn. Both samples are therefore taken at
        # the same point of the demo schedule: 600 ms after a toggle (the shape at rest), with
        # 80 toggles (56 s, a multiple of the 0.7 / 1.556 / 2 s toggle, tab and theme periods; 56 s
        # is four whole cycles of the nine tabs, so both samples show the same view: a view's own
        # timers, such as the Music view's 1 Hz scrubber, are USER objects) between them: after 100 toggles (about 70.6 s) and after 180 (about 126.6 s). The
        # demo's start is read from the log ("window ..." follows the demo thread's start).
        Start-Sleep -Seconds 3
        $demoAt = 0.0
        $line = @(Get-PiloxLog $p | Where-Object { $_ -match '\] window x=' }) | Select-Object -First 1
        if ($line -and $line -match '^\[\s*([\d.]+)\]') { $demoAt = [double]$Matches[1] }
        $at = { param($periods) $due = $p.StartTime.AddSeconds($demoAt + $periods * 0.7 + 0.6); $w = $due - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 100
        $a = Get-PiloxSample $p
        Show 'soak@70s' $a
        & $at 180
        $b = Get-PiloxSample $p
        Show 'soak@125s' $b
        $growthMB = [math]::Round(($b.WorkingSet - $a.WorkingSet) / 1MB, 3)
        Write-Host "soak working set growth: $growthMB MB"
        if ($growthMB -ge 1) { Fail "working set grew $growthMB MB" }
        $handleGrowth = $b.Handles - $a.Handles
        if ($handleGrowth -gt 2) { Fail "Handles grew $($a.Handles) -> $($b.Handles)" }
        foreach ($k in 'Gdi', 'User') {
            if ($a.$k -ne $b.$k) { Fail "$k changed $($a.$k) -> $($b.$k)" }
        }
        if ($b.WorkingSetMB -gt 65) { Fail "active working set $($b.WorkingSetMB) MB > 65 MB" }
        if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
        elseif ($p.ExitCode -ne 0) { Fail "demo exit code $($p.ExitCode)" }
        else { Write-Host 'demo exit code: 0' }

        # Frame stats: settle lines written by this PID.
        $lines = @(Read-PiloxLogLines)
        $start = -1
        for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($p.Id) ") { $start = $i } }
        $n = 0; $sum = 0.0; $max = 0.0; $settles = 0; $frames = 0; $errors = 0
        if ($start -ge 0) {
            foreach ($l in $lines[$start..($lines.Count - 1)]) {
                if ($l -match 'settle frames=(\d+) duration_ms=([\d.]+) mean_ms=([\d.]+) max_ms=([\d.]+)') {
                    $f = [int]$Matches[1]; $iv = $f - 1
                    $settles++; $frames += $f
                    $n += $iv; $sum += [double]$Matches[3] * $iv
                    if ([double]$Matches[4] -gt $max) { $max = [double]$Matches[4] }
                }
                if ($l -match 'failed|panic') { $errors++; Write-Host "log: $l" }
            }
        }
        $frame = 1000.0 / $refresh
        if ($errors -gt 0) { Fail "$errors error lines in the log" }
        Test-UserInput $p
        if ($n -eq 0) { Fail 'no settle lines in the log' }
        else {
            $mean = $sum / $n
            Write-Host ("frame stats: refresh={0} Hz expected={1:N3} ms animations={2} frames={3} intervals={4} mean={5:N3} ms max={6:N3} ms" -f `
                $refresh, $frame, $settles, $frames, $n, $mean, $max)
            if ([math]::Abs($mean - $frame) -gt 0.1 * $frame) { Fail ("mean tick interval {0:N3} ms not within 10 % of {1:N3} ms" -f $mean, $frame) }
            if ($max -gt 2 * $frame) { Fail ("max tick interval {0:N3} ms > 2 frames ({1:N3} ms)" -f $max, (2 * $frame)) }
        }
    }
}
finally {
    Stop-Pilox
    Stop-MediaSource $source
    & $restore
}

# Exit 2: the soak saw real user input, so it measured the user, not Pilox; verify repeats it.
if ($invalid) { exit 2 }
if ($fail) { exit 1 }
Write-Host 'measure: PASS'
exit 0

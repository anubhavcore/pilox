# Phase 7 creator gates.
#   -Absent  G5: the creator module enabled with nothing listening on its port (a free loopback
#            port, never the owner's OBS): one reachability check per 30 s (the listener table,
#            no connect), no client thread, no socket, 0 ms CPU between the checks.
#   -Demo    the REC / LIVE pill driven by a fake OBS event stream (`--demo --scenario creator`,
#            the protocol's message shapes through the client's parser): the label's one-shot
#            runs while an output runs and is gone after the last stop (0 ms CPU after).
#   -Fake    the real client against a fake obs-websocket server on a free loopback port
#            (scripts\fakeobs.ps1): the WebSocket upgrade, the SHA-256 challenge (the server
#            checks the authentication string), the status requests and an output event.
# Game mode is off in these runs (the pill is what is measured; an owner's full-screen app
# would put the island in the strip). Exit 1 on a failed gate, 2 when real user input
# invalidated the run. A real OBS is an owner check.
param([switch]$Absent, [switch]$Demo, [switch]$Fake, [switch]$Shots)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')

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
function Want($log, [string]$text) {
    $hit = @($log | Where-Object { $_ -like "*$text*" })
    if ($hit.Count -eq 0) { Fail "log has no '$text'" } else { Write-Host "log: $($hit[0])" }
}
function Get-SocketCount($proc) {
    @(Get-NetTCPConnection -OwningProcess $proc.Id -ErrorAction SilentlyContinue).Count + @(Get-NetUDPEndpoint -OwningProcess $proc.Id -ErrorAction SilentlyContinue).Count
}
# A loopback port nothing listens on (from 4466 up; the owner's OBS default 4455 is skipped).
function Get-FreePort {
    for ($port = 4466; $port -lt 4566; $port++) {
        if (-not (Get-NetTCPConnection -State Listen -LocalPort $port -ErrorAction SilentlyContinue)) { return $port }
    }
    throw 'no free loopback port in 4466-4565'
}
# Captures only the island: a $WDip x $HDip rectangle at the top centre of its surface window
# (the rest of the screen is the owner's).
function Save-Island([string]$name, [int]$WDip = 240, [int]$HDip = 48) {
    [PiloxNative]::PerMonitorAware()
    $h = (Find-PiloxWindow 'PiloxSurface')
    $r = New-Object PiloxNative+RECT
    if ($h -eq [IntPtr]::Zero -or -not [PiloxNative]::GetWindowRect($h, [ref]$r)) { return }
    $k = [PiloxNative]::GetDpiForWindow($h) / 96.0
    $w = [int]($WDip * $k); $hh = [int]($HDip * $k)
    $x = [int](($r.Left + $r.Right) / 2 - $w / 2)
    $bmp = [PiloxScreen]::Capture($x, $r.Top, $w, $hh)
    Save-Png $bmp (Join-Path $script:Root "target\shots\$name.png"); $bmp.Dispose()
    Write-Host "saved target\shots\$name.png"
}

$offsetArgs = @(Get-OffsetArgs)
$base = '"theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off"'
$restore = $null
$server = $null
try {
    if ($Absent) {
        $port = Get-FreePort
        $restore = Use-DefaultSettings ('{ ' + $base + ', "creator": { "enabled": true, "obs_port": ' + $port + ', "obs_password": "gate-secret" } }')
        $p = Start-Pilox $offsetArgs
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 15
        $own0 = Get-OwnThreadCount $p; $s0 = Get-PiloxSample $p; $sock = Get-SocketCount $p
        & $at 40
        $own1 = Get-OwnThreadCount $p; $a = Get-PiloxSample $p; $sock += Get-SocketCount $p
        & $at 50
        $b = Get-PiloxSample $p; $sock += Get-SocketCount $p
        & $at 72
        $own2 = Get-OwnThreadCount $p; $c = Get-PiloxSample $p; $sock += Get-SocketCount $p
        $cpu = [math]::Round($b.CpuMs - $a.CpuMs, 3)
        Write-Host ("G5 port {0} (nothing listening): pilox threads at 15/40/72 s {1}/{2}/{3}; sockets over four samples {4}; CPU 40-50 s {5} ms; private {6} -> {7} MB" -f $port, $own0, $own1, $own2, $sock, $cpu, $s0.PrivateMB, $c.PrivateMB)
        if ($own1 -ne $own0 -or $own2 -ne $own0) { Fail "G5 a Pilox thread came and stayed while OBS is absent ($own0/$own1/$own2)" }
        if ($sock -gt 0) { Fail "G5 $sock sockets while OBS is absent" }
        if ($cpu -gt 0) { Fail "G5 CPU $cpu ms between two checks" }
        Stop-Pilox
        $log = Get-PiloxLog $p
        $probes = @($log | Where-Object { $_ -match '\[\s*([\d.]+)\] obs: probe listening=(\w+)' } | ForEach-Object {
                $null = $_ -match '\[\s*([\d.]+)\] obs: probe listening=(\w+)'; [pscustomobject]@{ T = [double]$Matches[1]; L = $Matches[2] } })
        Write-Host ("G5 checks at: {0} s (listening: {1})" -f (($probes | ForEach-Object { $_.T }) -join ', '), (($probes | ForEach-Object { $_.L } | Sort-Object -Unique) -join ','))
        if ($probes.Count -lt 2 -or $probes.Count -gt 3) { Fail "G5 $($probes.Count) checks in 72 s (want 2-3: one per 30 s)" }
        for ($i = 1; $i -lt $probes.Count; $i++) {
            $gap = $probes[$i].T - $probes[$i - 1].T
            if ($gap -lt 29.5) { Fail ("G5 two checks {0:N1} s apart (< 30 s)" -f $gap) }
        }
        if (@($probes | Where-Object { $_.L -ne 'false' }).Count -gt 0) { Fail 'G5 a check found a listener on the free port' }
        foreach ($bad in 'obs: client started', 'failed', 'panic') {
            if (@($log | Where-Object { $_ -match [regex]::Escape($bad) }).Count -gt 0) { Fail "log has '$bad'" }
        }
        if (@($log | Where-Object { $_ -match 'gate-secret' }).Count -gt 0) { Fail 'the password is in the log' }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
    }
    if ($Demo) {
        # The export watch: a test output file and a test Media Encoder log in target\export.
        $dir = Join-Path $script:Root 'target\export'
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $dir | Out-Null
        $out = Join-Path $dir 'Sequence 01.mp4'
        $ame = Join-Path $dir 'AMEEncodingLog.txt'
        [System.IO.File]::WriteAllText($ame, "11/17/2026 09:00:00 AM : Queue Started`r`n11/17/2026 09:00:09 AM : File Successfully Encoded`r`n11/17/2026 09:00:09 AM : Queue Stopped`r`n")
        $esc = { param($s) $s -replace '\\', '\\' }
        $restore = Use-DefaultSettings ('{ ' + $base + ', "creator": { "export_file": "' + (& $esc $out) + '", "ame_log": "' + (& $esc $ame) + '" } }')
        $p = Start-Pilox ($offsetArgs + @('--demo', '55', '--scenario', 'creator'))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 9.6
        $r0 = Get-PiloxSample $p
        if ($Shots) { & $at 11.3; Save-Island 'rec_pill'; & $at 15.3; Save-Island 'live_pill' }
        & $at 16.6
        $r1 = Get-PiloxSample $p
        if ($Shots) { & $at 22.8; Save-Island 'stream_tab' 440 220 }
        # The Export tile is clicked at 30 s; the "encoder" writes 31-33 s and logs its result
        # at 34 s (older lines in the log must not count: they predate the tracking).
        $chunk = New-Object byte[] (1MB)
        foreach ($sec in 31, 32, 33) {
            & $at $sec
            $f = [System.IO.File]::Open($out, 'Append', 'Write', 'ReadWrite'); $f.Write($chunk, 0, $chunk.Length); $f.Close()
        }
        & $at 34
        [System.IO.File]::AppendAllText($ame, " - Output File: $out`r`n - Encoding Time: 00:00:03`r`n11/17/2026 09:10:34 AM : File Successfully Encoded`r`n11/17/2026 09:10:34 AM : Queue Stopped`r`n")
        if ($Shots) { & $at 39.6; Save-Island 'export_alert' 320 52 }
        & $at 43
        $q0 = Get-PiloxSample $p
        & $at 53
        $q1 = Get-PiloxSample $p
        $recCpu = [math]::Round($r1.CpuMs - $r0.CpuMs, 1)
        $restCpu = [math]::Round($q1.CpuMs - $q0.CpuMs, 3)
        Write-Host ("pill label running 9.6-16.6 s (REC, then LIVE from 13 s; one redraw a second): CPU {0} ms ({1:N2} % of one core); after the outputs stopped and the export finished, 43-53 s: CPU {2} ms; private {3} MB" -f $recCpu, ($recCpu / 70), $restCpu, $q1.PrivateMB)
        if ($restCpu -gt 0) { Fail "CPU $restCpu ms after the outputs stopped and the export finished (a timer or the watch is left)" }
        if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
        $log = Get-PiloxLog $p
        foreach ($w in 'obs: identified', 'obs: record Starting active=false', 'obs: record Started active=true', 'rec: timer on', 'obs: stream Started active=true', 'obs: record Paused active=true', 'obs: record Resumed active=true', 'obs: stream Stopped active=false', 'obs: record Stopped active=false', 'rec: timer off', 'export: tracking=true', 'export: watch added', 'export: finished Done', 'hud: alert text', 'export: watch removed') { Want $log $w }
        $finished = @($log | Where-Object { $_ -match 'export: finished' })
        if ($finished.Count -ne 1) { Fail "export finished $($finished.Count) times (want 1)" }
        if (@($log | Where-Object { $_ -match [regex]::Escape($dir) -or $_ -match 'Sequence 01' }).Count -gt 0) { Fail 'a path is in the log' }
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
        $on = @($log | Where-Object { $_ -match 'rec: timer on' }).Count
        $off = @($log | Where-Object { $_ -match 'rec: timer off' }).Count
        Write-Host "log: rec timer on x$on, off x$off"
        if ($on -ne 1 -or $off -ne 1) { Fail "the label's one-shot chain started $on and ended $off times (want 1 and 1)" }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
    }
    if ($Fake) {
        $port = Get-FreePort
        $result = Join-Path $script:Root 'target\fakeobs.txt'
        Remove-Item $result -ErrorAction SilentlyContinue
        $server = Start-Process powershell -WindowStyle Hidden -PassThru -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'fakeobs.ps1'), '-Port', "$port", '-Password', 'gate-secret', '-Result', $result)
        Start-Sleep -Seconds 2
        $restore = Use-DefaultSettings ('{ ' + $base + ', "creator": { "enabled": true, "obs_port": ' + $port + ', "obs_password": "gate-secret" } }')
        $p = Start-Pilox $offsetArgs
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 9
        $own = Get-OwnThreadCount $p
        $sock = Get-SocketCount $p
        Write-Host "connected @9s: pilox threads $own, sockets $sock"
        if ($Shots) { Save-Island 'rec_pill_fake' }
        & $at 20
        $own2 = Get-OwnThreadCount $p
        $sock2 = Get-SocketCount $p
        Write-Host "after the server closed @20s: pilox threads $own2, sockets $sock2"
        if ($own2 -ge $own) { Fail "the client thread is still there after the session ended ($own -> $own2)" }
        if ($sock2 -gt 0) { Fail "$sock2 sockets after the session ended" }
        Stop-Pilox
        if (-not $server.WaitForExit(10000)) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
        $server = $null
        $srv = if (Test-Path $result) { Get-Content $result } else { @('no result file') }
        $srv | ForEach-Object { Write-Host "fake server: $_" }
        if (-not ($srv -contains 'auth=ok')) { Fail 'the fake server did not accept the authentication string' }
        if (-not ($srv -contains 'requests=2')) { Fail 'the fake server did not get the two status requests' }
        $log = Get-PiloxLog $p
        foreach ($w in 'obs: probe listening=true', 'obs: client started', 'obs: identified', 'obs: record Started active=true', 'rec: timer on', 'obs: record Stopped active=false', 'obs: session closed', 'obs: client joined') { Want $log $w }
        $bad = @($log | Where-Object { $_ -match 'failed|panic|gate-secret' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines (or the password) in the log' }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
    }
}
finally {
    Stop-Pilox
    if ($server) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
    if ($restore) { & $restore }
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'creator: FAIL'; exit 1 }
Write-Host 'creator: PASS'
exit 0

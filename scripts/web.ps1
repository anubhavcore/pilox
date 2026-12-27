# Phase 7 web drawer gates on one `--demo 113 --scenario web --web-local` run (the local page
# through NavigateToString: no network in the gate). One pinned test site in a test
# settings.json (the owner's file is backed up and restored).
#   G2  WebView2Loader.dll (and the runtime's EmbeddedBrowserWebView.dll) are not in the module
#       list before the first open, nor after the last close.
#   G3  3 s after each open: pilox.exe working set <= 65 MB. Its WebView2 child processes
#       (msedgewebview2.exe whose parent chain leads to this pilox.exe) are reported beside it.
#   G4  ten open/close cycles (the chat drawer joins cycle 5): zero WebView2 children 5 s after
#       each close; after the last close pilox.exe back within 2 MB of the idle sample (working
#       set and private bytes, both after a trim); handles stable (the lowest of cycles 1-3 vs
#       the lowest of cycles 8-10, the media-cycles rule: <= 10 over the run).
# Real sites, the real pop-out chat and the drawer's look are owner checks. Exit 1 on a failed
# gate, 2 when real user input invalidated the run. Always stops the processes it started.
param([switch]$Shots)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'handles.ps1')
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

# msedgewebview2.exe processes below $RootPid (by parent id, only through WebView2 processes).
function Get-WebViewChildren([int]$RootPid) {
    $all = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue)
    $found = @()
    $frontier = @($RootPid)
    while ($frontier.Count -gt 0) {
        $next = @()
        foreach ($p in $frontier) {
            foreach ($c in $all) {
                if ($c.ParentProcessId -eq $p -and $found -notcontains $c.ProcessId) { $found += $c.ProcessId; $next += $c.ProcessId }
            }
        }
        $frontier = $next
    }
    return $found
}

function Get-ChildSum([int[]]$Pids) {
    $ws = 0; $priv = 0; $cpu = 0.0
    foreach ($id in $Pids) {
        $q = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($q) { $ws += $q.WorkingSet64; $priv += $q.PrivateMemorySize64; $cpu += $q.TotalProcessorTime.TotalMilliseconds }
    }
    [pscustomobject]@{ Count = $Pids.Count; WorkingSetMB = [math]::Round($ws / 1MB, 2); PrivateMB = [math]::Round($priv / 1MB, 2); CpuMs = [math]::Round($cpu, 1) }
}

function Get-WebModules($proc) {
    $proc.Refresh()
    return @($proc.Modules | Where-Object { $_.ModuleName -match '^(WebView2Loader|EmbeddedBrowserWebView)\.dll$' } | ForEach-Object { $_.ModuleName })
}

$offsetArgs = @(Get-OffsetArgs)
# Game mode off: each open and close moves the foreground between the drawer and the owner's
# window, and when that window is a full-screen app the strip would start its sampler and ETW
# session every cycle (seen while building: Chrome full screen behind the drawer). Their memory
# is not the drawer's; game mode has its own gates (game.ps1).
$json = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off", ' +
    '"web": { "sites": [ { "name": "Gate", "url": "https://gate.example/" }, { "name": "Docs", "url": "https://docs.example/" } ] }, ' +
    '"creator": { "chat_url": "https://www.twitch.tv/popout/pilox/chat" } }'
$restore = Use-DefaultSettings $json
$p = $null
$kids = @()
try {
    $p = Start-Pilox ($offsetArgs + @('--demo', '113', '--scenario', 'web', '--web-local'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 10.5
    $base = Get-PiloxSample $p
    $mods = Get-WebModules $p
    Write-Host ("idle @10.5s: working_set={0} MB private={1} MB handles={2} threads={3}; WebView2 modules: {4}" -f $base.WorkingSetMB, $base.PrivateMB, $base.Handles, $base.Threads, ($(if ($mods.Count) { $mods -join ', ' } else { 'none' })))
    if ($mods -contains 'WebView2Loader.dll') { Fail 'G2 WebView2Loader.dll is loaded before the first open' }
    if (@(Get-WebViewChildren $p.Id).Count -gt 0) { Fail 'WebView2 child processes before the first open' }
    $handles = @()
    $types = @{}
    $maxWs = 0.0
    for ($k = 0; $k -lt 10; $k++) {
        $open = 12 + 9 * $k
        & $at ($open + 3)
        $s = Get-PiloxSample $p
        $kids = @(Get-WebViewChildren $p.Id)
        $c = Get-ChildSum $kids
        $mods = Get-WebModules $p
        if ($s.WorkingSetMB -gt $maxWs) { $maxWs = $s.WorkingSetMB }
        Write-Host ("cycle {0} open +3s: pilox working_set={1} MB private={2} MB handles={3} | children={4} working_set={5} MB private={6} MB cpu={7} ms | modules: {8}" -f ($k + 1), $s.WorkingSetMB, $s.PrivateMB, $s.Handles, $c.Count, $c.WorkingSetMB, $c.PrivateMB, $c.CpuMs, ($mods -join ', '))
        if ($s.WorkingSetMB -gt 65) { Fail "G3 cycle $($k + 1): pilox working set $($s.WorkingSetMB) MB > 65 MB" }
        if ($c.Count -eq 0) { Fail "cycle $($k + 1): no WebView2 child process while the drawer is open" }
        if ($Shots -and ($k -eq 0 -or $k -eq 4)) {
            # Only Pilox's own windows are captured: the island strip above the drawer, the
            # drawer, and (cycle 5) the chat drawer.
            [PiloxNative]::PerMonitorAware()
            $targets = @(, @('Pilox drawer', 'web_drawer'))
            if ($k -eq 4) { $targets += , @('Pilox chat', 'web_chat') }
            foreach ($t in $targets) {
                $h = (Find-PiloxWindow 'PiloxDrawer' $t[0])
                $r = New-Object PiloxNative+RECT
                if ($h -eq [IntPtr]::Zero -or -not [PiloxNative]::GetWindowRect($h, [ref]$r)) { Write-Host "no window '$($t[0])' to capture"; continue }
                $top = if ($t[1] -eq 'web_drawer') { 0 } else { $r.Top }
                $bmp = [PiloxScreen]::Capture($r.Left, $top, $r.Right - $r.Left, $r.Bottom - $top)
                Save-Png $bmp (Join-Path $script:Root "target\shots\$($t[1]).png"); $bmp.Dispose()
                Write-Host "saved target\shots\$($t[1]).png"
            }
        }
        # 4.5 s after the close (the gate allows 5 s); the next open follows at 5 s.
        & $at ($open + 4 + 4.5)
        $kids = @(Get-WebViewChildren $p.Id)
        $z = Get-PiloxSample $p
        $handles += $z.Handles
        if ($k -eq 0 -or $k -eq 1 -or $k -eq 9) { $types[$k] = Get-HandleTypes $p.Id }
        Write-Host ("cycle {0} closed +4.5s: WebView2 children={1} handles={2} threads={3} private={4} MB" -f ($k + 1), $kids.Count, $z.Handles, $z.Threads, $z.PrivateMB)
        if ($kids.Count -gt 0) { Fail "G4 cycle $($k + 1): $($kids.Count) WebView2 child processes 4.5 s after the close" }
    }
    # The last close is at 97 s; the island is back in compact and trimmed 5 s later.
    & $at 106
    $end = Get-PiloxSample $p
    $mods = Get-WebModules $p
    $dw = [math]::Round($end.WorkingSetMB - $base.WorkingSetMB, 2)
    $dp = [math]::Round($end.PrivateMB - $base.PrivateMB, 2)
    $h1 = ($handles[0..2] | Measure-Object -Minimum).Minimum
    $h2 = ($handles[7..9] | Measure-Object -Minimum).Minimum
    Write-Host ("after the last close @106s: working_set={0} MB ({1}) private={2} MB ({3}) handles={4} threads={5}; WebView2 modules: {6}" -f $end.WorkingSetMB, $dw, $end.PrivateMB, $dp, $end.Handles, $end.Threads, ($(if ($mods.Count) { $mods -join ', ' } else { 'none' })))
    Write-Host ("G4 handles 4.5 s after each close: {0}; lowest of cycles 1-3 {1}, of cycles 8-10 {2} ({3})" -f ($handles -join ' '), $h1, $h2, ($h2 - $h1))
    foreach ($pair in @(@(0, 1), @(1, 9))) {
        $a = $types[$pair[0]]; $b = $types[$pair[1]]
        if (-not $a -or -not $b) { continue }
        $keys = @($a.Keys) + @($b.Keys) | Sort-Object -Unique
        $d = @(foreach ($key in $keys) { $x = [int]$a[$key]; $y = [int]$b[$key]; if ($x -ne $y) { "$key $x->$y" } })
        Write-Host ("  handle types, cycle {0} -> {1} (4.5 s after the close): {2}" -f ($pair[0] + 1), ($pair[1] + 1), ($(if ($d.Count) { $d -join ', ' } else { 'no change' })))
    }
    Write-Host "G3 highest pilox working set with the drawer open: $maxWs MB (limit 65)"
    if ($mods -contains 'WebView2Loader.dll') { Fail 'G2/G4 WebView2Loader.dll is still loaded after the last close' }
    if ($dw -gt 2) { Fail "G4 working set $dw MB above idle after the last close (> 2 MB)" }
    if ($dp -gt 2) { Fail "G4 private bytes $dp MB above idle after the last close (> 2 MB)" }
    if (($h2 - $h1) -gt 10) { Fail "G4 handles grew by $($h2 - $h1) (> 10) over the cycles" }
    if (-not $p.WaitForExit(20000)) { Fail 'the demo did not exit' }
    $log = Get-PiloxLog $p
    $counts = [ordered]@{
        'web: loader loaded' = 10; 'web: environment ready' = 10; 'web: Drawer ready' = 10; 'web: Drawer shown' = 10;
        'web: Chat shown' = 1; 'web: Drawer closed' = 10; 'web: Chat closed' = 1; 'web: environment released' = 10;
        'web: loader freed mapped=false' = 10
    }
    foreach ($k in $counts.Keys) {
        $n = @($log | Where-Object { $_ -like "*$k*" }).Count
        Write-Host "log: '$k' x$n"
        if ($n -lt $counts[$k]) { Fail "log has '$k' $n times (want $($counts[$k]))" }
    }
    # The add field (typed through its editor, Enter) and the right-click removal after 106 s.
    foreach ($k in 'web: sites=3', 'web: sites=2') {
        $hit = @($log | Where-Object { $_ -like "*$k*" })
        if ($hit.Count -eq 0) { Fail "log has no '$k'" } else { Write-Host "log: $($hit[0])" }
    }
    if (@($log | Where-Object { $_ -match 'gate3\.example|gate\.example|docs\.example|twitch' }).Count -gt 0) { Fail 'a URL is in the log' }
    $exits = @($log | Where-Object { $_ -match 'web: browser process exited' }).Count
    $reaps = @($log | Where-Object { $_ -match 'web: reaped (\d+)' } | ForEach-Object { [int]([regex]::Match($_, 'reaped (\d+)').Groups[1].Value) })
    Write-Host ("log: browser process exited x{0}; reaps x{1}, processes terminated by the reap: {2}" -f $exits, $reaps.Count, (($reaps | Measure-Object -Sum).Sum))
    $log | Where-Object { $_ -match 'slow frame' } | ForEach-Object { Write-Host "log: $_" }
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
    if (@($log | Where-Object { $_ -match 'input: ' }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
}
finally {
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'web: FAIL'; exit 1 }
Write-Host 'web: PASS'
exit 0

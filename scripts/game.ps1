# Phase 6 game strip gates (no input is injected; --demo fires the intents a game would).
#   (default)  --demo 30 --scenario game: a borderless fullscreen game at 8 s, the cursor hidden
#              at 12 s, Ctrl+Alt+N at 18 s, the cursor back at 20 s, the game gone at 24 s.
#              G2: no sampler before the game (log). G3: CPU over 13-23 s < 0.5 % of one core,
#              memory at 23 s <= 40 MB, the strip's telemetry line in the log. The window starts
#              5 s after the sampler child: its start-up (process, PDH and NVAPI set-up, about
#              0.2 s of CPU spread over its first 3 s, more with many GPU-using processes) is
#              reported, not gated; G3 is the cost while the strip shows. G4: at 15 s
#              (cursor hidden) WindowFromPoint at the strip finds no Pilox window; at 19 s
#              (after Ctrl+Alt+N) it does again. G6: `logman query "Pilox FPS" -ets` finds no
#              session after the exit, and none after a crash (forced kill) and a restart.
#   -Foreground  a borderless window covering the primary screen is shown and activated for
#              about 4 s (under the 10 s limit): when it gets the foreground, the log must show
#              "game: foreground Borderless" (real detection, no demo intent).
# settings.json is backed up and restored. Exit 1 on a failed gate, 2 on user input.
param([switch]$Foreground)

. (Join-Path $PSScriptRoot 'native.ps1')
[PiloxNative]::PerMonitorAware()

$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}
function Test-Pilox([int]$x, [int]$y, $proc) {
    $pt = New-Object PiloxNative+POINT
    $pt.X = $x; $pt.Y = $y
    $w = [PiloxNative]::WindowFromPoint($pt)
    $owner = 0
    [void][PiloxNative]::GetWindowThreadProcessId($w, [ref]$owner)
    return ($owner -eq $proc.Id)
}
function Get-SessionQuery {
    $out = & logman query 'Pilox FPS.test' -ets 2>&1 | Out-String
    return @{ Found = ($LASTEXITCODE -eq 0); Text = $out.Trim() }
}

$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings
$invalid = $false
try {
    if ($Foreground) {
        Add-Type -AssemblyName System.Windows.Forms
        $p = Start-Pilox $offsetArgs
        Start-Sleep -Seconds 7
        $screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $f = New-Object System.Windows.Forms.Form
        $f.FormBorderStyle = 'None'
        $f.StartPosition = 'Manual'
        $f.Bounds = $screen
        $f.BackColor = [System.Drawing.Color]::FromArgb(20, 22, 26)
        $f.TopMost = $false
        $f.Show()
        $f.Activate()
        $deadline = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $deadline) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 50 }
        Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class PiloxFg { [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow(); }' -ErrorAction SilentlyContinue
        $got = ([PiloxFg]::GetForegroundWindow() -eq $f.Handle)
        $f.Close(); $f.Dispose()
        Start-Sleep -Milliseconds 800
        $log = Get-PiloxLog $p
        $hit = @($log | Where-Object { $_ -match 'game: foreground Borderless' })
        Write-Host "test window had the foreground: $got; log lines: $($hit.Count)"
        $log | Where-Object { $_ -match 'game: ' } | ForEach-Object { Write-Host "log: $_" }
        if ($got -and $hit.Count -eq 0) { Fail 'the fullscreen window was in front but was not classified Borderless' }
        if (-not $got) { Write-Host 'NOT EXERCISED: Windows did not give the test window the foreground (focus-stealing rules); the demo intents cover this path' }
        Stop-Pilox
    }
    else {
        $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'game'))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 7
        $idleLog = Get-PiloxLog $p
        if (@($idleLog | Where-Object { $_ -match 'telemetry: sampler started' }).Count -gt 0) { Fail 'G2 the sampler runs before any game' }
        else { Write-Host 'G2 no sampler thread before the game (log)' }
        $h = (Find-PiloxWindow 'PiloxProxy')
        $rc = New-Object PiloxNative+RECT
        [void][PiloxNative]::GetWindowRect($h, [ref]$rc)
        $s = [PiloxNative]::GetDpiForWindow($h) / 96.0
        $cx = [int](($rc.Left + $rc.Right) / 2); $cy = $rc.Top + [int](14 * $s)
        & $at 13
        $a = Get-PiloxSample $p
        # The sampler's counters run in a child pilox.exe. Its CPU time and private bytes count
        # toward G3: moving the work out of Pilox does not make it free (architect, Phase 6
        # verification). Its working set is not added: most of it is image pages shared with Pilox.
        $kidIds = @(Get-CimInstance Win32_Process -Filter "Name='pilox.exe' AND ParentProcessId=$($p.Id)" -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.ProcessId })
        $kids = @($kidIds | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
        $kidA = ($kids | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
        Write-Host ("sampler child start-up (reported): cpu {0} ms from its start at 8 s to 13 s" -f [math]::Round([double]$kidA, 1))
        & $at 15
        $hidden = Test-Pilox $cx $cy $p
        Write-Host "G4 strip with the cursor hidden: Pilox window at ($cx,$cy) = $hidden (want False)"
        if ($hidden) { Fail 'G4 a Pilox window takes the pointer while the game hides the cursor' }
        & $at 19
        $back = Test-Pilox $cx $cy $p
        Write-Host "after Ctrl+Alt+N: Pilox window at ($cx,$cy) = $back (want True)"
        if (-not $back) { Fail 'the strip does not take the pointer again after Ctrl+Alt+N' }
        & $at 23
        $b = Get-PiloxSample $p
        $kids | ForEach-Object { $_.Refresh() }
        $kidB = ($kids | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
        $kidMs = if ($kids.Count -gt 0) { [math]::Round($kidB - $kidA, 1) } else { 0 }
        $kidWs = if ($kids.Count -gt 0) { [math]::Round(($kids | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB, 2) } else { 0 }
        $kidPriv = if ($kids.Count -gt 0) { [math]::Round(($kids | Measure-Object -Property PrivateMemorySize64 -Sum).Sum / 1MB, 2) } else { 0 }
        Write-Host ("sampler child: {0} process(es), cpu {1} ms over 13-23 s, working set {2} MB, private {3} MB" -f $kids.Count, $kidMs, $kidWs, $kidPriv)
        $cpu = [math]::Round($b.CpuMs - $a.CpuMs + $kidMs, 1)
        $pct = [math]::Round($cpu / 10000 * 100, 2)
        $mem = [math]::Round($b.WorkingSetMB + $kidPriv, 2)
        Write-Host ("G3 strip 13-23 s, Pilox plus the sampler child: cpu {0} ms = {1} % of one core (limit 0.5), Pilox working set {2} MB + child private {3} MB = {4} MB (limit 40)" -f $cpu, $pct, $b.WorkingSetMB, $kidPriv, $mem)
        if ($pct -ge 0.5) { Fail "G3 strip CPU $pct % >= 0.5 %" }
        if ($mem -gt 40) { Fail "G3 strip memory $mem MB > 40 MB" }
        if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        foreach ($want in 'game: view Strip', 'telemetry: sampler started', 'game: proxy hidden', 'game: proxy shown', 'game: view Normal', 'telemetry: sampler joined', 'fps: ') {
            $hit = @($log | Where-Object { $_ -match [regex]::Escape($want) })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) {
            $log | Where-Object { $_ -match 'failed|panic' } | ForEach-Object { Write-Host "log: $_" }
            Fail 'error lines in the log'
        }
        if (@($log | Where-Object { $_ -match 'input: ' }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
        $q = Get-SessionQuery
        Write-Host "G6 after exit: session found=$($q.Found)"
        if ($q.Found) { Fail "G6 an ETW session 'Pilox FPS.test' is left after the exit" }
        # Crash: kill without a graceful exit during the strip, then start again.
        $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'game'))
        Start-Sleep -Seconds 11
        Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        Start-Sleep -Seconds 1
        $q1 = Get-SessionQuery
        $p = Start-Pilox $offsetArgs
        Start-Sleep -Seconds 9
        $q2 = Get-SessionQuery
        Write-Host "G6 after a forced kill in the strip: found=$($q1.Found); after the restart: found=$($q2.Found)"
        if ($q2.Found) { Fail "G6 an ETW session 'Pilox FPS.test' is left after a crash and a restart" }
        $log = Get-PiloxLog $p
        @($log | Where-Object { $_ -match 'fps: ' }) | ForEach-Object { Write-Host "log: $_" }
        Stop-Pilox
    }
}
finally {
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'game: FAIL'; exit 1 }
Write-Host 'game: PASS'
exit 0

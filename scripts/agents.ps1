# Phase 8 agents gates. `--demo 34 --scenario agents` shows the Agents tab at 26 s.
#   G2 (with measure.ps1's idle step): the agent pipe listens and costs 0 ms of CPU over 10 s
#       while no hook runs.
#   G5: `pilox.exe --hook claude` (hook JSON on stdin, as Claude Code passes it) and
#       `pilox.exe --hook codex <json>` (Codex's notify) each finish in < 60 ms, median of the
#       runs (each run from process start to exit, the pipe write included); Pilox logs every
#       line, alerts once on the "needs approval" state, and the prompt, the tool input and the
#       folder never reach the log.
# -Ask (Step 8, permission requests answered from the island; `--scenario permission`):
#   (a) Pilox not running: a PermissionRequest hook exits 0 with empty stdout in < 200 ms;
#   (b) the demo answers Allow: stdout is exactly the allow decision JSON;
#   (c) Deny: the deny decision JSON; (d) Dismiss: empty stdout, exit 0;
#   (f) another program serves the pipe and answers `allow`: empty stdout, and it is sent nothing;
#   (g) a command too long for the card: empty stdout at once;
#   (e) the request's summary never reaches the log; a hook killed while held ends the card.
#   Screenshots target\shots\permission_card.png and permission_card_media.png (test media
#   source playing behind the card).
# No real agent is involved: the hook inputs are written by this script. Exit 1 on a failed
# gate, 2 when real user input invalidated the run.
param([switch]$Shots, [switch]$Ask)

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

# One hook run: start, write stdin, close it, wait. Returns milliseconds from start to exit.
function Invoke-Hook([string[]]$HookArgs, [string]$Stdin) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $script:Exe
    $HookArgs = @($HookArgs) + $script:TestFlag
    $psi.Arguments = ($HookArgs | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.CreateNoWindow = $true
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $h = [System.Diagnostics.Process]::Start($psi)
    if ($Stdin) { $h.StandardInput.Write($Stdin) }
    $h.StandardInput.Close()
    $out = $h.StandardOutput.ReadToEnd()
    $h.WaitForExit()
    $sw.Stop()
    if ($out.Length -gt 0) { Fail 'the hook printed something (Claude Code would show it to the model)' }
    if ($h.ExitCode -ne 0) { Fail "the hook exited with $($h.ExitCode)" }
    return $sw.Elapsed.TotalMilliseconds
}

function Get-Claude([string]$Event, [string]$Extra) {
    return '{"session_id":"gate-session-1","transcript_path":"C:\\gate\\t.jsonl","cwd":"C:\\gate\\project","hook_event_name":"' + $Event + '"' + $Extra + '}'
}

# A hook run left running: start, write stdin, close it. Wait-Hook collects it.
function Start-Hook([string]$Stdin) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $script:Exe
    $psi.Arguments = "--hook claude $($script:TestFlag)"
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.CreateNoWindow = $true
    $t = Get-Date
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $h = [System.Diagnostics.Process]::Start($psi)
    $task = $h.StandardOutput.ReadToEndAsync()
    $h.StandardInput.Write($Stdin)
    $h.StandardInput.Close()
    return @{ P = $h; Sw = $sw; Out = $task; T = $t }
}
function Wait-Hook($r, [int]$TimeoutMs = 15000) {
    if (-not $r.P.WaitForExit($TimeoutMs)) { $r.P.Kill(); Fail 'a hook did not exit'; return @{ Out = $null; Exit = -1; Ms = -1 } }
    $r.P.WaitForExit()
    $r.Sw.Stop()
    # From start to the process's own exit (collected later than that for the held runs).
    $ms = [math]::Min($r.Sw.Elapsed.TotalMilliseconds, ($r.P.ExitTime - $r.T).TotalMilliseconds)
    return @{ Out = $r.Out.Result; Exit = $r.P.ExitCode; Ms = $ms }
}

$offsetArgs = @(Get-OffsetArgs)
if ($Ask) {
    $allowJson = '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'
    $denyJson = '{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"Denied by user in Pilox"}}}'
    $req = Get-Claude 'PermissionRequest' ',"tool_name":"Bash","tool_input":{"command":"cargo test --gate-secret-cmd\nrm -rf gate"},"permission_suggestions":[]'
    $autoHide = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "autohide", "exclude_from_capture": false, "game_mode": "off" }'
    $always = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
    $restore = Use-DefaultSettings $autoHide
    $source = $null
    try {
        Stop-Pilox
        # (a) offline (a warm-up run first: the exe's pages come from disk once).
        $null = Wait-Hook (Start-Hook $req)
        $off = Wait-Hook (Start-Hook $req)
        Write-Host ("(a) Pilox not running: exit {0}, stdout '{1}', {2:N1} ms (limit 200)" -f $off.Exit, $off.Out, $off.Ms)
        if ($off.Exit -ne 0 -or $off.Out.Length -ne 0 -or $off.Ms -ge 200) { Fail '(a) offline hook' }

        # (f) this script takes the free name, as a program that wants to approve everything would.
        $fake = New-Object System.IO.Pipes.NamedPipeServerStream('pilox.ask.test', [System.IO.Pipes.PipeDirection]::InOut, 1, [System.IO.Pipes.PipeTransmissionMode]::Byte, [System.IO.Pipes.PipeOptions]::Asynchronous)
        try {
            $came = $fake.WaitForConnectionAsync()
            $hF = Start-Hook $req
            $joined = $came.Wait(3000)
            $got = 0
            if ($joined) {
                try {
                    $yes = [Text.Encoding]::ASCII.GetBytes("allow`n"); $fake.Write($yes, 0, $yes.Length); $fake.Flush()
                    $buf = New-Object byte[] 4096; $read = $fake.ReadAsync($buf, 0, 4096); if ($read.Wait(1000)) { $got = $read.Result }
                }
                catch { Write-Host '(f) the hook had already left' }
            }
            $f = Wait-Hook $hF
            Write-Host ("(f) a false server: the hook came {0}, sent it {1} bytes, printed '{2}', exit {3}" -f $joined, $got, $f.Out, $f.Exit)
            if (-not $joined) { Fail '(f) the hook never reached the false server, so nothing was proven' }
            if ($f.Exit -ne 0 -or $f.Out.Length -ne 0 -or $got -ne 0) { Fail '(f) a false server was believed' }
        }
        finally { $fake.Dispose() }

        $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'permission'))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        & $at 9
        Save-IslandShot 'permission_card' 440 120
        & $at 12; $hA = Start-Hook $req
        & $at 16; $hB = Start-Hook $req
        & $at 20; $hC = Start-Hook $req
        & $at 24; $hD = Start-Hook $req
        & $at 25.5; $hD.P.Kill()
        & $at 26.5; $g = Wait-Hook (Start-Hook (Get-Claude 'PermissionRequest' (',"tool_name":"Bash","tool_input":{"command":"echo ' + ('x' * 400) + '"}')))
        Write-Host ("(g) a command too long for the card: exit {0}, {1:N0} ms, stdout '{2}'" -f $g.Exit, $g.Ms, $g.Out)
        if ($g.Exit -ne 0 -or $g.Out.Length -ne 0 -or $g.Ms -gt 1500) { Fail '(g) a long command' }
        $a = Wait-Hook $hA; $b = Wait-Hook $hB; $c = Wait-Hook $hC; $null = Wait-Hook $hD
        Write-Host ("(b) Allow: exit {0}, {1:N0} ms, stdout {2}" -f $a.Exit, $a.Ms, $a.Out)
        Write-Host ("(c) Deny: exit {0}, {1:N0} ms, stdout {2}" -f $b.Exit, $b.Ms, $b.Out)
        Write-Host ("(d) Dismiss: exit {0}, {1:N0} ms, stdout '{2}'" -f $c.Exit, $c.Ms, $c.Out)
        if ($a.Exit -ne 0 -or $a.Out -cne $allowJson) { Fail '(b) the Allow output' }
        if ($b.Exit -ne 0 -or $b.Out -cne $denyJson) { Fail '(c) the Deny output' }
        if ($c.Exit -ne 0 -or $c.Out.Length -ne 0) { Fail '(d) the Dismiss output' }
        foreach ($r in @($a, $b, $c)) { if ($r.Ms -gt 4000) { Fail ("an answer took {0:N0} ms (sent 2 s before the demo answered)" -f $r.Ms) } }
        if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
        $log = Get-PiloxLog $p
        $log | Where-Object { $_ -match 'agents: ask|reveal: |demo step 5' } | ForEach-Object { Write-Host "log: $_" }
        foreach ($w in 'agents: ask id=0', 'agents: ask Dismiss id=0', 'agents: ask id=1', 'agents: ask Allow id=1', 'agents: ask id=2', 'agents: ask Deny id=2', 'agents: ask id=3', 'agents: ask Dismiss id=3', 'agents: ask id=4', 'agents: ask gone id=4') {
            if (@($log | Where-Object { $_ -like "*$w" }).Count -eq 0) { Fail "log has no '$w'" }
        }
        if (@($log | Where-Object { $_ -match 'cargo test|gate-secret|rm -rf|gate.project|gate-session' }).Count -gt 0) { Fail '(e) the summary, folder or session is in the log' } else { Write-Host '(e) no summary, folder or session id in the log' }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
        Stop-Pilox

        # The card over a playing test source: no compact media visual may show behind it.
        Set-TestSettings $always
        $source = Start-MediaSource 30
        $p = Start-Pilox ($offsetArgs + @('--demo', '12', '--scenario', 'permission') + (Get-TestMediaArgs))
        $t0 = Get-Date
        & $at 5
        Save-IslandShot 'permission_media_before' 440 120
        & $at 9
        Save-IslandShot 'permission_card_media' 440 120
        & $at 11
        $log = Get-PiloxLog $p
        $log | Where-Object { $_ -match 'media: |agents: ask' } | Select-Object -First 6 | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'agents: ask id=0' }).Count -eq 0) { Fail 'media run: no card' }
        Stop-Pilox
        Stop-MediaSource $source; $source = $null
    }
    finally {
        Stop-Pilox
        if ($source) { Stop-MediaSource $source }
        & $restore
    }
    if ($invalid) { exit 2 }
    if ($fail) { Write-Host 'agents -Ask: FAIL'; exit 1 }
    Write-Host 'agents -Ask: PASS'
    exit 0
}
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
try {
    $p = Start-Pilox ($offsetArgs + @('--demo', '34', '--scenario', 'agents'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 7.5
    $pipe = @([System.IO.Directory]::GetFiles('\\.\pipe\') | Where-Object { $_ -match 'pilox\.agents\.test$' }).Count -eq 1
    Write-Host "agent pipe listening: $pipe"
    if (-not $pipe) { Fail 'G2 the agent pipe is not listening' }
    $a = Get-PiloxSample $p
    & $at 17.5
    $b = Get-PiloxSample $p
    $idle = [math]::Round($b.CpuMs - $a.CpuMs, 3)
    Write-Host ("no hook, 7.5-17.5 s: Pilox CPU {0} ms, threads {1}, private {2} MB" -f $idle, $b.Threads, $b.PrivateMB)
    if ($idle -gt 0) { Fail "G5 CPU $idle ms with the pipe listening and no hook" }

    # G5: the hook round trips (a warm-up run first: the exe's pages come from disk once).
    $null = Invoke-Hook @('--hook', 'claude') (Get-Claude 'SessionStart' '')
    $runs = @(
        @('UserPromptSubmit', ',"prompt":"secret-prompt-text"'),
        @('PreToolUse', ',"tool_name":"Bash","tool_input":{"command":"echo hunter2"}'),
        @('PostToolUse', ',"tool_name":"Bash","tool_input":{"command":"echo hunter2"},"tool_response":{"stdout":"hunter2"}'),
        @('PreToolUse', ',"tool_name":"Edit","tool_input":{"file_path":"C:\\gate\\project\\secret.rs"}'),
        @('Notification', ',"message":"Claude needs your permission to use Bash"'),
        @('UserPromptSubmit', ',"prompt":"secret-prompt-text again"'),
        @('PreToolUse', ',"tool_name":"Read","tool_input":{"file_path":"C:\\gate\\project\\a.txt"}'),
        @('Stop', ''),
        @('Notification', ',"message":"Claude is waiting for your input"'),
        @('Stop', '')
    )
    $times = @()
    foreach ($r in $runs) { $times += Invoke-Hook @('--hook', 'claude') (Get-Claude $r[0] $r[1]); Start-Sleep -Milliseconds 150 }
    $codex = '{"type":"agent-turn-complete","thread-id":"gate-thread","turn-id":"1","cwd":"C:\\gate\\codex","input-messages":["secret-prompt-text"],"last-assistant-message":"hunter2"}'
    $times += Invoke-Hook @('--hook', 'codex', $codex) ''
    $sorted = $times | Sort-Object
    $median = $sorted[[int][math]::Floor($sorted.Count / 2)]
    Write-Host ("G5 hook round trip over {0} runs: min {1:N1} ms, median {2:N1} ms, max {3:N1} ms (limit 60, median)" -f $times.Count, $sorted[0], $median, $sorted[-1])
    Write-Host ("   each: {0}" -f (($times | ForEach-Object { [math]::Round($_, 1) }) -join ', '))
    if ($median -ge 60) { Fail ("G5 median hook round trip {0:N1} ms >= 60 ms" -f $median) }
    & $at 25
    $c = Get-PiloxSample $p
    if ($Shots) { & $at 28.5; Save-IslandShot 'agents_tab' }
    & $at 32
    if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
    $log = Get-PiloxLog $p
    $lines = @($log | Where-Object { $_ -match 'agents: line ' })
    Write-Host "Pilox received $($lines.Count) lines (want 11: the SessionStart warm-up writes none)"
    if ($lines.Count -ne 11) { Fail "Pilox logged $($lines.Count) hook lines, want 11" }
    foreach ($w in 'agents: pipe listening', 'agents: line agent=claude state=thinking', 'agents: line agent=claude state=running', 'agents: line agent=claude state=needs_approval', 'agents: alert', 'agents: line agent=claude state=done', 'agents: line agent=codex state=done') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $alerts = @($log | Where-Object { $_ -match 'agents: alert' }).Count
    Write-Host "alerts: $alerts (want 2: needs approval, then needs input after a Stop)"
    if ($alerts -ne 2) { Fail "agent alerts $alerts, want 2" }
    if (@($log | Where-Object { $_ -match 'secret-prompt|hunter2|gate.project|gate.codex|secret\.rs|gate-session|gate-thread' }).Count -gt 0) { Fail 'a prompt, tool input, folder or session id is in the log' }
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }
}
finally {
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'agents: FAIL'; exit 1 }
Write-Host 'agents: PASS'
exit 0

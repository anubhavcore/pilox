# A quick look at the island (or the Settings window) without a full gate: one Pilox run, one PNG
# per time in -At, saved as target\shots\<Name>[_2, _3].png. The island is the only thing kept.
#   scripts\look.ps1 -Name card -PArgs '--lens-still --view controls' -At 6.6 -H 320 `
#       -Bg 'C:\Windows\Web\Wallpaper\Spotlight\img14.jpg' -Shift 250 -Extra '"real_glass": true,'
# -PArgs   Pilox arguments (--lens-still lets captures see the real glass)
# -Extra   settings.json members to add, each with its comma ("mochi" and "real_glass" are off
#          unless named here, native.ps1)
# -Bg      a picture, or a New-PatternWindow style (white, stripes), behind the island
# -Ask     a permission request 6.2 s in (its card stays until the end) to run -Command
# -Hooks   fake agent events 6.2 s in; -Media plays the test source; -SettingsWin shoots the
#          Settings window instead
param([string]$PArgs = '', [string]$Name = 'look', [string]$At = '4', [string]$Theme = 'liquid-glass', [string]$Mode = 'notch', [string]$Extra = '', [int]$W = 460, [int]$H = 320, [switch]$Hooks, [switch]$Ask, [string]$Command = 'cargo test', [string]$Bg = '', [switch]$Media, [int]$Shift = 0, [switch]$SettingsWin)
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$shots = Join-Path $script:Root 'target\shots'
$off = @("--offset-x","320")
$restore = Use-DefaultSettings ('{ ' + $Extra + ' "theme": "' + $Theme + '", "mode": "' + $Mode + '", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }')
function Hook([string]$agent, [string]$sess, [string]$dir, [string]$ev, [string]$x = '') {
    $j = '{"session_id":"' + $sess + '","cwd":"C:\\code\\' + $dir + '","hook_event_name":"' + $ev + '"' + $x + '}'
    $j | & $script:Exe --hook $agent $script:TestFlag
}
$form = $null; $src = $null
try {
    if ($Bg) { $form = New-PatternWindow 0 0 1920 $(if ($SettingsWin) { 1200 } else { 700 }) $(if (Test-Path $Bg) { 'white' } else { $Bg })
        if (Test-Path $Bg) { $img = [System.Drawing.Image]::FromFile($Bg); $b2 = New-Object System.Drawing.Bitmap 1920, $form.Height; $g2 = [System.Drawing.Graphics]::FromImage($b2); $g2.InterpolationMode = 'HighQualityBicubic'; $g2.DrawImage($img, 0, -$Shift, 1920, 1200); $g2.Dispose(); $form.BackgroundImage = $b2; $form.Refresh() }
        # The Settings window is not topmost: neither may its backdrop be.
        if ($SettingsWin) { [PiloxScreen]::DropTopmost($form.Handle) }
        Wait-Pumping 400 }
    if ($Media) { $src = Start-MediaSource 40; $off += (Get-TestMediaArgs) }
    $p = Start-Pilox ($off + @($PArgs -split ' ' | Where-Object { $_ }))
    $t0 = Get-Date
    if ($Ask) {
        Start-Sleep -Milliseconds 6200
        $j = Join-Path $env:TEMP 'pilox-look-ask.json'
        [IO.File]::WriteAllText($j, '{"session_id":"s1","cwd":"C:\\code\\pilox","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":' + (ConvertTo-Json $Command) + '}}')
        $askp = Start-Process $script:Exe -ArgumentList '--hook', 'claude', $script:TestFlag -RedirectStandardInput $j -WindowStyle Hidden -PassThru
    }
    if ($Hooks) {
        Start-Sleep -Milliseconds 6200
        Hook claude s1 pilox UserPromptSubmit
        Hook claude s1 pilox PostToolUse ',"tool_name":"TodoWrite","tool_input":{"todos":[{"status":"completed"},{"status":"completed"},{"status":"completed"},{"status":"in_progress"},{"status":"pending"},{"status":"pending"},{"status":"pending"}]}'
        Hook codex c1 website UserPromptSubmit
        Hook codex c1 website PreToolUse ',"tool_name":"Bash","tool_input":{"command":"x"}'
        Hook claude s2 notes UserPromptSubmit
        Hook claude s2 notes Notification ',"message":"Claude is waiting for your input"'
        Hook claude s1 pilox PreToolUse ',"tool_name":"Edit"'
    }
    $i = 0
    foreach ($a in ($At -split ',')) {
        $ms = ($t0.AddSeconds([double]$a) - (Get-Date)).TotalMilliseconds; if ($ms -gt 0) { Wait-Pumping ([int]$ms) }
        $i++; $n = "$Name$(if ($i -gt 1) { "_$i" })"
        if ($SettingsWin) {
            $h = Find-PiloxWindow 'PiloxSettings'; $r = New-Object PiloxNative+RECT; [void][PiloxNative]::GetWindowRect($h, [ref]$r)
            $b = [PiloxScreen]::Capture($r.Left, $r.Top, $r.Right - $r.Left, $r.Bottom - $r.Top)
            Save-Png $b (Join-Path $shots "$n.png"); $b.Dispose(); Write-Host "saved target\shots\$n.png"
        } else { Save-IslandShot $n $W $H }
    }
    $s = Get-PiloxSample $p
    Write-Host ("cpu {0} ms, ws {1} MB, private {2} MB, threads {3}" -f $s.CpuMs, $s.WorkingSetMB, $s.PrivateMB, $s.Threads)
} finally {
    Stop-Pilox; if ($askp -and -not $askp.HasExited) { [void]$askp.WaitForExit(2000) }; if ($src) { Stop-MediaSource $src }; if ($form) { $form.Close() }; & $restore
    Read-PiloxLogLines | Select-Object -Last 60 | Where-Object { $_ -match 'fail|panic|error|lens|mirror|capture' }
}

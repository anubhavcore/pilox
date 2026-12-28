# The README's pictures of the AI agents' part, about 75 s: somebody writes in another app while an agent works.
#   target\readme\story\*.png with times.txt: the island while an agent works, asks, is allowed and finishes
#   target\readme\tab.png: the Agents tab with three sessions
# scripts\readme_pictures.py makes docs\images\agent.gif and agents.jpg of them. Everything the island shows comes from real hook runs
# (pilox.exe --hook, as Claude Code and Codex start it) with made-up projects; the Allow is the permission demo's.
# The scene is docs\images\source\scene.html, drawn by Chrome or Edge without a window. $env:PILOX_EXE: another exe.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$out = Join-Path $script:Root 'target\readme'; $story = Join-Path $out 'story'
New-Item -ItemType Directory -Force $story | Out-Null
Get-ChildItem $story -File | Remove-Item
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$scene = Join-Path $out 'scene.png'
$browser = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe", "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
$page = ([Uri](Join-Path $script:Root 'docs\images\source\scene.html')).AbsoluteUri
if (Test-Path $scene) { Remove-Item $scene }
Start-Process $browser -Wait -ArgumentList '--headless=new', "--user-data-dir=`"$out\browser`"", '--no-first-run', '--allow-file-access-from-files', '--hide-scrollbars', '--window-size=1920,1080', "--screenshot=`"$scene`"", $page
if (-not (Test-Path $scene)) { throw 'the scene was not drawn' }

# One hook run as the agent starts it: its JSON on stdin. Not waited for: a permission request stays open.
function Send-Hook([string]$agent, [string]$project, [string]$what, [string]$extra = '') {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $script:Exe; $psi.Arguments = "--hook $agent $($script:TestFlag)"
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true; $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
    $h = [System.Diagnostics.Process]::Start($psi)
    $h.StandardInput.Write('{"session_id":"' + $project + '","cwd":"C:\\code\\' + $project + '","hook_event_name":"' + $what + '"' + $extra + '}'); $h.StandardInput.Close()
}
# A task list of five steps, `n` of them done.
function Get-Steps([int]$n, [int]$all, [string]$key) {
    '"' + $key + '":[' + ((1..$all | ForEach-Object { '{"status":"' + $(if ($_ -le $n) { 'completed' } elseif ($_ -eq $n + 1) { 'in_progress' } else { 'pending' }) + '"}' }) -join ',') + ']'
}
function Get-Todo([int]$n) { ',"tool_name":"TodoWrite","tool_input":{' + (Get-Steps $n 5 'todos') + '}' }

$form = New-Object System.Windows.Forms.Form
$form.FormBorderStyle = 'None'; $form.StartPosition = 'Manual'; $form.ShowInTaskbar = $false; $form.Bounds = $b
$img = [System.Drawing.Image]::FromFile($scene); $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($img, 0, 0, $b.Width, $b.Height); $g.Dispose(); $img.Dispose()
$form.BackgroundImage = $bmp
[PiloxScreen]::ShowTopmostNoActivate($form.Handle, $b.X, $b.Y, $b.Width, $b.Height)
$restore = Use-DefaultSettings '{ "mochi": true, "clocks": [], "real_glass": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
try {
    Wait-Pumping 500
    # The story. The permission demo answers what is pending at 14 s; its own made-up card is gone at 10 s.
    [void](Start-Pilox @('--lens-still', '--demo', '24', '--scenario', 'permission'))
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $plan = @(
        @(8.0, 'UserPromptSubmit', ''), @(8.4, 'PostToolUse', (Get-Todo 2)), @(8.8, 'PreToolUse', ',"tool_name":"Edit","tool_input":{"file_path":"C:\\code\\shop\\cart.ts"}'),
        @(11.7, 'PermissionRequest', ',"tool_name":"Bash","tool_input":{"command":"npm test && npm run deploy"}'),
        @(14.4, 'PostToolUse', (Get-Todo 4)), @(14.7, 'PreToolUse', ',"tool_name":"Bash","tool_input":{"command":"npm run deploy"}'),
        @(16.4, 'PostToolUse', (Get-Todo 5)), @(16.7, 'Stop', '')
    )
    $next = 0; $frames = New-Object System.Collections.ArrayList; $times = New-Object System.Collections.ArrayList
    while ($sw.Elapsed.TotalSeconds -lt 19.6) {
        $t = $sw.Elapsed.TotalSeconds
        if ($next -lt $plan.Count -and $t -ge $plan[$next][0]) { Send-Hook 'claude' 'shop' $plan[$next][1] $plan[$next][2]; $next++ }
        if ($t -ge 10.6) { [void]$times.Add($sw.ElapsedMilliseconds); [void]$frames.Add([PiloxScreen]::Capture($b.X + ($b.Width - 1280) / 2, $b.Y, 1280, 640)) }
        $rest = 66 - ($sw.Elapsed.TotalSeconds - $t) * 1000
        if ($rest -gt 0) { Start-Sleep -Milliseconds ([int]$rest) }
    }
    for ($i = 0; $i -lt $frames.Count; $i++) { $frames[$i].Save((Join-Path $story ('{0:000}.png' -f $i))); $frames[$i].Dispose() }
    $times -join "`n" | Set-Content (Join-Path $story 'times.txt') -Encoding ascii
    Write-Host "story: $($frames.Count) frames"
    Stop-Pilox

    # The tab, which the agents demo opens at 26 s, over the owner's picture out of focus.
    $img = [System.Drawing.Image]::FromFile((Join-Path $script:Root 'packaging\store\backdrop.jpg')); $tiny = New-Object System.Drawing.Bitmap $img, 40, 23; $img.Dispose()
    $small = New-Object System.Drawing.Bitmap 240, 135; $g = [System.Drawing.Graphics]::FromImage($small); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($tiny, -4, -4, 248, 143); $g.Dispose(); $tiny.Dispose()
    $g = [System.Drawing.Graphics]::FromImage($bmp); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($small, 0, 0, $b.Width, $b.Height); $g.Dispose(); $small.Dispose(); $form.Refresh()
    [void](Start-Pilox @('--lens-still', '--demo', '34', '--scenario', 'agents'))
    Wait-Pumping 21000
    foreach ($h in @(
            @('claude', 'blog', 'UserPromptSubmit', ''), @('claude', 'blog', 'PostToolUse', (Get-Todo 5)), @('claude', 'blog', 'Stop', ''),
            @('codex', 'travel-app', 'UserPromptSubmit', ''), @('codex', 'travel-app', 'PostToolUse', (',"tool_name":"update_plan","tool_input":{' + (Get-Steps 1 4 'plan') + '}')),
            @('claude', 'shop', 'UserPromptSubmit', ''), @('claude', 'shop', 'PostToolUse', (Get-Todo 3)), @('claude', 'shop', 'PreToolUse', ',"tool_name":"Edit","tool_input":{"file_path":"C:\\code\\shop\\cart.ts"}'))) {
        Send-Hook $h[0] $h[1] $h[2] $h[3]; Wait-Pumping 200
    }
    Wait-Pumping 5400
    $s = [PiloxScreen]::Capture($b.X + ($b.Width - 1280) / 2, $b.Y, 1280, 640); Save-Png $s (Join-Path $out 'tab.png'); $s.Dispose()
    Write-Host 'saved tab'
}
finally { Stop-Pilox; $form.Close(); & $restore }

# Step 8b live lyric pill shots. `--demo 24 --scenario lyrics` injects a fake playing track
# with artwork and synced lyrics at 2 s (no network; the fetch switch stays off), with
# auto-hide on so the lyric hold has to reveal the island:
#   target\shots\lyrics_intro.png    3.0 s  instrumental intro: the plain pill, no line
#   target\shots\lyrics_sweep.png    5.75 s the first line's karaoke sweep about half way
#   target\shots\lyrics_pill.png     6.5 s  a line like docs\ref\lyrics_pill_target.png
#   target\shots\lyrics_roll.png     8.65 s the roll into the short line, held 130 ms in by
#                                       the demo: old line going up, new one coming in
#   target\shots\lyrics_pill_short.png 10.5 s  a short line (the pill narrows)
#   target\shots\lyrics_pill_long.png  13.5 s  an over-cap line (ellipsis inside the slot)
#   target\shots\lyrics_pill_hud.png   15.2 s  a brightness HUD over it: no lyric visual
#   target\shots\lyrics_pill_back.png  19.5 s  the pill back with the next line
# The log must show the pill engaging and the reveal holding, and never the line text.
# Exit 1 on a failed check.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')

$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }

$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "autohide", "exclude_from_capture": false, "game_mode": "off", "mochi": false }'
try {
    $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '24', '--scenario', 'lyrics'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 3.0; Save-IslandShot 'lyrics_intro' 600 70
    & $at 5.75; Save-IslandShot 'lyrics_sweep' 600 70
    & $at 6.5; Save-IslandShot 'lyrics_pill' 600 70
    & $at 8.65; Save-IslandShot 'lyrics_roll' 600 70
    & $at 10.5; Save-IslandShot 'lyrics_pill_short' 600 70
    & $at 13.5; Save-IslandShot 'lyrics_pill_long' 600 70
    & $at 15.2; Save-IslandShot 'lyrics_pill_hud' 600 70
    & $at 19.5; Save-IslandShot 'lyrics_pill_back' 600 70
    if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($p.Id) ") { $start = $i } }
    $log = if ($start -ge 0) { $lines[$start..($lines.Count - 1)] } else { @() }
    $log | Where-Object { $_ -match 'lyric|reveal: ' } | ForEach-Object { Write-Host "log: $_" }
    if (@($log | Where-Object { $_ -match 'lyric pill: on' }).Count -eq 0) { Fail 'the pill never engaged' }
    if (@($log | Where-Object { $_ -match 'revealed \(Lyrics\(true\)\)' }).Count -eq 0) { Fail 'the lyric hold did not reveal' }
    if (@($log | Where-Object { $_ -match 'Evening Light|evening light|Hold on|letter we forgot' }).Count -gt 0) { Fail 'track or line text in the log' }
    if (@($log | Where-Object { $_ -match 'lyric motion|lyric roll hold' }).Count -gt 0) { Fail 'a lyric animation call failed' }
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
}
finally {
    Stop-Pilox
    & $restore
}
if ($fail) { Write-Host 'lyrics: FAIL'; exit 1 }
Write-Host 'lyrics: PASS'
exit 0

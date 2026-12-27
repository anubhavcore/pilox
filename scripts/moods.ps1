# Every mood of Mochi, two moments each, on one sheet: target\shots\moods.png.
#   scripts\moods.ps1 [-Moods calm,typing] (PILOX_EXE picks the build, native.ps1)
param([string]$Moods = 'calm,vibing,drained,drowsy,asleep,focused,thinking,typing,incall,waiting,excited,plugged,sad,catching')
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$W = 150; $H = 84
$list = $Moods -split ','
$sheet = New-Object System.Drawing.Bitmap (4 * $W * 2), ([int][math]::Ceiling($list.Count / 4) * $H * 2)
$g = [System.Drawing.Graphics]::FromImage($sheet); $g.InterpolationMode = 'HighQualityBicubic'
$restore = Use-DefaultSettings '{ "mochi": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
$form = New-PatternWindow 0 0 1920 300 'grey'
try {
    $i = 0
    foreach ($m in $list) {
        [void](Start-Pilox @('--offset-x', '0', '--mochi', $m))
        foreach ($k in 0, 1) {
            Wait-Pumping $(if ($k) { 420 } else { 1300 })
            $b = [PiloxScreen]::Capture([int](960 - $W / 2), 0, $W, $H)
            $g.DrawImage($b, ($i % 4) * $W * 2 + $k * $W, [int][math]::Floor($i / 4) * $H * 2, $W, $H); $b.Dispose()
        }
        Stop-Pilox
        $i++
    }
} finally { Stop-Pilox; $form.Close(); & $restore }
$out = Join-Path $script:Root 'target\shots\moods.png'
$sheet.Save($out); $g.Dispose(); $sheet.Dispose(); Write-Host "saved $out"

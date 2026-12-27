# The wallpaper (ARCHITECTURE 9.17): a video moves behind the desktop icons, stops while a
# window covers it and leaves nothing behind; a picture goes through Windows and the owner's own
# comes back exactly. The desktop is shown (as Win+D does) for about 2 s in each run, then the
# owner's windows return. Exit 1 on a failure.
#   scripts\wallpaper.ps1 [-Only video|picture]
param([ValidateSet('', 'video', 'picture')][string]$Only = '')
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$shots = Join-Path $script:Root 'target\shots'
$media = Join-Path $script:Root 'target\media'
$data = Join-Path $script:Root 'target\wallpaperdata'
New-Item -ItemType Directory -Force $shots, $media, $data | Out-Null
$fail = $false
function Fail([string]$m) { Write-Host "FAIL: $m"; $script:fail = $true }
$key = 'HKCU:\Control Panel\Desktop'
function Own { $k = Get-ItemProperty $key; "$($k.WallPaper)|$($k.WallpaperStyle)|$($k.TileWallpaper)" }
function Wait-Until($t0, [double]$sec) { $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
function Show-Desktop { (New-Object -ComObject Shell.Application).ToggleDesktop() }
# How many of a grid of points differ between two pictures of the screen.
function Get-Moved($a, $b) {
    $n = 0
    for ($x = 40; $x -lt $a.Width; $x += 60) { for ($y = 120; $y -lt $a.Height - 120; $y += 60) { if ($a.GetPixel($x, $y) -ne $b.GetPixel($x, $y)) { $n++ } } }
    return $n
}
function Get-Player($p) { Get-CimInstance Win32_Process -Filter "ParentProcessId=$($p.Id)" | Where-Object { $_.CommandLine -match '--video' } | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } }
$own = Own
$video = Join-Path $media 'loop.mp4'
if ($Only -ne 'picture' -and -not (Test-Path $video)) {
    & ffmpeg -v error -y -f lavfi -i 'testsrc2=size=1920x1080:rate=30:duration=4' -c:v libx264 -pix_fmt yuv420p -preset veryfast $video
    if (-not (Test-Path $video)) { Write-Host 'no test video (ffmpeg missing?)'; exit 1 }
}
$picture = 'C:\Windows\Web\Wallpaper\Windows\img0.jpg'
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "monitor": "primary", "island_visibility": "always", "game_mode": "off" }'
$shown = $false
try {
    foreach ($kind in @('video', 'picture') | Where-Object { -not $Only -or $_ -eq $Only }) {
        Write-Host "== $kind"
        Remove-Item (Join-Path $data '*') -Force -ErrorAction SilentlyContinue
        $file = if ($kind -eq 'video') { $video } else { $picture }
        $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '21', '--scenario', 'wallpaper', '--wallpaper', "`"$file`"", '--data-dir', $data))
        $t0 = Get-Date
        Wait-Until $t0 6.8; $before = Get-PiloxSample $p
        Wait-Until $t0 8.6; Show-Desktop; $shown = $true
        $player = Get-Player $p
        Wait-Until $t0 9.8; $v0 = if ($player) { $player.Refresh(); $player.TotalProcessorTime.TotalMilliseconds }
        $a = [PiloxScreen]::Capture(0, 0, 1920, 1080); $c0 = (Get-PiloxSample $p).CpuMs; Start-Sleep -Milliseconds 700
        $b = [PiloxScreen]::Capture(0, 0, 1920, 1080); $during = Get-PiloxSample $p
        if ($player) { $player.Refresh(); Write-Host ("player: cpu {0:n0} ms meanwhile, ws {1:n1} MB, private {2:n1} MB, threads {3}" -f ($player.TotalProcessorTime.TotalMilliseconds - $v0), ($player.WorkingSet64 / 1MB), ($player.PrivateMemorySize64 / 1MB), $player.Threads.Count) }
        Show-Desktop; $shown = $false
        Save-Png $b (Join-Path $shots "wallpaper_$kind.png")
        $moved = Get-Moved $a $b; $a.Dispose(); $b.Dispose()
        Write-Host "points that moved in 0.7 s: $moved; while shown: cpu $($during.CpuMs - $c0) ms in about 0.7 s, ws $($during.WorkingSetMB) MB, private $($during.PrivateMB) MB (before: $($before.PrivateMB))"
        if ($kind -eq 'video' -and $moved -lt 20) { Fail 'the video does not move behind the icons' }
        if ($kind -eq 'picture' -and (Own).Split('|')[0] -eq $own.Split('|')[0]) { Fail 'the picture was not set' }
        if ($kind -eq 'video' -and (Own) -ne $own) { Fail "a video must leave Windows' own wallpaper alone" }
        Wait-Until $t0 16; $c1 = Get-PiloxSample $p
        Wait-Until $t0 19; $c2 = Get-PiloxSample $p
        Write-Host "after it went: cpu $($c2.CpuMs - $c1.CpuMs) ms in 3 s, private $($c2.PrivateMB) MB, threads $($c2.Threads) (before: $($before.Threads))"
        if (Get-Player $p) { Fail 'the player process is still there' }
        if ($c2.PrivateMB -gt $before.PrivateMB + 2) { Fail 'Pilox kept memory' }
        if ($c2.CpuMs -ne $c1.CpuMs) { Write-Host 'note: some CPU while idle' }
        if ((Own) -ne $own) { Fail "the owner's wallpaper is not back: $(Own)" }
        if (-not $p.WaitForExit(8000)) { Fail 'the demo did not exit' }
        $log = @(Read-PiloxLogLines | Where-Object { $_ -match 'wallpaper' }) | Select-Object -Last 8
        $log | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'stopped|not started|by force|picture Hresult|not restored' }).Count) { Fail 'errors in the log' }
    }
} finally {
    if ($shown) { Show-Desktop }
    Stop-Pilox
    if ((Own) -ne $own) { Write-Host "putting the owner's wallpaper back by hand"; Fail 'left another wallpaper' }
    & $restore
}
if ($fail) { Write-Host 'wallpaper: FAIL'; exit 1 }
Write-Host 'wallpaper: PASS'

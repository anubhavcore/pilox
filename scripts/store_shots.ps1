# The pictures for the Store listing: target\store\shots\1_music.png ... (1920 x 1080), about 2 min.
#   -Only 5   one picture (its number; 8: the island in six other themes)
# README.md's pictures in docs\images are cut from the same ones.
# Pilox runs as a test instance over a full-screen backdrop of this script's own, so nothing of the
# owner's desktop is in them; the song is the test source's. -Exe-like overrides: $env:PILOX_EXE.
# 5_glass changes the wallpaper for about 7 s (Clear widgets bend the desktop itself) and gives it back.
param([int]$Only = 0)
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$out = Join-Path $script:Root 'target\store\shots'
New-Item -ItemType Directory -Force $out | Out-Null
$back = Join-Path $script:Root 'packaging\store\backdrop.jpg'
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
# -Calm: the picture out of focus, so that the island's own card is what one looks at.
function New-Backdrop([switch]$Calm) {
    $f = New-Object System.Windows.Forms.Form
    $f.FormBorderStyle = 'None'; $f.StartPosition = 'Manual'; $f.ShowInTaskbar = $false; $f.Bounds = $b
    $img = [System.Drawing.Image]::FromFile($back); $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    if ($Calm) {
        $tiny = New-Object System.Drawing.Bitmap $img, 40, 23; $img.Dispose(); $img = New-Object System.Drawing.Bitmap 240, 135
        $g = [System.Drawing.Graphics]::FromImage($img); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($tiny, -4, -4, 248, 143); $g.Dispose(); $tiny.Dispose()
    }
    $g = [System.Drawing.Graphics]::FromImage($bmp); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($img, 0, 0, $b.Width, $b.Height); $g.Dispose(); $img.Dispose()
    $f.BackgroundImage = $bmp
    [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $b.X, $b.Y, $b.Width, $b.Height)
    return $f
}
# One of Pilox's windows over everything, where it is.
function Show-OnTop([string]$class) {
    $w = Find-PiloxWindow $class; $r = New-Object PiloxNative+RECT; [void][PiloxNative]::GetWindowRect($w, [ref]$r)
    [PiloxScreen]::ShowTopmostNoActivate($w, $r.Left, $r.Top, $r.Right - $r.Left, $r.Bottom - $r.Top)
}
$script:SongId = 'Pilox.Song'
# A song that does not exist, with a cover cut from the backdrop: no artist's name in the listing.
function Start-Song {
    $dir = Join-Path $script:Root 'target\media'; New-Item -ItemType Directory -Force $dir | Out-Null
    $wav = Join-Path $dir 'song.wav'; $art = Join-Path $dir 'song.png'
    if (-not (Test-Path $wav)) {
        $rate = 8000; $n = $rate * 214; $data = New-Object byte[] (2 * $n)
        for ($i = 0; $i -lt $n; $i += 1) { if ($i % 4000 -lt 1200) { $v = [int](6000 * [math]::Sin($i * 0.17) * (1 - ($i % 4000) / 1200)); $data[2 * $i] = $v -band 255; $data[2 * $i + 1] = ($v -shr 8) -band 255 } }
        $w = New-Object System.IO.BinaryWriter ([IO.File]::Create($wav))
        $w.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $w.Write([int](36 + 2 * $n)); $w.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $w.Write([int]16); $w.Write([int16]1); $w.Write([int16]1)
        $w.Write([int]$rate); $w.Write([int](2 * $rate)); $w.Write([int16]2); $w.Write([int16]16); $w.Write([Text.Encoding]::ASCII.GetBytes('data')); $w.Write([int](2 * $n)); $w.Write($data); $w.Dispose()
    }
    $img = [System.Drawing.Image]::FromFile($back); $c = New-Object System.Drawing.Bitmap 512, 512; $g = [System.Drawing.Graphics]::FromImage($c)
    $g.DrawImage($img, (New-Object System.Drawing.Rectangle 0, 0, 512, 512), (New-Object System.Drawing.Rectangle 1400, 0, 560, 560), 'Pixel'); $g.Dispose(); $img.Dispose(); $c.Save($art); $c.Dispose()
    Remove-Item $script:MediaStopFile -ErrorAction SilentlyContinue
    return Start-Process powershell -WindowStyle Hidden -PassThru -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'mediasource.ps1'), '-Seconds', '40', '-StopFile', $script:MediaStopFile, '-Title', '"Moonlit"', '-Artist', '"Evening Light"', '-Tone', $wav, '-Art', $art, '-StartAt', '76', '-AppId', $script:SongId, '-Album', '"Winter Nights"')
}
function Get-Shot([string]$name, [string[]]$arguments, [double]$at, [string]$extra = '', [switch]$Media, [switch]$Settings, [string]$Theme = 'liquid-glass', [switch]$Calm) {
    $restore = Use-DefaultSettings ('{ ' + $extra + ' "real_glass": true, "theme": "' + $Theme + '", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }')
    $form = New-Backdrop -Calm:$Calm; $src = $null
    try {
        Wait-Pumping 500
        # Mochi awake, also when nobody has touched the PC for long.
        $a = @('--lens-still', '--mochi', 'calm') + $arguments
        if ($Media) { $src = Start-Song; $a += @('--media-source', $script:SongId) }
        [void](Start-Pilox $a); Wait-Pumping ([int]($at * 1000))
        if ($Settings) {
            # Over the backdrop, which lies over the Windows taskbar: that one may be out.
            Show-OnTop 'PiloxSettings'; Show-OnTop 'PiloxSurface'; Wait-Pumping 1200
        }
        $p = [PiloxScreen]::Capture($b.X, $b.Y, $b.Width, $b.Height)
        $s = New-Object System.Drawing.Bitmap 1920, 1080; $g = [System.Drawing.Graphics]::FromImage($s); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($p, 0, 0, 1920, 1080); $g.Dispose(); $p.Dispose()
        Save-Png $s (Join-Path $out "$name.png"); $s.Dispose(); Write-Host "saved $name"
    }
    finally { Stop-Pilox; if ($src) { Stop-MediaSource $src }; $form.Close(); & $restore }
}
# The Clear widgets lie under every window: a live thumbnail of theirs goes over the backdrop, which is
# the wallpaper meanwhile, so that the glass bends what the picture shows. Pilox's own wallpaper scenario
# puts it there at 7 s and gives the owner's back at 14 s.
function Get-GlassShot([string]$name, [string]$widgets) {
    Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class PiloxThumb {
    [StructLayout(LayoutKind.Sequential)] struct Props { public uint Flags; public int L, T, R, B, SL, ST, SR, SB; public byte Opacity; public int Visible, ClientOnly; }
    [DllImport("dwmapi.dll", PreserveSig = false)] static extern void DwmRegisterThumbnail(IntPtr to, IntPtr from, out IntPtr id);
    [DllImport("dwmapi.dll", PreserveSig = false)] static extern void DwmUpdateThumbnailProperties(IntPtr id, ref Props p);
    public static void Show(IntPtr to, IntPtr from, int w, int h) {
        IntPtr id; DwmRegisterThumbnail(to, from, out id);
        Props p = new Props(); p.Flags = 1 | 4 | 8; p.R = w; p.B = h; p.Opacity = 255; p.Visible = 1;
        DwmUpdateThumbnailProperties(id, ref p);
    }
}
'@
    $own = { $k = Get-ItemProperty 'HKCU:\Control Panel\Desktop'; "$($k.WallPaper)|$($k.WallpaperStyle)|$($k.TileWallpaper)" }
    $before = & $own
    $data = Join-Path $script:Root 'target\wallpaperdata'; New-Item -ItemType Directory -Force $data | Out-Null
    $restore = Use-DefaultSettings ('{ "mochi": true, "clocks": [], "widgets": [ ' + $widgets + ' ], "real_glass": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }')
    $form = New-Backdrop; $src = $null; $p = $null
    try {
        Wait-Pumping 500; $src = Start-Song
        $p = Start-Pilox @('--lens-still', '--mochi', 'calm', '--media-source', $script:SongId, '--demo', '17', '--scenario', 'wallpaper', '--wallpaper', "`"$back`"", '--data-dir', "`"$data`"")
        Wait-Pumping 9000
        [PiloxThumb]::Show($form.Handle, (Find-PiloxWindow 'PiloxWidgets'), $b.Width, $b.Height)
        Show-OnTop 'PiloxSurface'
        Wait-Pumping 1200
        $c = [PiloxScreen]::Capture($b.X, $b.Y, $b.Width, $b.Height)
        $s = New-Object System.Drawing.Bitmap 1920, 1080; $g = [System.Drawing.Graphics]::FromImage($s); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($c, 0, 0, 1920, 1080); $g.Dispose(); $c.Dispose()
        Save-Png $s (Join-Path $out "$name.png"); $s.Dispose(); Write-Host "saved $name"
        $form.Close(); $form = $null
    }
    finally {
        if ($form) { $form.Close() }
        # Never stopped early: its last step gives the owner's wallpaper back.
        if ($p -and -not $p.WaitForExit(20000)) { Write-Host 'the wallpaper run did not end by itself' }
        Stop-Pilox; if ($src) { Stop-MediaSource $src }; & $restore
        if ((& $own) -ne $before) { Write-Host "FAIL: the wallpaper is not the owner's again: $before" }
    }
}
# The widgets on Pilox's own grid (src/modules/widgets/grid.rs): cards of 158, 12 apart, from 32, 24. Every picture has
# one full block, two squares wide and three rows tall, over the dark side of the backdrop: the figure stays free.
$f = New-Object System.Windows.Forms.Form; $dip = [PiloxNative]::GetDpiForWindow($f.Handle) / 96; $f.Dispose()
$w = $b.Width / $dip; $h = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea.Height / $dip
$sizes = @{ calendar = 328, 243; visualizer = 328, 73; stats = 328, 158 }
# Each card: "kind column row look".
function Get-Block([string[]]$cards) {
    $inv = [Globalization.CultureInfo]::InvariantCulture
    @($cards | ForEach-Object {
        $kind, $col, $row, $p = $_ -split ' '
        $size = if ($sizes[$kind]) { $sizes[$kind] } else { 158, 158 }
        $x = ((32 + 170 * [int]$col + $size[0] / 2) / $w).ToString('0.#####', $inv); $y = ((24 + 170 * [double]::Parse($row, $inv) + $size[1] / 2) / $h).ToString('0.#####', $inv)
        '{ "kind": "' + $kind + '", "bento": true, "look": { "enabled": true, "plate": "' + $p + '", "plate_opacity": 1.0, "anchor": { "x": ' + $x + ', "y": ' + $y + ' } } }'
    }) -join ', '
}
$glass = Get-Block 'clock 0 0 clear', 'nowplaying 1 0 clear', 'calendar 0 1 clear', 'visualizer 0 2.5 clear'
$dark = Get-Block 'nowplaying 0 0 dark', 'reminders 1 0 dark', 'stats 0 1 dark', 'battery 0 2 dark', 'world 1 2 dark'
$light = Get-Block 'clock 0 0 white', 'nowplaying 1 0 blush', 'calendar 0 1 white', 'visualizer 0 2.5 blush'
$plain = '"mochi": true, "clocks": [],'
if ($Only -in 0, 1) { Get-Shot '1_music' @('--view', 'music') 6.5 $plain -Media -Calm }
if ($Only -in 0, 2) { Get-Shot '2_controls' @('--view', 'controls') 5 $plain -Calm }
if ($Only -in 0, 3) { Get-Shot '3_widgets' @('--view', 'compact') 14 "$plain `"clocks_on_top`": true, `"widgets`": [ $dark ]," -Media }
if ($Only -in 0, 4) { Get-Shot '4_settings' @('--view', 'desktop') 5 $plain -Settings }
if ($Only -in 0, 5) { Get-GlassShot '5_glass' $glass }
if ($Only -in 0, 6) { Get-Shot '6_light' @('--view', 'compact') 6.5 "$plain `"clocks_on_top`": true, `"widgets`": [ $light ]," -Media }
if ($Only -in 0, 7) { Get-Shot '7_focus' @('--view', 'focus') 5 $plain -Calm }
if ($Only -in 0, 8) { foreach ($t in 'clear', 'black', 'tide', 'dusk', 'ember', 'sakura') { Get-Shot "8_$t" @('--view', 'controls') 4 $plain -Theme $t -Calm } }
Write-Host $out

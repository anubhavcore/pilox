# Step 7e shots and the auto-hide pixel gate (BitBlt of the screen, CAPTUREBLT; no input).
#   Over a pure white and a dark wallpaper-like backdrop (a topmost, never-activated WinForms
#   window over the work area):
#     glass_island_<bg>.png    the compact pill (visibility "always")
#     glass_card_<bg>.png      the expanded card (--view controls)
#     glass_settings_<bg>.png  the Settings window (--demo --scenario showcase opens it at 5 s;
#                              lifted into the topmost band for its shot, as widgets.ps1 does)
#     glass_stats_<bg>.png     the work area with the Stats card (showcase, 10 s)
#   Auto-hide (the default visibility), over the white backdrop:
#     the top-centre 400 x 60 px strip with pilox tucked vs. the same strip with pilox not
#     running: 0 differing pixels (FAIL otherwise); then --demo --scenario reveal:
#     glass_reveal_dwell.png at 7.5 s (revealed by the strip dwell) and the strip again at 11 s
#     (tucked after the leave): 0 differing pixels.
# -Hud (Step 7e-fix) instead: the test media source plays, --demo --scenario hud raises the
#   brightness HUD at 10 s; glass_hud_media_<bg>.png at 10.9 s (the HUD alone, no thumb or bars).
# -Tuck (Step 7e-tuck) instead, auto-hide over the white backdrop: --tuck-freeze 0.5 parks the
#   tuck tween at p = 0.5 after the 8.5 s leave of --scenario reveal; glass_tuck_mid.png at 9.5 s
#   (half way up, 75 % opaque); then a normal run: the strip at 3 s and after the leave at 11 s
#   must match pilox not running (0 differing pixels).
# settings.json is backed up and restored. Always stops pilox. Exit 1 on a failed check.
param([switch]$Hud, [switch]$Tuck)
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()

if (-not ('PiloxGlass' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxGlass {
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    public static void Topmost(IntPtr h) { SetWindowPos(h, new IntPtr(-1), 0, 0, 0, 0, 0x0013); }
}
'@
}

$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
$shots = Join-Path $script:Root 'target\shots'
New-Item -ItemType Directory -Force $shots | Out-Null
$offsetArgs = @(Get-OffsetArgs)
$work = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$always = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "exclude_from_capture": false, "clocks_on_top": true, "island_visibility": "always" }'
$autoHide = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "exclude_from_capture": false }'

function New-Backdrop([string]$style) {
    $area = $screen
    $f = New-Object System.Windows.Forms.Form
    $f.FormBorderStyle = 'None'
    $f.StartPosition = 'Manual'
    $f.ShowInTaskbar = $false
    $bmp = New-Object System.Drawing.Bitmap($area.Width, $area.Height)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $rect = New-Object System.Drawing.Rectangle(0, 0, $area.Width, $area.Height)
    if ($style -eq 'white') {
        $g.Clear([System.Drawing.Color]::White)
    } else {
        $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect,
            [System.Drawing.Color]::FromArgb(22, 34, 56), [System.Drawing.Color]::FromArgb(84, 52, 80), 55.0)
        $g.FillRectangle($brush, $rect)
        $brush.Dispose()
    }
    $g.Dispose()
    $f.BackgroundImage = $bmp
    [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $area.X, $area.Y, $area.Width, $area.Height)
    [System.Windows.Forms.Application]::DoEvents()
    return $f
}

function Save-Rect([int]$x, [int]$y, [int]$w, [int]$h, [string]$name) {
    $bmp = [PiloxScreen]::Capture($x, $y, $w, $h)
    Save-Png $bmp (Join-Path $shots "$name.png")
    Write-Host "saved target\shots\$name.png"
    return $bmp
}

# The top-centre strip the island tucks away from.
function Get-Strip {
    $w = 400; $h = 60
    return [PiloxScreen]::Capture([int]($screen.X + $screen.Width / 2 - $w / 2), $screen.Y, $w, $h)
}

function Compare-Bitmaps($a, $b) {
    $n = 0
    for ($y = 0; $y -lt $a.Height; $y++) {
        for ($x = 0; $x -lt $a.Width; $x++) {
            if ($a.GetPixel($x, $y).ToArgb() -ne $b.GetPixel($x, $y).ToArgb()) { $n++ }
        }
    }
    return $n
}

function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}

function Wait-Until($t0, [double]$sec) {
    $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
    if ($ms -gt 0) { Wait-Pumping $ms }
}

$restore = Use-DefaultSettings $always
$form = $null
$source = $null
try {
    if ($Hud) {
        foreach ($bg in @('dark', 'white')) {
            $form = New-Backdrop $bg
            Set-TestSettings $always
            $source = Start-MediaSource 30
            $p = Start-Pilox ($offsetArgs + @('--demo', '14', '--scenario', 'hud') + (Get-TestMediaArgs))
            $t0 = Get-Date
            Wait-Until $t0 9.0
            $s = [PiloxNative]::GetDpiForWindow((Find-PiloxWindow 'PiloxSurface')) / 96.0
            $iw = [int](440 * $s); $ih = [int](120 * $s)
            $x = [int]($screen.X + $screen.Width / 2 - $iw / 2)
            $null = Save-Rect $x $screen.Y $iw $ih "glass_media_compact_$bg"
            Wait-Until $t0 10.9
            $null = Save-Rect $x $screen.Y $iw $ih "glass_hud_media_$bg"
            $log = Get-PiloxLog $p
            Stop-Pilox
            Stop-MediaSource $source; $source = $null
            $log | Where-Object { $_ -match 'hud: alert|media: |demo system' } | ForEach-Object { Write-Host "log: $_" }
            $form.Close(); $form.Dispose(); $form = $null
        }
        return
    }
    if ($Tuck) {
        $form = New-Backdrop 'white'
        Wait-Pumping 500
        $ref = Get-Strip
        Set-TestSettings $autoHide
        $p = Start-Pilox ($offsetArgs + @('--demo', '11', '--scenario', 'reveal', '--tuck-freeze', '0.5'))
        $t0 = Get-Date
        Wait-Until $t0 9.5
        $s = [PiloxNative]::GetDpiForWindow((Find-PiloxWindow 'PiloxSurface')) / 96.0
        $iw = [int](440 * $s); $ih = [int](120 * $s)
        $null = Save-Rect ([int]($screen.X + $screen.Width / 2 - $iw / 2)) $screen.Y $iw $ih 'glass_tuck_mid'
        $mid = Compare-Bitmaps $ref (Get-Strip)
        Write-Host "mid-tuck (frozen at p 0.5): $mid top-centre pixels differ"
        if ($mid -eq 0) { Fail 'nothing visible at the frozen mid-tuck' }
        Stop-Pilox
        $p = Start-Pilox ($offsetArgs + @('--demo', '13', '--scenario', 'reveal'))
        $t0 = Get-Date
        Wait-Until $t0 3.0
        $d = Compare-Bitmaps $ref (Get-Strip)
        Write-Host "auto-hide tucked at 3 s: $d top-centre pixels differ"
        if ($d -ne 0) { Fail "tucked island left $d pixels at the top centre" }
        Wait-Until $t0 11.0
        $after = Get-Strip
        Save-Png $after (Join-Path $shots 'glass_strip_tucked_after.png')
        $da = Compare-Bitmaps $ref $after
        Write-Host "tucked again after the leave at 11 s: $da top-centre pixels differ"
        if ($da -ne 0) { Fail "tucked island left $da pixels after the leave" }
        $log = Get-PiloxLog $p
        Stop-Pilox
        $log | Where-Object { $_ -match 'reveal:' } | ForEach-Object { Write-Host "log: $_" }
        return
    }
    foreach ($bg in @('white', 'dark')) {
        $form = New-Backdrop $bg
        # Compact pill and the showcase (Settings window at 5-8 s, the Stats card from 4 s).
        Set-TestSettings $always
        $p = Start-Pilox ($offsetArgs + @('--demo', '16', '--scenario', 'showcase'))
        $t0 = Get-Date
        Wait-Until $t0 2.5
        $s = [PiloxNative]::GetDpiForWindow((Find-PiloxWindow 'PiloxSurface')) / 96.0
        $iw = [int](440 * $s); $ih = [int](120 * $s)
        $null = Save-Rect ([int]($screen.X + $screen.Width / 2 - $iw / 2)) $screen.Y $iw $ih "glass_island_$bg"
        Wait-Until $t0 6.6
        $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id
        if ($sw -eq [IntPtr]::Zero) { Fail "no Settings window at 6.6 s ($bg)" } else {
            [PiloxGlass]::Topmost($sw)
            Wait-Pumping 600
            $r = New-Object PiloxGlass+RECT
            [void][PiloxGlass]::GetWindowRect($sw, [ref]$r)
            # A margin around the window shows its edge against the backdrop.
            $m = [int](16 * $s)
            $null = Save-Rect ($r.Left - $m) ($r.Top - $m) ($r.Right - $r.Left + 2 * $m) ($r.Bottom - $r.Top + 2 * $m) "glass_settings_$bg"
        }
        Wait-Until $t0 10.5
        $null = Save-Rect $work.X $work.Y $work.Width $work.Height "glass_stats_$bg"
        Stop-Pilox

        # The expanded card.
        $p = Start-Pilox ($offsetArgs + @('--view', 'controls'))
        Wait-Pumping 2500
        $cw = [int](700 * $s); $ch = [int](420 * $s)
        $null = Save-Rect ([int]($screen.X + $screen.Width / 2 - $cw / 2)) $screen.Y $cw $ch "glass_card_$bg"
        Stop-Pilox
        $form.Close(); $form.Dispose(); $form = $null
    }

    # Auto-hide: tucked = no pixel at the top centre.
    $form = New-Backdrop 'white'
    Wait-Pumping 500
    $ref = Get-Strip
    Save-Png $ref (Join-Path $shots 'glass_strip_ref.png')
    Set-TestSettings $autoHide
    $p = Start-Pilox ($offsetArgs + @('--demo', '13', '--scenario', 'reveal'))
    $t0 = Get-Date
    Wait-Until $t0 3.0
    $tucked = Get-Strip
    Save-Png $tucked (Join-Path $shots 'glass_strip_tucked.png')
    $d = Compare-Bitmaps $ref $tucked
    Write-Host "auto-hide tucked at 3 s: $d of $($ref.Width * $ref.Height) top-centre pixels differ from pilox not running"
    if ($d -ne 0) { Fail "tucked island left $d pixels at the top centre" }
    Wait-Until $t0 7.5
    $s = [PiloxNative]::GetDpiForWindow((Find-PiloxWindow 'PiloxSurface')) / 96.0
    $iw = [int](440 * $s); $ih = [int](120 * $s)
    $dwell = Save-Rect ([int]($screen.X + $screen.Width / 2 - $iw / 2)) $screen.Y $iw $ih 'glass_reveal_dwell'
    $revealed = Get-Strip
    $dr = Compare-Bitmaps $ref $revealed
    Write-Host "revealed by the dwell at 7.5 s: $dr top-centre pixels differ"
    if ($dr -eq 0) { Fail 'the strip dwell did not reveal the island' }
    Wait-Until $t0 11.0
    $after = Get-Strip
    $da = Compare-Bitmaps $ref $after
    Write-Host "tucked again after the leave at 11 s: $da top-centre pixels differ"
    if ($da -ne 0) { Fail "tucked island left $da pixels after the leave" }
    $log = Get-PiloxLog $p
    Stop-Pilox
    $log | Where-Object { $_ -match 'reveal:|demo: (strip|pointer|reveal|quick|peek)' } | ForEach-Object { Write-Host "log: $_" }
}
finally {
    Stop-Pilox
    Stop-MediaSource $source
    if ($form) { $form.Close(); $form.Dispose() }
    & $restore
}
if ($fail) { Write-Host 'glass: FAIL'; exit 1 }
Write-Host 'glass: PASS'
exit 0

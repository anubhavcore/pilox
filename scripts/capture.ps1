# Phase 2 G5: "Hide from screen capture". With exclude_from_capture on, a BitBlt capture of the
# island rect must not contain the pill; with it off, it must. The setting is applied through
# settings.json (the same path the tray toggle persists).
# It uses the opaque Graphite theme and counts pixels of its body colour #2C2C2E inside the card,
# away from text and edges. A black and white window stands behind the island: a dark app there can
# have that very grey (6.7 % once). Writes target\shots\capture_on.png / capture_off.png.
# settings.json is backed up and restored. Always stops pilox.

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()

if (-not ('PiloxColor' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
public static class PiloxColor {
    // Fraction of pixels in the rect within `tol` of (r, g, b) on every channel.
    public static double Fraction(Bitmap b, int x0, int y0, int w, int h, int r, int g, int bl, int tol) {
        int hit = 0, n = 0;
        for (int y = y0; y < y0 + h; y++) for (int x = x0; x < x0 + w; x++) {
            Color c = b.GetPixel(x, y);
            if (Math.Abs(c.R - r) <= tol && Math.Abs(c.G - g) <= tol && Math.Abs(c.B - bl) <= tol) hit++;
            n++;
        }
        return (double)hit / n;
    }
}
'@
}

$shots = Join-Path $script:Root 'target\shots'
$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings
$code = 1
$form = $null
try {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $form = New-PatternWindow $b.X $b.Y $b.Width ([int]($b.Height * 0.5)) 'stripes'
    $results = @{}
    foreach ($on in @($true, $false)) {
        $flag = if ($on) { 'true' } else { 'false' }
        Set-TestSettings ('{ "theme": "graphite", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": ' + $flag + ' }')
        $p = Start-Pilox ($offsetArgs + @('--view', 'music'))
        Wait-Pumping 2500
        $h = (Find-PiloxWindow 'PiloxProxy')
        $rc = New-Object PiloxNative+RECT
        [void][PiloxNative]::GetWindowRect($h, [ref]$rc)
        $s = [PiloxNative]::GetDpiForWindow($h) / 96.0
        $w = [int](420 * $s); $hh = [int](150 * $s)
        $x = [int](($rc.Left + $rc.Right) / 2 - $w / 2); $y = $rc.Top
        $shot = [PiloxScreen]::Capture($x, $y, $w, $hh)
        $name = if ($on) { 'capture_on' } else { 'capture_off' }
        Save-Png $shot (Join-Path $shots "$name.png")
        # Card interior below the hero text: plain body colour when the pill is captured.
        $fx = [int](90 * $s); $fy = [int](94 * $s); $fw = $w - 2 * $fx; $fh = [int](10 * $s)
        $frac = [PiloxColor]::Fraction($shot, $fx, $fy, $fw, $fh, 0x2C, 0x2C, 0x2E, 6)
        $results[$on] = $frac
        Write-Host ("exclude_from_capture={0}: {1:P1} of the card interior has the Graphite body colour" -f $flag, $frac)
        $shot.Dispose()
        Stop-Pilox
    }
    $pass = ($results[$true] -lt 0.02) -and ($results[$false] -gt 0.9)
    if ($pass) { Write-Host 'capture: PASS'; $code = 0 } else { Write-Host 'capture: FAIL' }
}
finally {
    Stop-Pilox
    if ($form) { $form.Close() }
    & $restore
}
exit $code

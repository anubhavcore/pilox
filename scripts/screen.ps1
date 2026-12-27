# Screen-capture helpers for the Pilox scripts. Dot-source after native.ps1.
# Captures use BitBlt from the screen DC with CAPTUREBLT (what the user sees, including layered
# windows); PrintWindow cannot capture composition content, so it is never used.

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

if (-not ('PiloxScreen' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class PiloxScreen {
    [DllImport("user32.dll")] static extern IntPtr GetDC(IntPtr hwnd);
    [DllImport("user32.dll")] static extern int ReleaseDC(IntPtr hwnd, IntPtr dc);
    [DllImport("gdi32.dll")] static extern bool BitBlt(IntPtr dst, int x, int y, int w, int h, IntPtr src, int sx, int sy, uint rop);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, uint flags);
    // Shows a window topmost without activating it: the foreground app keeps focus and stays
    // foreground, and a full-screen app cannot hide the pattern. Pilox, started later, is above.
    // Below topmost windows again, in place and without activation.
    public static void DropTopmost(IntPtr hwnd) { SetWindowPos(hwnd, new IntPtr(-2), 0, 0, 0, 0, 0x13); }
    public static void ShowTopmostNoActivate(IntPtr hwnd, int x, int y, int w, int h) {
        const uint SWP_NOACTIVATE = 0x0010, SWP_SHOWWINDOW = 0x0040;
        ShowWindow(hwnd, 4); // SW_SHOWNOACTIVATE
        SetWindowPos(hwnd, new IntPtr(-1), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
    const uint SRCCOPY = 0x00CC0020, CAPTUREBLT = 0x40000000;

    // Physical-pixel screen rectangle -> bitmap.
    public static Bitmap Capture(int x, int y, int w, int h) {
        Bitmap bmp = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        using (Graphics g = Graphics.FromImage(bmp)) {
            IntPtr dst = g.GetHdc();
            IntPtr src = GetDC(IntPtr.Zero);
            BitBlt(dst, 0, 0, w, h, src, x, y, SRCCOPY | CAPTUREBLT);
            ReleaseDC(IntPtr.Zero, src);
            g.ReleaseHdc(dst);
        }
        return bmp;
    }

    static double Lum(Color c) { return 0.2126 * c.R + 0.7152 * c.G + 0.0722 * c.B; }

    // Mean luminance and mean absolute horizontal+vertical luminance gradient inside a rect.
    public static double[] Stats(Bitmap b, int x0, int y0, int w, int h) {
        double sum = 0, grad = 0; int n = 0;
        for (int y = y0; y < y0 + h - 1; y++) {
            for (int x = x0; x < x0 + w - 1; x++) {
                double l = Lum(b.GetPixel(x, y));
                sum += l;
                grad += Math.Abs(l - Lum(b.GetPixel(x + 1, y))) + Math.Abs(l - Lum(b.GetPixel(x, y + 1)));
                n++;
            }
        }
        return new double[] { sum / n, grad / n };
    }

    // Fraction of pixels in the rect that differ from the same pixel in `a` by more than tol.
    public static double DiffFraction(Bitmap a, Bitmap b, int x0, int y0, int w, int h, int tol) {
        int diff = 0, n = 0;
        for (int y = y0; y < y0 + h; y++) {
            for (int x = x0; x < x0 + w; x++) {
                Color p = a.GetPixel(x, y), q = b.GetPixel(x, y);
                if (Math.Abs(p.R - q.R) > tol || Math.Abs(p.G - q.G) > tol || Math.Abs(p.B - q.B) > tol) diff++;
                n++;
            }
        }
        return (double)diff / n;
    }
}
'@
}

# A background process may not take the front: for the call its input is joined to the front window's.
if (-not ('PiloxFront' -as [type])) {
    Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public static class PiloxFront {
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool on);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    public static bool Is(IntPtr h) { return GetForegroundWindow() == h; }
    public static void To(IntPtr h) { uint me = GetCurrentThreadId(), fg = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero); AttachThreadInput(me, fg, true); BringWindowToTop(h); SetForegroundWindow(h); AttachThreadInput(me, fg, false); }
}
'@
}

# A plain WinForms window with a pattern, placed behind the island so blur and outlines are
# measurable. Topmost but never activated (see ShowTopmostNoActivate); closed after each check.
function New-PatternWindow([int]$X, [int]$Y, [int]$W, [int]$H, [string]$Style = 'stripes') {
    $f = New-Object System.Windows.Forms.Form
    $f.FormBorderStyle = 'None'
    $f.StartPosition = 'Manual'
    $f.ShowInTaskbar = $false
    $f.Location = New-Object System.Drawing.Point($X, $Y)
    $f.Size = New-Object System.Drawing.Size($W, $H)
    $bmp = New-Object System.Drawing.Bitmap($W, $H)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    if ($Style -eq 'white') {
        # Pure white: the worst case for white text and icons seen through the glass.
        $g.Clear([System.Drawing.Color]::White)
        $g.Dispose()
        $f.BackgroundImage = $bmp
        [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $X, $Y, $W, $H)
        [System.Windows.Forms.Application]::DoEvents()
        return $f
    }
    if ($Style -eq 'grey') {
        # Flat light grey with a darker band, to judge outline, ears, stroke and shadow.
        $g.Clear([System.Drawing.Color]::FromArgb(200, 200, 204))
        $band = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(70, 72, 80))
        $g.FillRectangle($band, 0, [int]($H * 0.55), $W, $H)
        $band.Dispose(); $g.Dispose()
        $f.BackgroundImage = $bmp
        [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $X, $Y, $W, $H)
        [System.Windows.Forms.Application]::DoEvents()
        return $f
    }
    if ($Style -eq 'bright' -or $Style -eq 'dark') {
        # 'bright': saturated colour bands on white with black text, to judge the glass (blur,
        # colour, depth, edge highlight). 'dark': dim bands on near-black with grey text, to
        # judge text crispness and the edge over a dark wallpaper.
        $bright = $Style -eq 'bright'
        $g.Clear($(if ($bright) { [System.Drawing.Color]::White } else { [System.Drawing.Color]::FromArgb(14, 15, 20) }))
        $hues = if ($bright) {
            @(@(255, 59, 48), @(255, 149, 0), @(255, 214, 10), @(52, 199, 89), @(0, 199, 190), @(10, 132, 255), @(94, 92, 230), @(255, 45, 146))
        } else {
            @(@(38, 44, 78), @(66, 30, 52), @(24, 58, 54), @(52, 46, 30))
        }
        $bandW = 46
        for ($i = -$H; $i -lt $W; $i += $bandW) {
            $c = $hues[[int](($i + $H) / $bandW) % $hues.Count]
            $b = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb($c[0], $c[1], $c[2]))
            # Diagonal band, with a gap of background between bands.
            $pts = @(
                (New-Object System.Drawing.Point($i, 0)), (New-Object System.Drawing.Point(($i + $bandW - 12), 0)),
                (New-Object System.Drawing.Point(($i + $bandW - 12 + $H), $H)), (New-Object System.Drawing.Point(($i + $H), $H)))
            $g.FillPolygon($b, $pts)
            $b.Dispose()
        }
        $font = New-Object System.Drawing.Font('Segoe UI', 14)
        $ink = if ($bright) { [System.Drawing.Brushes]::Black } else { New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(150, 150, 160)) }
        for ($yy = 4; $yy -lt $H; $yy += 34) {
            $g.DrawString('Pilox backdrop test pattern 0123456789', $font, $ink, 8, $yy)
        }
        $font.Dispose(); $g.Dispose()
        $f.BackgroundImage = $bmp
        [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $X, $Y, $W, $H)
        [System.Windows.Forms.Application]::DoEvents()
        return $f
    }
    $g.Clear([System.Drawing.Color]::White)
    $colors = @([System.Drawing.Color]::Black, [System.Drawing.Color]::Red, [System.Drawing.Color]::Blue, [System.Drawing.Color]::Black, [System.Drawing.Color]::Green)
    for ($i = 0; $i -lt $W; $i += 12) {
        $b = New-Object System.Drawing.SolidBrush($colors[($i / 12) % $colors.Count])
        $g.FillRectangle($b, $i, 0, 6, $H)
        $b.Dispose()
    }
    $font = New-Object System.Drawing.Font('Segoe UI', 14)
    for ($yy = 4; $yy -lt $H; $yy += 28) {
        $g.DrawString('Pilox backdrop test pattern 0123456789', $font, [System.Drawing.Brushes]::Black, 8, $yy)
    }
    $font.Dispose(); $g.Dispose()
    $f.BackgroundImage = $bmp
    [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $X, $Y, $W, $H)
    [System.Windows.Forms.Application]::DoEvents()
    return $f
}

function Save-Png($bmp, [string]$path) {
    $dir = Split-Path -Parent $path
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force $dir | Out-Null }
    $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
}

# Waits while pumping the pattern window's messages so it stays painted.
function Wait-Pumping([int]$Ms) {
    $end = (Get-Date).AddMilliseconds($Ms)
    while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 30 }
}

# Captures only the island: a $WDip x $HDip rectangle at the top centre of its surface window
# (the rest of the screen is the owner's), saved as target\shots\<name>.png.
function Save-IslandShot([string]$name, [int]$WDip = 440, [int]$HDip = 220) {
    [PiloxNative]::PerMonitorAware()
    $h = (Find-PiloxWindow 'PiloxSurface')
    $r = New-Object PiloxNative+RECT
    if ($h -eq [IntPtr]::Zero -or -not [PiloxNative]::GetWindowRect($h, [ref]$r)) { return }
    $k = [PiloxNative]::GetDpiForWindow($h) / 96.0
    $w = [int]($WDip * $k); $hh = [int]($HDip * $k)
    $x = [int](($r.Left + $r.Right) / 2 - $w / 2)
    $bmp = [PiloxScreen]::Capture($x, $r.Top, $w, $hh)
    New-Item -ItemType Directory -Force (Join-Path $script:Root 'target\shots') | Out-Null
    Save-Png $bmp (Join-Path $script:Root "target\shots\$name.png"); $bmp.Dispose()
    Write-Host "saved target\shots\$name.png"
}

# Desktop clock gate and screenshots (no input is injected; --demo fires the same functions the
# pointer and the menu do).
#   -Shot  the default clock kept above a dark backdrop, saved to target\shots.
#   -Demo  --demo 24 --scenario widgets (layer kept above windows): edit mode at 8 s, drag,
#          colour, spacing, size, two styles (white, then dark at size L), done at 15 s with a
#          drag without edit mode, locked at 15.6 s, then the clock off / on / off / on, then the
#          owner's clocks back. Checks: every step is in the log; in edit mode the layer's hit
#          window takes the pointer at the clock (WindowFromPoint); unlocked after edit mode it
#          takes it at the clock but not beside it; locked, no Pilox window takes it at the clock;
#          the second off/on cycle leaves no handle, GDI or USER object and no private bytes
#          behind. Shots of three steps are saved.
#   -Pins  --demo 40 --scenario pins (Phase 6 G5): clocks off at 8 s, all eleven widgets pinned at
#          9 s, the Focus timer card edited at 15 s (drag, size, spacing, colour, backdrop, started; the battery Blush),
#          done at 18 s, all unpinned at 20 s. Checks: 11 pinned (Bento cards; the Audio Visualizer's
#          baseline is IDLE without media); working set while pinned
#          <= 55 MB; 3 s after unpinning (both samples follow a working-set trim), working set
#          and private bytes within 2 MB of the sample before pinning (11 s after: reported); the sampler and the photo frame's device come and go; no
#          socket (weather is off by default). Shots of all nine and of the edit.
#   -Wave  --demo 30 --scenario showcase with the test media source (Steps 7c-viz, 7c-tune;
#          Dot-Matrix Bento Phase 2): the Mond clock, System stats tinted teal (unpinned at 14 s,
#          before the pause) and the Audio Visualizer card over a dark backdrop, listening to the
#          real loopback. Settings opens on the clock at 5 s and its Size slider is dragged to
#          200 % (shot tune_settings_size), closed at 8 s. Shots while the tone plays (two, 1.5 s
#          apart; copies tune_stats_tint and tune_mond_2x) and after the source pauses at 18 s
#          (the card back to its IDLE baseline). Checks: one capture thread while playing, the
#          capture start and stop are logged, its thread is gone after the pause, no failures,
#          0 ms CPU while paused.
#   -Spacing  --demo 12 --scenario spacing (Step 7c-spacing) with four clocks (three off), so
#          the Widgets page has three card rows: the first clock shows WEDNESDAY, Settings opens
#          on it at 3 s and Letter spacing / Line spacing are dragged to 14 px / 50 % (shot
#          spacing_settings_top), the grouped card scrolls to its last row at 6 s (shot
#          spacing_settings_bottom), Settings closes at 8 s (shot spacing_mond_14px_50pct).
#          Checks: the drags, the scroll and the values are logged, no failures.
#   -Bento  --demo 115 --scenario bento (Step 10a) over a dark backdrop, the layer kept above
#          windows: the Bento stack (White digital clock, Timer idle then running, Now Playing with a
#          demo session and Devanagari lyrics, Reminders, Weather, Battery, Stats, World, Photo),
#          the Now Playing sheet (volume and play toggled in memory), Back, the Reminders 2x2 sheet over rows
#          held in memory (an untimed item added with Enter, "Call Sam at 9pm" with the "+",
#          the overdue row ticked; no store is touched), Esc, the clock's
#          three Stitch variants (Obsidian digital, White digital, Clear dot dial), the Battery
#          card's states (84 % charging on White, the 12 % low-power alert, 64 % on battery on
#          Obsidian), the Focus timer's states (paused with its reset badge, the idle picker a
#          wheel notch longer at 30:00, the length field with "45" typed, 45:00 after
#          Enter, SESSION DONE with its burst, the break running), the World Time card
#          (BOG / LON / BKK on Obsidian, so day and night rows both show; White; no zones with
#          its + ADD ZONE pill; the pill clicked and "This PC's time" picked: one HOME row and
#          the pill in the next row), the Photo card (the test picture under its date badge,
#          the badge switched off from the card's menu, a picked file gone: "Photo unavailable",
#          no picture at all: "No photo"), the Weather card (a six-day forecast held in
#          memory on Obsidian, White in degrees F from its menu, Loading, OFFLINE . RETRY, the
#          pill clicked: weather is off in the test settings, so SET A PLACE), the System Stats
#          card from numbers held in memory (34 % / 68 % with Stitch's bars and the 56 % line,
#          CPU Peak at 94 %, the first on White, then clicked to GPU, RAM and Network), the
#          test picture back with "Change every" 5 min from the Photo menu and a click to the
#          next picture by name (photo2.png), Settings on the Photo card then the Stats card
#          (shots bento_settings_photo / _stats), the Audio Visualizer card held in memory (live
#          levels on Obsidian, MUTED from its speaker button (in memory: the PC's speakers are
#          never touched), SILENT, live on White and on Blush; shots bento_audio_live / _muted /
#          _silent / _white / _blush), the Calendar with reminder days held in memory (Blush,
#          Obsidian, White, then Blush with none: NO EVENTS; shots bento_calendar / _obsidian /
#          _white / _empty), the Reminders card held in memory (Stitch's day on Obsidian, White,
#          every row ticked: "All clear for today", the 2x2 sheet scrolled a notch; shots
#          bento_reminders / _white / _empty / _sheet), Now Playing held in memory over the demo's
#          own session (playing with its synced lyric line on Obsidian, paused, idle with OPEN
#          PLAYER clicked: logged only, playing on White, the 2x2 sheet with the lyric window;
#          shots bento_media_playing / _paused / _idle / _white / _sheet; no media, volume or
#          launch command leaves the app), restore. Shots target\shots\bento_*.png. Checks: every
#          step and sheet open/close is logged, the sheet's hit window takes the pointer, the
#          keys' thread is joined after each close, no failures.
#   -Desktop  (Step 10a-fix1) default settings (layer directly above the shell's desktop host):
#          "show desktop" (Shell.Application ToggleDesktop, as Win+D), explorer's desktop window
#          raised to HWND_TOP (what explorer does a moment after Win+D and after the desktop
#          menu's Refresh, with no event), the desktop view's Refresh (WM_COMMAND 0x7103), then
#          ToggleDesktop back. Checks (z-order walk): after each step the layer is above the
#          desktop host with its hit window directly above it, and the island above both; once
#          back, the layer is out of the topmost band and above the host, and after the next
#          foreground change directly above it.
# settings.json is backed up and restored. Exit 1 on a failed gate, 2 on user input.
param([switch]$Shot, [switch]$Demo, [switch]$Pins, [switch]$Wave, [switch]$Spacing, [switch]$Bento, [switch]$Desktop)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()

if (-not ('PiloxClass' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class PiloxClass {
    [StructLayout(LayoutKind.Sequential)] public struct PT { public int X; public int Y; }
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(PT p);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    // Into the topmost band without activation, so a normal window shows over the backdrop.
    public static void Topmost(IntPtr h) { SetWindowPos(h, new IntPtr(-1), 0, 0, 0, 0, 0x0013); }
    public static string At(int x, int y) {
        PT p; p.X = x; p.Y = y;
        IntPtr h = WindowFromPoint(p);
        if (h == IntPtr.Zero) return "";
        StringBuilder s = new StringBuilder(128);
        GetClassNameW(h, s, 128);
        return s.ToString();
    }
}
'@
}

if (-not ('PiloxZ' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class PiloxZ {
    [DllImport("user32.dll")] static extern IntPtr GetTopWindow(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint c);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr h, int i);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string c, string n);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int n);
    // Windows the layer would cover: shown, not minimised, not cloaked, between it and the host.
    public static string Between(uint pid) {
        IntPtr host = Host();
        var sb = new StringBuilder();
        bool on = false;
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero && h != host; h = GetWindow(h, 2)) {
            if (on && IsWindowVisible(h) && !IsIconic(h)) {
                int cloaked; if (DwmGetWindowAttribute(h, 14, out cloaked, 4) == 0 && cloaked != 0) continue;
                sb.Append(Cls(h)).Append(' ');
            }
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && Cls(h) == "PiloxWidgets") on = true;
        }
        return sb.ToString().Trim();
    }
    static string Cls(IntPtr h) { var s = new StringBuilder(64); GetClassNameW(h, s, 64); return s.ToString(); }
    // The top-level window holding SHELLDLL_DefView (Progman on 24H2+, else a WorkerW).
    public static IntPtr Host() {
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2)) {
            string c = Cls(h);
            if ((c == "Progman" || c == "WorkerW") && FindWindowExW(h, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) return h;
        }
        return IntPtr.Zero;
    }
    // Explorer raising its desktop window over the normal band (no activation).
    public static void RaiseHost() { SetWindowPos(Host(), IntPtr.Zero, 0, 0, 0, 0, 0x13); }
    public static void Refresh() { PostMessageW(FindWindowExW(Host(), IntPtr.Zero, "SHELLDLL_DefView", null), 0x111, new IntPtr(0x7103), IntPtr.Zero); }
    // "surface hit layer host next" z positions (-1 missing), topmost flag of the layer, and
    // whether the window right below the layer is the host.
    public static string Order(uint pid) {
        IntPtr host = Host();
        int i = 0, surface = -1, hit = -1, layer = -1, at = -1; bool top = false, next = false;
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2), i++) {
            if (h == host) at = i;
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid || !IsWindowVisible(h)) continue;
            string c = Cls(h);
            if (c == "PiloxSurface") surface = i;
            else if (c == "PiloxWidgetHit") hit = i;
            else if (c == "PiloxWidgets") { layer = i; top = (GetWindowLongW(h, -20) & 8) != 0; next = GetWindow(h, 2) == host; }
        }
        return string.Format("{0} {1} {2} {3} {4} {5}", surface, hit, layer, at, top ? 1 : 0, next ? 1 : 0);
    }
}
'@
}

if (-not ('PiloxStrip' -as [type])) {
    Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class PiloxStrip {
    static int[] Rows(string path, int rows, out int w) {
        using (var b = new Bitmap(path)) {
            w = b.Width;
            int h = Math.Min(rows, b.Height);
            var d = b.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            var px = new int[w * h];
            for (int y = 0; y < h; y++) Marshal.Copy(new IntPtr(d.Scan0.ToInt64() + (long)y * d.Stride), px, y * w, w);
            b.UnlockBits(d);
            return px;
        }
    }
    // Pixels within `tol` (per channel) of the colour in rows from..rows-1.
    public static int Count(string path, int from, int rows, int r, int g, int b, int tol) {
        int w; var px = Rows(path, rows, out w);
        int n = 0;
        for (int i = from * w; i < px.Length; i++) {
            int c = px[i];
            if (Math.Abs(((c >> 16) & 255) - r) <= tol && Math.Abs(((c >> 8) & 255) - g) <= tol && Math.Abs((c & 255) - b) <= tol) n++;
        }
        return n;
    }
    // Pixels that differ between two shots in the top `rows` rows.
    public static int Diff(string a, string b, int rows) {
        int w1, w2; var p = Rows(a, rows, out w1); var q = Rows(b, rows, out w2);
        int n = 0;
        for (int i = 0; i < Math.Min(p.Length, q.Length); i++) if (p[i] != q[i]) n++;
        return n;
    }
    // Pixels in the top `rows` rows that differ by more than `tol` in a channel, outside the
    // centre band `skip` pixels wide (the island lives there).
    public static int DiffOutside(string a, string b, int rows, int skip, int tol) {
        int w1, w2; var p = Rows(a, rows, out w1); var q = Rows(b, rows, out w2);
        int lo = (w1 - skip) / 2, hi = (w1 + skip) / 2, n = 0;
        for (int i = 0; i < Math.Min(p.Length, q.Length); i++) {
            int x = i % w1;
            if (x >= lo && x < hi) continue;
            int c = p[i], d = q[i];
            if (Math.Abs(((c >> 16) & 255) - ((d >> 16) & 255)) > tol || Math.Abs(((c >> 8) & 255) - ((d >> 8) & 255)) > tol || Math.Abs((c & 255) - (d & 255)) > tol) n++;
        }
        return n;
    }
}
'@
}
if (-not ('PiloxThreadNames' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxThreadNames {
    [DllImport("kernel32.dll")] static extern IntPtr OpenThread(uint access, bool inherit, uint id);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern int GetThreadDescription(IntPtr h, out IntPtr desc);
    [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr p);
    public static string Name(int id) {
        IntPtr h = OpenThread(0x0800, false, (uint)id);
        if (h == IntPtr.Zero) return "";
        try {
            IntPtr d;
            if (GetThreadDescription(h, out d) < 0 || d == IntPtr.Zero) return "";
            string s = Marshal.PtrToStringUni(d);
            LocalFree(d);
            return s;
        } finally { CloseHandle(h); }
    }
}
'@
}
function Get-ThreadNames($proc) {
    $proc.Refresh()
    return @($proc.Threads | ForEach-Object { [PiloxThreadNames]::Name($_.Id) } | Where-Object { $_ })
}

$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}
function Get-ClockRect($proc) {
    # Fast path (tens of ms): the current log as one string, from this run's start line. The
    # line-by-line read below takes most of a second once the log nears its 1 MB rotation.
    try {
        $fs = [System.IO.File]::Open($script:LogPath, 'Open', 'Read', 'ReadWrite')
        try { $text = (New-Object System.IO.StreamReader($fs)).ReadToEnd() } finally { $fs.Dispose() }
        $start = $text.LastIndexOf("pilox start pid=$($proc.Id) ")
        if ($start -ge 0) {
            $all = [regex]::Matches($text.Substring($start), 'widgets: rect Clock\(0\) x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)')
            if ($all.Count -eq 0) { return $null }
            $m = $all[$all.Count - 1]
            return @{ X = [int]$m.Groups[1].Value; Y = [int]$m.Groups[2].Value; W = [int]$m.Groups[3].Value; H = [int]$m.Groups[4].Value }
        }
    } catch { }
    $hit = @(Get-PiloxLog $proc | Where-Object { $_ -match 'widgets: rect Clock\(0\) x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)' }) | Select-Object -Last 1
    if (-not $hit) { return $null }
    $null = $hit -match 'widgets: rect Clock\(0\) x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)'
    return @{ X = [int]$Matches[1]; Y = [int]$Matches[2]; W = [int]$Matches[3]; H = [int]$Matches[4] }
}
# A dark, wallpaper-like backdrop over the work area, topmost but never activated.
function New-Backdrop($area) {
    $f = New-Object System.Windows.Forms.Form
    $f.FormBorderStyle = 'None'
    $f.StartPosition = 'Manual'
    $f.ShowInTaskbar = $false
    $bmp = New-Object System.Drawing.Bitmap($area.Width, $area.Height)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $rect = New-Object System.Drawing.Rectangle(0, 0, $area.Width, $area.Height)
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect,
        [System.Drawing.Color]::FromArgb(28, 44, 68), [System.Drawing.Color]::FromArgb(96, 62, 88), 55.0)
    $g.FillRectangle($brush, $rect)
    $brush.Dispose(); $g.Dispose()
    $f.BackgroundImage = $bmp
    [PiloxScreen]::ShowTopmostNoActivate($f.Handle, $area.X, $area.Y, $area.Width, $area.Height)
    [System.Windows.Forms.Application]::DoEvents()
    return $f
}
function Save-Area($area, [string]$name) {
    $bmp = [PiloxScreen]::Capture($area.X, $area.Y, $area.Width, $area.Height)
    $path = Join-Path $script:Root "target\shots\$name.png"
    Save-Png $bmp $path
    $bmp.Dispose()
    Write-Host "saved $path"
}

$work = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
# The clock sits in the upper middle; the backdrop and the shots cover that part only, so the
# owner's screen is not hidden edge to edge.
$area = New-Object System.Drawing.Rectangle(($work.X + [int]($work.Width * 0.15)), $work.Y, [int]($work.Width * 0.7), [int]($work.Height * 0.72))
$offsetArgs = @(Get-OffsetArgs)
$onTop = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "clocks_on_top": true }'
$restore = Use-DefaultSettings
$form = $null
$source = $null
try {
    if ($Shot) {
        Set-TestSettings $onTop
        $form = New-Backdrop $area
        $p = Start-Pilox $offsetArgs
        Wait-Pumping 2500
        Save-Area $area 'clock_default'
        Stop-Pilox
        $form.Close(); $form.Dispose(); $form = $null
    }
    if ($Demo) {
        # Above windows, so the hit tests see the layer and not the backdrop under it.
        Set-TestSettings $onTop
        $form = New-Backdrop $area
        $p = Start-Pilox ($offsetArgs + @('--demo', '24', '--scenario', 'widgets'))
        $t0 = Get-Date
        function Wait-Until([double]$sec) {
            $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
            if ($ms -gt 0) { Wait-Pumping $ms }
        }
        Wait-Until 8.6
        $r0 = Get-ClockRect $p
        Wait-Until 9.6
        $r1 = Get-ClockRect $p
        if (-not $r0 -or -not $r1) { Fail 'no clock rectangle in the log' }
        else {
            Write-Host "clock rect before drag: $($r0.X),$($r0.Y) $($r0.W)x$($r0.H); after: $($r1.X),$($r1.Y)"
            if ($r1.X -le $r0.X -or $r1.Y -le $r0.Y) { Fail 'the drag did not move the clock right and down' }
            $cls = [PiloxClass]::At($r1.X + [int]($r1.W / 2), $r1.Y + [int]($r1.H / 2))
            Write-Host "edit mode: window at the clock = '$cls'"
            if ($cls -ne 'PiloxWidgetHit') { Fail "edit mode: the layer does not take the pointer (got '$cls')" }
        }
        Save-Area $area 'clock_edit'
        Wait-Until 12.7
        Save-Area $area 'clock_gold_wide_large'
        Wait-Until 13.7
        Save-Area $area 'clock_minimal'
        # The rectangle is read from the log first (the last drag committed at 15.07 s): parsing
        # a long log takes most of a second, which made the pointer samples land after the lock
        # at 15.68 s. The samples then run at their own times, and a late one is a failure.
        Wait-Until 15.15
        $r2 = Get-ClockRect $p
        Wait-Until 15.35
        if ($r2) {
            $cls = [PiloxClass]::At($r2.X + [int]($r2.W / 2), $r2.Y + [int]($r2.H / 2))
            $bx = if ($r2.X - 24 -gt $area.X) { $r2.X - 24 } else { $r2.X + $r2.W + 24 }
            $beside = [PiloxClass]::At($bx, $r2.Y + [int]($r2.H / 2))
            $late = ((Get-Date) - $t0).TotalSeconds
            Write-Host ("unlocked (sampled at {0:N2} s): window at the clock = '$cls', beside it = '$beside'" -f $late)
            if ($late -gt 15.6) { Fail ("unlocked: sampled too late ({0:N2} s, the lock is at 15.68 s)" -f $late) }
            if ($cls -ne 'PiloxWidgetHit') { Fail "unlocked: the clock does not take the pointer (got '$cls')" }
            if ($beside -like 'Pilox*') { Fail "unlocked: '$beside' takes the pointer beside the clock" }
        }
        # Locked at 15.68 s, off at 16.07 s: same rectangle (the lock does not move it).
        Wait-Until 15.9
        $r3 = $r2
        if ($r3) {
            $cls = [PiloxClass]::At($r3.X + [int]($r3.W / 2), $r3.Y + [int]($r3.H / 2))
            $late = ((Get-Date) - $t0).TotalSeconds
            Write-Host ("locked (sampled at {0:N2} s): window at the clock = '$cls'" -f $late)
            if ($late -gt 16.0) { Fail ("locked: sampled too late ({0:N2} s, the clock goes off at 16.07 s)" -f $late) }
            if ($cls -like 'Pilox*') { Fail "locked: '$cls' still takes the pointer" }
        }
        Wait-Until 16.8
        $off1 = Get-PiloxSample $p
        Wait-Until 18.6
        $on1 = Get-PiloxSample $p
        Wait-Until 20.2
        $off2 = Get-PiloxSample $p
        Wait-Until 21.7
        $on2 = Get-PiloxSample $p
        foreach ($s in @(@('off 1', $off1), @('on 1', $on1), @('off 2', $off2), @('on 2', $on2))) {
            Write-Host ("clock {0}: private={1} MB handles={2} gdi={3} user={4}" -f $s[0], $s[1].PrivateMB, $s[1].Handles, $s[1].Gdi, $s[1].User)
        }
        $dh = $on2.Handles - $on1.Handles
        $dp = [math]::Round($on2.PrivateMB - $on1.PrivateMB, 2)
        Write-Host "second off/on cycle: handles $dh, private $dp MB, gdi $($on2.Gdi - $on1.Gdi), user $($on2.User - $on1.User); layer cost (on 2 - off 2): $([math]::Round($on2.PrivateMB - $off2.PrivateMB, 2)) MB private"
        if ($dh -gt 2) { Fail "handles grew by $dh over one off/on cycle" }
        if ($dp -gt 0.5) { Fail "private bytes grew by $dp MB over one off/on cycle" }
        if ($on2.Gdi -ne $on1.Gdi -or $on2.User -ne $on1.User) { Fail 'GDI or USER objects changed over one off/on cycle' }
        if (-not $p.WaitForExit(8000)) { Fail 'the demo did not exit'; Stop-Pilox }
        $log = Get-PiloxLog $p
        foreach ($n in 0..13) {
            if (-not ($log -match "demo widgets step $n$")) { Fail "log has no 'demo widgets step $n'" }
        }
        foreach ($want in 'widgets: on', 'widgets: editing=true', 'widgets: editing=false', 'widgets: hit whole area', 'widgets: drag Commit', 'widgets: hit 1 cells', 'widgets: hit click-through', 'widgets: off') {
            if (-not ($log | Where-Object { $_ -like "*$want*" })) { Fail "log has no '$want'" }
        }
        $bad = @($log | Where-Object { $_ -match 'widgets: .*failed' })
        if ($bad.Count -gt 0) { Fail "log has $($bad.Count) widget failures: $($bad[0])" }
        $form.Close(); $form.Dispose(); $form = $null
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) {
            Write-Host 'INVALID: user input during the demo'
            & $restore
            exit 2
        }
    }
    if ($Wave) {
        Set-TestSettings $onTop
        $full = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $form = New-Backdrop $full
        $source = Start-MediaSource 40 -PauseAt 18
        $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'showcase') + (Get-TestMediaArgs))
        $t0 = Get-Date
        function Wait-Until([double]$sec) {
            $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
            if ($ms -gt 0) { Wait-Pumping $ms }
        }
        $shots = Join-Path $script:Root 'target\shots'
        # Settings (a normal window) opens at 5 s, under the topmost backdrop: lifted into the
        # topmost band for its shot (it is destroyed at 8 s; the backdrop stays as it was).
        Wait-Until 5.6
        $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id
        if ($sw -eq [IntPtr]::Zero) { Fail 'no Settings window at 5.6 s' } else { [PiloxClass]::Topmost($sw) }
        Wait-Until 7.0
        Save-Area $full 'tune_settings_size'
        Wait-Until 11.0
        Save-Area $full 'wave_playing'
        Copy-Item (Join-Path $shots 'wave_playing.png') (Join-Path $shots 'tune_stats_tint.png') -Force
        Copy-Item (Join-Path $shots 'wave_playing.png') (Join-Path $shots 'tune_mond_2x.png') -Force
        Wait-Until 12.5
        Save-Area $full 'wave_playing_b'
        $playing = Get-PiloxSample $p
        Write-Host ("playing @12.5s: working_set={0} MB private={1} MB handles={2} threads={3}" -f $playing.WorkingSetMB, $playing.PrivateMB, $playing.Handles, $playing.Threads)
        Wait-Until 16.0
        $mid = Get-PiloxSample $p
        Write-Host ("playing 12.5-16 s: cpu {0} ms (reported: capture thread, 30 Hz level writes, stats card until 14 s)" -f [math]::Round($mid.CpuMs - $playing.CpuMs, 1))
        $viz = @(Get-ThreadNames $p | Where-Object { $_ -eq 'pilox-visualizer' }).Count
        Write-Host "playing @16s (stats unpinned): pilox-visualizer threads = $viz"
        if ($viz -ne 1) { Fail "expected one pilox-visualizer thread while playing, found $viz" }
        Wait-Until 22.0
        Save-Area $full 'wave_paused'
        $a = Get-PiloxSample $p
        Wait-Until 27.0
        $b = Get-PiloxSample $p
        $cpu = [math]::Round($b.CpuMs - $a.CpuMs, 1)
        Write-Host ("paused 22-27 s: cpu {0} ms, working_set={1} MB private={2} MB threads={3}" -f $cpu, $b.WorkingSetMB, $b.PrivateMB, $b.Threads)
        if ($cpu -gt 0) { Fail "CPU $cpu ms while paused" }
        $viz = @(Get-ThreadNames $p | Where-Object { $_ -eq 'pilox-visualizer' }).Count
        Write-Host "paused @27s: pilox-visualizer threads = $viz"
        if ($viz -ne 0) { Fail 'the capture thread is still alive after the pause' }
        Stop-MediaSource $source; $source = $null
        if (-not $p.WaitForExit(10000)) { Fail 'the demo did not exit'; Stop-Pilox }
        $form.Close(); $form.Dispose(); $form = $null
        $log = Get-PiloxLog $p
        foreach ($want in 'widgets: showcase pinned', 'visualizer: on', 'visualizer: capture started', 'widgets: showcase clock scale=Some(2.0)', 'settings: size drag done', 'widgets: showcase stats unpinned', 'visualizer: capture stopped', 'visualizer: off') {

            $hit = @($log | Where-Object { $_ -like "*$want*" })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail "error lines in the log" }
    }
    if ($Spacing) {
        $json = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "clocks_on_top": true, "clocks": [ {}, { "enabled": false }, { "enabled": false }, { "enabled": false } ] }'
        Set-TestSettings $json
        $full = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $form = New-Backdrop $full
        $p = Start-Pilox ($offsetArgs + @('--demo', '12', '--scenario', 'spacing'))
        $t0 = Get-Date
        function Wait-Until([double]$sec) {
            $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
            if ($ms -gt 0) { Wait-Pumping $ms }
        }
        # Settings (a normal window) opens under the topmost backdrop: lifted for its shots.
        Wait-Until 3.8
        $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id
        if ($sw -eq [IntPtr]::Zero) { Fail 'no Settings window at 3.8 s' } else { [PiloxClass]::Topmost($sw) }
        Wait-Until 5.0
        Save-Area $full 'spacing_settings_top'
        Wait-Until 7.0
        Save-Area $full 'spacing_settings_bottom'
        Wait-Until 9.5
        Save-Area $full 'spacing_mond_14px_50pct'
        $idle = Get-PiloxSample $p
        Write-Host ("after the edits @9.5s: working_set={0} MB private={1} MB" -f $idle.WorkingSetMB, $idle.PrivateMB)
        if (-not $p.WaitForExit(8000)) { Fail 'the demo did not exit'; Stop-Pilox }
        $form.Close(); $form.Dispose(); $form = $null
        $log = Get-PiloxLog $p
        foreach ($want in 'settings: letter spacing drag done', 'settings: line spacing drag done', 'widgets: spacing letter=Some(14.0) line=Some(0.5)', 'settings: detail scroll') {
            $hit = @($log | Where-Object { $_ -like "*$want*" })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[-1])" }
        }
        $r = Get-ClockRect $p
        if ($r) { Write-Host "clock rect after the edits: $($r.X),$($r.Y) $($r.W)x$($r.H) (work area $($full.Width)x$($full.Height))" }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail "error lines in the log" }
    }
    if ($Desktop) {
        $p = Start-Pilox $offsetArgs
        Wait-Pumping 2500
        $shell = New-Object -ComObject Shell.Application
        function Test-Order([string]$step, [bool]$wantTop, [bool]$strict = $true) {
            $o = [PiloxZ]::Order([uint32]$p.Id).Split(' ') | ForEach-Object { [int]$_ }
            $surface, $hit, $layer, $host_, $top, $next = $o
            Write-Host ("{0}: z surface={1} hit={2} layer={3} host={4} layer topmost={5} host directly below={6}" -f $step, $surface, $hit, $layer, $host_, $top, $next)
            if ($layer -lt 0 -or $host_ -lt 0) { Fail "${step}: layer or desktop host missing"; return }
            if ($layer -ge $host_) { Fail "${step}: the layer is under the desktop host" }
            if ($hit -ge 0 -and $hit -ne $layer - 1) { Fail "${step}: the hit window is not directly above the layer" }
            if ($surface -ge 0 -and $surface -ge $layer) { Fail "${step}: the layer covers the island" }
            if ($top -ne [int]$wantTop) { Fail "${step}: layer topmost=$top, want $([int]$wantTop)" }
            if ($wantTop) { return }
            $covered = [PiloxZ]::Between([uint32]$p.Id)
            if ($covered) { Write-Host "${step}: shown windows between the layer and the host: '$covered'" }
            if ($strict -and $next -ne 1) { Fail "${step}: the layer is not directly above the desktop host" }
        }
        Test-Order 'start' $false
        $script:desktopShown = $true
        $shell.ToggleDesktop()
        Wait-Pumping 1500
        Test-Order 'show desktop' $true
        [PiloxZ]::RaiseHost()
        Wait-Pumping 800
        Test-Order 'host raised' $true
        [PiloxZ]::Refresh()
        Wait-Pumping 1500
        Test-Order 'refresh' $true
        $shell.ToggleDesktop()
        $script:desktopShown = $false
        Wait-Pumping 1500
        # Explorer drops its desktop window to the bottom only after it restored the windows
        # (no event), so the layer may sit over a desktop-level window (Rainmeter) until the
        # next foreground change, which re-stacks it: one is made with a window of this script.
        Test-Order 'desktop back' $false $false
        $fg = New-Object System.Windows.Forms.Form
        $fg.FormBorderStyle = 'None'; $fg.StartPosition = 'Manual'; $fg.ShowInTaskbar = $false
        $fg.Bounds = New-Object System.Drawing.Rectangle(($work.X + 8), ($work.Bottom - 40), 32, 32)
        $fg.Show(); $fg.Activate()
        Wait-Pumping 600
        $fg.Close(); $fg.Dispose()
        Wait-Pumping 600
        Test-Order 'next foreground' $false
        $log = Get-PiloxLog $p
        foreach ($want in 'widgets: layer over the desktop', 'widgets: layer above the desktop host') {
            if (-not ($log -match [regex]::Escape($want))) { Fail "log has no '$want'" }
        }
        Stop-Pilox
    }
    if ($Pins) {

        # A test picture for the photo frame (never the owner's Pictures folder).
        $dir = Join-Path $script:Root 'target\widgets'
        New-Item -ItemType Directory -Force $dir | Out-Null
        $photo = Join-Path $dir 'photo.png'
        $bmp = New-Object System.Drawing.Bitmap 640, 480
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $rect = New-Object System.Drawing.Rectangle 0, 0, 640, 480
        $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect, [System.Drawing.Color]::FromArgb(240, 120, 60), [System.Drawing.Color]::FromArgb(40, 70, 160), 35.0)
        $g.FillRectangle($brush, $rect)
        $g.FillEllipse([System.Drawing.Brushes]::White, 250, 170, 140, 140)
        $brush.Dispose(); $g.Dispose(); $bmp.Save($photo, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
        $json = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "clocks_on_top": true, "photo": "' + ($photo -replace '\\', '\\') + '" }'
        Set-TestSettings $json
        $full = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $p = Start-Pilox ($offsetArgs + @('--demo', '40', '--scenario', 'pins'))
        $t0 = Get-Date
        function Wait-Until([double]$sec) {
            $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
            if ($ms -gt 0) { Wait-Pumping $ms }
        }
        Wait-Until 8.8
        $base = Get-PiloxSample $p
        Write-Host ("before pinning (clocks off) @8.8s: working_set={0} MB private={1} MB handles={2}" -f $base.WorkingSetMB, $base.PrivateMB, $base.Handles)
        # A wallpaper-like backdrop under the layer for the shots (shown before the pins, so the
        # layer, kept above windows for this run, is placed over it; up 8.9-16.5 s).
        $form = New-Backdrop $full
        Wait-Until 14.0
        $pinned = Get-PiloxSample $p
        $sockets = @(Get-NetTCPConnection -OwningProcess $p.Id -ErrorAction SilentlyContinue).Count + @(Get-NetUDPEndpoint -OwningProcess $p.Id -ErrorAction SilentlyContinue).Count
        Write-Host ("all eleven pinned @14s: working_set={0} MB private={1} MB handles={2} threads={3} sockets={4}" -f $pinned.WorkingSetMB, $pinned.PrivateMB, $pinned.Handles, $pinned.Threads, $sockets)
        if ($pinned.WorkingSetMB -gt 55) { Fail "G5 working set with all widgets pinned $($pinned.WorkingSetMB) MB > 55 MB" }
        if ($sockets -gt 0) { Fail "$sockets sockets with weather off" }
        Save-Area $full 'widgets_all'
        Wait-Until 16.5
        Save-Area $full 'widgets_edit'
        $form.Close(); $form.Dispose(); $form = $null
        # Both samples follow a working-set trim (the clock layer going at 8 s, the last widget at
        # 20 s), so they compare like with like.
        Wait-Until 23.0
        $after = Get-PiloxSample $p
        $dw = [math]::Round($after.WorkingSetMB - $base.WorkingSetMB, 2)
        $dp = [math]::Round($after.PrivateMB - $base.PrivateMB, 2)
        Write-Host ("all unpinned +3s @23s: working_set={0} MB ({1}) private={2} MB ({3}) handles={4}" -f $after.WorkingSetMB, $dw, $after.PrivateMB, $dp, $after.Handles)
        Wait-Until 31.0
        $late = Get-PiloxSample $p
        Write-Host ("all unpinned +11s @31s (reported): working_set={0} MB private={1} MB handles={2}" -f $late.WorkingSetMB, $late.PrivateMB, $late.Handles)
        if ($dw -gt 2) { Fail "G5 working set $dw MB above the sample before pinning (> 2 MB)" }
        if ($dp -gt 2) { Fail "G5 private bytes $dp MB above the sample before pinning (> 2 MB)" }
        if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit'; Stop-Pilox }
        $log = Get-PiloxLog $p
        foreach ($want in 'widgets: pinned 11', 'telemetry: sampler started', 'photo: shown', 'focus: Start(', 'widgets: editing=true', 'widgets: editing=false', 'widgets: all unpinned, layer=false', 'photo: released', 'telemetry: sampler joined', 'widgets: off') {
            $hit = @($log | Where-Object { $_ -like "*$want*" })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail "error lines in the log" }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) {
            Write-Host 'INVALID: user input during the demo'
            & $restore
            exit 2
        }
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    }
    if ($Bento) {
        $dir = Join-Path $script:Root 'target\widgets'
        New-Item -ItemType Directory -Force $dir | Out-Null
        $photo = Join-Path $dir 'photo.png'
        $bmp = New-Object System.Drawing.Bitmap 640, 640
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $rect = New-Object System.Drawing.Rectangle 0, 0, 640, 640
        $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect, [System.Drawing.Color]::FromArgb(250, 150, 70), [System.Drawing.Color]::FromArgb(60, 40, 140), 60.0)
        $g.FillRectangle($brush, $rect)
        $g.FillEllipse([System.Drawing.Brushes]::White, 250, 200, 140, 140)
        $brush.Dispose(); $g.Dispose(); $bmp.Save($photo, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
        # The slideshow's next picture by name: photo2.png (teal, a white square).
        $bmp = New-Object System.Drawing.Bitmap 640, 640
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush($rect, [System.Drawing.Color]::FromArgb(40, 170, 160), [System.Drawing.Color]::FromArgb(20, 40, 90), 120.0)
        $g.FillRectangle($brush, $rect)
        $g.FillRectangle([System.Drawing.Brushes]::White, 250, 250, 140, 140)
        $brush.Dispose(); $g.Dispose(); $bmp.Save((Join-Path $dir 'photo2.png'), [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
        $json = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "clocks_on_top": true, "photo": "' + ($photo -replace '\\', '\\') + '" }'
        Set-TestSettings $json
        $full = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $form = New-Backdrop $full
        $source = Start-MediaSource 60
        Start-Sleep -Seconds 2
        $p = Start-Pilox ($offsetArgs + @('--demo', '115', '--scenario', 'bento') + (Get-TestMediaArgs))
        $t0 = Get-Date
        function Wait-Until([double]$sec) {
            $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds)
            if ($ms -gt 0) { Wait-Pumping $ms }
        }
        Wait-Until 4.2
        Save-Area $full 'bento_stack'
        Wait-Until 7.0
        Save-Area $full 'bento_timer_running'
        Wait-Until 11.0
        Save-Area $full 'bento_sheet_media'
        $sheet = @(Get-PiloxLog $p | Where-Object { $_ -match 'bento: sheet rect x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)' }) | Select-Object -Last 1
        if ($sheet -and ($sheet -match 'x=(-?\d+) y=(-?\d+) w=(\d+) h=(\d+)')) {
            $cls = [PiloxClass]::At([int]$Matches[1] + [int]([int]$Matches[3] / 2), [int]$Matches[2] + [int]([int]$Matches[4] / 2))
            Write-Host "media sheet: window at its centre = '$cls'"
            if ($cls -ne 'PiloxWidgetHit') { Fail "the open sheet does not take the pointer (got '$cls')" }
        } else { Fail 'no sheet rect in the log' }
        Wait-Until 22.8
        Save-Area $full 'bento_sheet_reminders'
        Wait-Until 28.4
        Save-Area $full 'bento_stack_reminders'
        Wait-Until 30.4
        Save-Area $full 'bento_clock_dark'
        Wait-Until 33.4
        Save-Area $full 'bento_clock_white'
        # A second shot of each clock: its seconds (bar, count, lime dot) moved on DWM alone.
        Wait-Until 34.6
        Save-Area $full 'bento_clock_white_later'
        Wait-Until 36.5
        Save-Area $full 'bento_clock_clear'
        Wait-Until 37.8
        Save-Area $full 'bento_clock_clear_later'
        Wait-Until 39.0
        Save-Area $full 'bento_timer_paused'
        Wait-Until 40.3
        Save-Area $full 'bento_battery_charging'
        Wait-Until 41.8
        Save-Area $full 'bento_battery_low'
        Wait-Until 43.3
        Save-Area $full 'bento_battery_dark'
        Wait-Until 45.1
        Save-Area $full 'bento_timer_idle'
        Wait-Until 46.3
        Save-Area $full 'bento_timer_typing'
        Wait-Until 47.6
        Save-Area $full 'bento_timer_typed'
        Wait-Until 48.8
        Save-Area $full 'bento_timer_done'
        Wait-Until 50.1
        Save-Area $full 'bento_timer_break'
        Wait-Until 51.4
        Save-Area $full 'bento_world'
        Wait-Until 52.7
        Save-Area $full 'bento_world_white'
        Wait-Until 54.0
        Save-Area $full 'bento_world_empty'
        Wait-Until 55.3
        Save-Area $full 'bento_world_added'
        Wait-Until 56.6
        Save-Area $full 'bento_photo'
        Wait-Until 57.9
        Save-Area $full 'bento_photo_plain'
        Wait-Until 59.4
        Save-Area $full 'bento_photo_missing'
        Wait-Until 60.6
        Save-Area $full 'bento_photo_empty'
        Wait-Until 61.9
        Save-Area $full 'bento_weather'
        Wait-Until 63.2
        Save-Area $full 'bento_weather_white'
        Wait-Until 64.5
        Save-Area $full 'bento_weather_loading'
        Wait-Until 65.8
        Save-Area $full 'bento_weather_offline'
        Wait-Until 67.1
        Save-Area $full 'bento_weather_retry'
        Wait-Until 68.4
        Save-Area $full 'bento_stats'
        Wait-Until 69.7
        Save-Area $full 'bento_stats_peak'
        Wait-Until 71.0
        Save-Area $full 'bento_stats_white'
        Wait-Until 72.2
        Save-Area $full 'bento_stats_gpu'
        Wait-Until 73.5
        Save-Area $full 'bento_stats_ram'
        Wait-Until 74.8
        Save-Area $full 'bento_stats_net'
        Wait-Until 76.2
        Save-Area $full 'bento_photo_back'
        Wait-Until 77.5
        Save-Area $full 'bento_photo_next'
        # Settings (a normal window) opens under the topmost backdrop: lifted for its shots.
        Wait-Until 78.5
        $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id
        if ($sw -eq [IntPtr]::Zero) { Fail 'no Settings window at 78.5 s' } else { [PiloxClass]::Topmost($sw) }
        Wait-Until 79.0
        Save-Area $full 'bento_settings_photo'
        Wait-Until 80.5
        Save-Area $full 'bento_settings_stats'
        Wait-Until 83.0
        Save-Area $full 'bento_audio_live'
        Wait-Until 84.3
        Save-Area $full 'bento_audio_muted'
        Wait-Until 85.6
        Save-Area $full 'bento_audio_silent'
        Wait-Until 86.9
        Save-Area $full 'bento_audio_white'
        Wait-Until 88.2
        Save-Area $full 'bento_audio_blush'
        Wait-Until 89.5
        Save-Area $full 'bento_calendar'
        Wait-Until 90.8
        Save-Area $full 'bento_calendar_obsidian'
        Wait-Until 92.1
        Save-Area $full 'bento_calendar_white'
        Wait-Until 93.4
        Save-Area $full 'bento_calendar_empty'
        Wait-Until 95.1
        Save-Area $full 'bento_reminders'
        Wait-Until 96.5
        Save-Area $full 'bento_reminders_white'
        Wait-Until 97.9
        Save-Area $full 'bento_reminders_empty'
        Wait-Until 99.6
        Save-Area $full 'bento_reminders_sheet'
        Wait-Until 102.0
        Save-Area $full 'bento_media_playing'
        Wait-Until 103.4
        Save-Area $full 'bento_media_paused'
        Wait-Until 104.8
        Save-Area $full 'bento_media_idle'
        Wait-Until 106.2
        Save-Area $full 'bento_media_white'
        Wait-Until 108.0
        Save-Area $full 'bento_media_sheet'
        if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit'; Stop-Pilox }
        Stop-MediaSource $source; $source = $null
        $form.Close(); $form.Dispose(); $form = $null
        $log = Get-PiloxLog $p
        foreach ($n in @(1..15) + @(19..68)) {
            if (-not ($log -match "demo bento step $n$")) { Fail "log has no 'demo bento step $n'" }
        }
        foreach ($want in 'bento: pinned 11', 'focus: Start(25)', 'bento: sheet Media open', 'audio: ', 'bento: sheet Back', 'bento: sheet Media closed', 'bento: sheet Reminders open', 'bento: untimed item added', 'bento: reminder added', 'bento: reminder row 0 done', 'bento: escape', 'bento: demo battery 84% ac=true', 'bento: demo battery 12% ac=false', 'bento: demo battery 64% ac=false', 'bento: sheet Reminders closed', 'bento: sheet released', 'text: field closed', 'focus: Pause changed=true', 'TimerNext', 'TimerType', 'bento: timer length Some(45) (commit=true)', 'bento: demo session at its end', 'focus: complete break=false', 'focus: StartBreak changed=true', 'bento: world zones 3', 'bento: world zones 0', 'WorldAdd', 'bento: world picker', 'widgets: ZoneAdd(0)', 'bento: world zones 1', 'bento: photo Shown { date: Some(', 'photo: badge=false', 'photo: badge=true', 'photo: Empty { unavailable: true }', 'photo: Empty { unavailable: false }', 'bento: weather Live 30', 'days=6', 'weather: fahrenheit=true', 'bento: weather Live 85', 'weather: fahrenheit=false', 'bento: weather loading', 'bento: weather offline (retry)', 'WeatherRetry', 'weather: retry', 'bento: weather off (set a place)', 'bento: stats view=Cpu peak=None', 'bento: stats view=Cpu peak=Some("CPU peak")', 'StatsNext', 'stats: view Gpu', 'bento: stats view=Gpu', 'stats: view Ram', 'bento: stats view=Ram', 'stats: view Net', 'bento: stats view=Net', 'widgets: PhotoEvery(1)', 'photo: every 5 min', 'PhotoNext', 'photo: next', 'photo: stepped', 'photo: every 0 min', 'visualizer: demo Live', 'Visualizer) Mute', 'visualizer: mute=true (demo)', 'visualizer: demo Silent', 'bento: calendar Blush footer', '5 EVENTS', 'NEXT ', 'bento: calendar Dark footer', 'bento: calendar White footer', 'NO EVENTS', 'bento: reminders Dark 3/7 rows=3', 'bento: reminders White 3/7 rows=3', 'bento: reminders Dark 4/4', 'bento: reminders sheet first row 1', 'bento: demo volume 0.3', 'media: intent play/pause (demo)', 'bento: media Dark Playing band=lyric', 'bento: media Dark Paused', 'bento: media Dark Idle', 'OpenPlayer', 'bento: open player (demo)', 'bento: media White Playing band=lyric', 'focus: End') {
            $hit = @($log | Where-Object { $_ -like "*$want*" })
            if ($hit.Count -eq 0) { Fail "log has no '$want'" } else { Write-Host "log: $($hit[0])" }
        }
        $bad = @($log | Where-Object { $_ -match 'failed|panic' })
        if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail "error lines in the log" }
        if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) {
            Write-Host 'INVALID: user input during the demo'
            & $restore
            exit 2
        }
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    }
}
finally {
    if ($script:desktopShown) { (New-Object -ComObject Shell.Application).ToggleDesktop() }
    if ($source) { Stop-MediaSource $source }
    Stop-Pilox
    if ($form) { $form.Close(); $form.Dispose() }
    & $restore
}
if ($fail) { Write-Host 'widgets: FAIL'; exit 1 }
Write-Host 'widgets: PASS'
exit 0

# What users of 1.0.0 found with the dock on (2026-12-30), replayed by --demo --scenario dockpanels:
# 1. A desktop clock stayed above every window that Pilox itself brought to the front from the
#    desktop (a click on the dock, Settings).
# 2. The hidden icons, asked for while Start is open, brought the whole Windows taskbar.
# 3. A second click on quick settings, or on the clock, left its panel open.
# Show desktop is Shell.Application's ToggleDesktop (as Win+D); no input is injected. About 26 s. The dock comes at 7 s, after the late start
# (5.5 s) has applied the saved setting.
# Exit 1 on a failed gate, 2 when the run did not measure what it should (another window kept the
# front, or the owner used Pilox).
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')

if (-not ('PiloxPanels' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class PiloxPanels {
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string c, string n);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string c, string n);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern IntPtr GetTopWindow(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint c);
    [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr h, int i);
    static string Cls(IntPtr h) { var s = new StringBuilder(64); GetClassNameW(h, s, 64); return s.ToString(); }
    // "class program" of the window in front.
    public static string Front() {
        IntPtr h = GetForegroundWindow(); uint p; GetWindowThreadProcessId(h, out p);
        string n = "?"; try { n = System.Diagnostics.Process.GetProcessById((int)p).ProcessName; } catch (Exception) { }
        return Cls(h) + " " + n;
    }
    public static bool BarShown() { return IsWindowVisible(FindWindowW("Shell_TrayWnd", null)); }
    public static void ShowBar() { ShowWindow(FindWindowW("Shell_TrayWnd", null), 8); }
    public static bool Popup() { IntPtr h = IntPtr.Zero; for (int i = 0; i < 8; i++) { h = FindWindowExW(IntPtr.Zero, h, "TopLevelWindowForOverflowXamlIsland", null); if (h == IntPtr.Zero) return false; if (IsWindowVisible(h)) return true; } return false; }
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int n);
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    // Whether quick settings, or the notifications, show (with the focus or without).
    public static bool Panel(bool quick) { return Find(quick) != IntPtr.Zero; }
    public static void ClosePanels() { foreach (bool q in new[] { true, false }) { IntPtr h = Find(q); if (h != IntPtr.Zero) PostMessageW(h, 0x10, IntPtr.Zero, IntPtr.Zero); } }
    static IntPtr Find(bool quick) {
        IntPtr h = IntPtr.Zero;
        while ((h = FindWindowExW(IntPtr.Zero, h, quick ? "ControlCenterWindow" : "Windows.UI.Core.CoreWindow", null)) != IntPtr.Zero) {
            int cloaked; DwmGetWindowAttribute(h, 14, out cloaked, 4);
            if (!IsWindowVisible(h) || cloaked != 0) continue;
            if (quick) return h;
            uint p; GetWindowThreadProcessId(h, out p); RECT r; GetWindowRect(h, out r);
            try { if (System.Diagnostics.Process.GetProcessById((int)p).ProcessName == "ShellExperienceHost" && r.Bottom - r.Top > 600) return h; } catch (Exception) { }
        }
        return IntPtr.Zero;
    }
    public static IntPtr Host() {
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2)) { string c = Cls(h); if ((c == "Progman" || c == "WorkerW") && FindWindowExW(h, IntPtr.Zero, "SHELLDLL_DefView", null) != IntPtr.Zero) return h; }
        return IntPtr.Zero;
    }
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    // Whether the widget layer of `pid` is over `window`; -1 when one of them is missing.
    public static int Over(uint pid, IntPtr window) {
        int i = 0, layer = -1, at = -1;
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2), i++) {
            if (h == window) at = i;
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && IsWindowVisible(h) && Cls(h) == "PiloxWidgets") layer = i;
        }
        return layer < 0 || at < 0 ? -1 : layer < at ? 1 : 0;
    }
    public static bool LayerTopmost(uint pid) {
        for (IntPtr h = GetTopWindow(IntPtr.Zero); h != IntPtr.Zero; h = GetWindow(h, 2)) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && Cls(h) == "PiloxWidgets") return (GetWindowLongW(h, -20) & 8) != 0;
        }
        return false;
    }
}
'@
}

$fail = $false
$invalid = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
if ([PiloxPanels]::Panel($true) -or [PiloxPanels]::Panel($false)) { Write-Host 'dockpanels: INVALID (quick settings or the notifications are open already)'; exit 2 }
if (-not [PiloxPanels]::BarShown()) { Write-Host 'the Windows taskbar is hidden already (is Pilox running?)'; exit 1 }
$dataDir = Join-Path $script:Root 'target\dockpanelsdata'
Remove-Item -Recurse -Force $dataDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dataDir | Out-Null
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off", "taskbar_notch": false, "clocks": [ {} ] }'
[PiloxNative]::PerMonitorAware()
$shell = New-Object -ComObject Shell.Application
$desktopShown = $false
$form = $null
try {
    $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '25', '--scenario', 'dockpanels', '--data-dir', $dataDir))
    $t0 = Get-Date
    function Wait-Until([double]$sec) { $ms = [int](($t0.AddSeconds($sec) - (Get-Date)).TotalMilliseconds); if ($ms -gt 0) { Wait-Pumping $ms } }
    function Test-Under([string]$step, [IntPtr]$window) {
        $o = [PiloxPanels]::Over([uint32]$p.Id, $window); $top = [PiloxPanels]::LayerTopmost([uint32]$p.Id)
        Write-Host "${step}: front '$([PiloxPanels]::Front())', clock over the window $o, clock topmost $top, minimised $([PiloxPanels]::IsIconic($window))"
        if ([PiloxPanels]::IsIconic($window)) { Write-Host "INVALID: ${step}: the window is minimised"; $script:invalid = $true; return }
        if ($o -lt 0) { Fail "${step}: the clock's layer or the window is missing" }
        elseif ($o -eq 1) { Fail "${step}: the clock is over the window" }
    }
    # The dock's last app: a window of this script, on the dock before anything is clicked.
    Wait-Until 7.6
    $form = New-Object System.Windows.Forms.Form
    $form.StartPosition = 'Manual'; $form.Bounds = New-Object System.Drawing.Rectangle 200, 60, 900, 500; $form.Text = 'Pilox test'
    $form.Show(); [PiloxFront]::To($form.Handle)

    Wait-Until 9.8
    Write-Host "Start (9.8 s): front '$([PiloxPanels]::Front())'"
    if ([PiloxPanels]::Front() -notmatch 'CoreWindow (SearchHost|StartMenuExperienceHost|SearchApp)$') { Write-Host 'INVALID: Start did not open'; $invalid = $true }
    Wait-Until 11.4
    Write-Host "hidden icons with Start open (11.4 s): popup $([PiloxPanels]::Popup()), Windows taskbar shown $([PiloxPanels]::BarShown())"
    if ([PiloxPanels]::BarShown()) { Fail 'the whole Windows taskbar came for the hidden icons' }
    if (-not [PiloxPanels]::Popup()) { Fail 'the hidden icons did not open while Start was open' }
    Wait-Until 12.6
    Write-Host "clicked again (12.6 s): popup $([PiloxPanels]::Popup()), Windows taskbar shown $([PiloxPanels]::BarShown())"
    if ([PiloxPanels]::Popup()) { Fail 'the hidden icons stayed after the second click' }
    if ([PiloxPanels]::BarShown()) { Fail 'the Windows taskbar shows after the second click' }

    foreach ($c in @(13.8, 14.9, $true, 'quick settings'), @(16.2, 17.3, $false, 'notifications')) {
        Wait-Until $c[0]; $open = [PiloxPanels]::Panel($c[2])
        Wait-Until $c[1]; $after = [PiloxPanels]::Panel($c[2])
        Write-Host "$($c[3]): shown after the first click $open, after the second $after"
        if (-not $open) { Fail "$($c[3]) did not open" }
        elseif ($after) { Fail "$($c[3]) stayed open after the second click" }
    }

    # What stayed open is gone before the clock is looked at.
    [PiloxPanels]::ClosePanels()

    # From the desktop: the clock is above everything then, and has to go back under a window.
    function Show-Desktop([string]$step, [double]$until) {
        $script:desktopShown = $true; $shell.ToggleDesktop()
        $w = (Get-Date).AddMilliseconds(800)
        while ([PiloxPanels]::Front() -notmatch '^(Progman|WorkerW) ' -and (Get-Date) -lt $w) { Wait-Pumping 40 }
        # The shell may take it for "put the windows back", after a run that ended in between.
        if ([PiloxPanels]::Front() -notmatch '^(Progman|WorkerW) ') { $shell.ToggleDesktop() }
        Wait-Until $until
        $top = [PiloxPanels]::LayerTopmost([uint32]$p.Id)
        Write-Host "show desktop, ${step}: front '$([PiloxPanels]::Front())', clock topmost $top"
        if ([PiloxPanels]::Front() -notmatch '^(Progman|WorkerW) ') { Write-Host 'INVALID: the desktop did not come to the front'; $script:invalid = $true }
        elseif (-not $top) { Fail "the clock is not over the bare desktop (${step})" }
    }
    Wait-Until 17.4
    Show-Desktop 'before the dock' 18.8
    Wait-Until 20
    $script:desktopShown = $false
    if (-not [PiloxFront]::Is($form.Handle)) { Write-Host 'INVALID: the click on the dock did not bring the test window'; $invalid = $true }
    Test-Under 'an app from the dock (20 s)' $form.Handle
    # What a click on the wallpaper beside the window does.
    [PiloxFront]::To([PiloxPanels]::Host()); Wait-Until 21.2
    Test-Under 'the wallpaper clicked beside a window (21.2 s)' $form.Handle
    [PiloxFront]::To($form.Handle); Wait-Until 21.5
    Show-Desktop 'before Settings' 22.8
    Wait-Until 23.3
    # Without a click Windows keeps the desktop in front: the focus a click gives comes from here.
    $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id; [PiloxFront]::To($sw)
    Wait-Until 23.8
    $script:desktopShown = $false
    Test-Under 'Settings (23.8 s)' $sw
    if (-not $p.WaitForExit(12000)) { Fail 'the demo did not exit' }
}
finally {
    [PiloxPanels]::ClosePanels()
    if ($form) { $form.Close(); $form.Dispose() }
    if ($desktopShown) { $shell.ToggleDesktop() }
    $log = @(Read-PiloxLogLines | Select-String "pilox start pid=$($p.Id) " -Context 0, 400 | Select-Object -Last 1 | ForEach-Object { $_.Context.PostContext })
    $log | Where-Object { $_ -match 'taskbar: (tray|Quick|Notif|dock|app)|tray:|widgets: layer|input: |failed|panic' } | ForEach-Object { Write-Host "log: $_" }
    if (@($log | Where-Object { $_ -match 'input: ' }).Count) { Write-Host 'INVALID: the owner used Pilox during the run'; $invalid = $true }
    if (@($log | Where-Object { $_ -match 'failed|panic' }).Count) { Fail 'error lines in the log' }
    Stop-Pilox
    $end = (Get-Date).AddSeconds(3)
    while (-not [PiloxPanels]::BarShown() -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 50 }
    if (-not [PiloxPanels]::BarShown()) { Fail 'the Windows taskbar was left hidden; showing it'; [PiloxPanels]::ShowBar() }
    Remove-Item -Recurse -Force $dataDir -ErrorAction SilentlyContinue
    & $restore
}
if ($fail) { Write-Host 'dockpanels: FAIL'; exit 1 }
if ($invalid) { Write-Host 'dockpanels: INVALID'; exit 2 }
Write-Host 'dockpanels: PASS'
exit 0

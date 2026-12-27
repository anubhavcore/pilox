# Pilox's own taskbar: while the dock is on, the Windows taskbar is hidden and on auto-hide and the
# work area is the whole monitor, so a maximised window fills it and the dock steps aside (run 5);
# the owner's state, the taskbar itself and the work area come back exactly: on disable, on exit, right after a forced kill (the guard process), and at
# the next start when the guard was killed too. An explorer restart is played with its message
# (TaskbarCreated) after taking away what a restart takes. Approved by the
# owner on 2026-11-18 (auto-hide) and 2026-12-23 (hiding it completely).
# The state is read with SHAppBarMessage(ABM_GETSTATE) before anything and after every step. A
# final state that differs from the first is a failure, and this script then puts the first
# state back itself, so the owner is never left without a taskbar.
# The restore file lives in its own test folder (target\taskbardata), so Start-Pilox's test
# data cleanup cannot remove it between the kill and the restart. Exit 1 on a failed gate.
# -Shots saves target\shots\dock*.png; -Glass runs with the real glass (a still frame of it).
# -Menu only takes pictures of the name label and the menu (about 12 s, no gates).
param([switch]$Shots, [switch]$Glass, [switch]$Menu)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')

if (-not ('PiloxAppBar' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxAppBar {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct APPBARDATA { public int cbSize; public IntPtr hWnd; public uint uCallbackMessage; public uint uEdge; public RECT rc; public IntPtr lParam; }
    [DllImport("shell32.dll")] static extern UIntPtr SHAppBarMessage(uint msg, ref APPBARDATA d);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string cls, string name);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern int GetWindowRgnBox(IntPtr h, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowExW(IntPtr p, IntPtr after, string cls, string name);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    // Where the open popup with the hidden tray icons is, or "".
    public static string Popup() { IntPtr h = IntPtr.Zero; for (int i = 0; i < 8; i++) { h = FindWindowExW(IntPtr.Zero, h, "TopLevelWindowForOverflowXamlIsland", null); if (h == IntPtr.Zero) return ""; if (IsWindowVisible(h)) { RECT r; GetWindowRect(h, out r); return r.Left + "," + r.Top + "," + r.Right + "," + r.Bottom; } } return ""; }
    public static int RegionHeight(IntPtr h) { RECT r; return GetWindowRgnBox(h, out r) == 0 ? 0 : r.Bottom - r.Top; }
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint a, uint b, out RECT r, uint f);
    // What an explorer restart takes away, and whether it is there: the bar's place on the edge, the tray icon.
    public static void RemoveAppBar(IntPtr h) { var d = new APPBARDATA(); d.cbSize = Marshal.SizeOf(typeof(APPBARDATA)); d.hWnd = h; SHAppBarMessage(1, ref d); }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct NID { public int cbSize; public IntPtr hWnd; public uint uID, uFlags, uCallbackMessage; public IntPtr hIcon; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string szTip; public uint dwState, dwStateMask; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string szInfo; public uint uVersion; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string szInfoTitle; public uint dwInfoFlags; public Guid guidItem; public IntPtr hBalloonIcon; }
    [StructLayout(LayoutKind.Sequential)] struct NII { public int cbSize; public IntPtr hWnd; public uint uID; public Guid guidItem; }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern bool Shell_NotifyIconW(uint msg, ref NID d);
    [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref NII id, out RECT r);
    public static bool RemoveIcon(IntPtr h) { var d = new NID(); d.cbSize = Marshal.SizeOf(typeof(NID)); d.hWnd = h; d.uID = 1; return Shell_NotifyIconW(2, ref d); }
    public static bool IconThere(IntPtr h) { var i = new NII(); i.cbSize = Marshal.SizeOf(typeof(NII)); i.hWnd = h; i.uID = 1; RECT r; return Shell_NotifyIconGetRect(ref i, out r) == 0; }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern uint RegisterWindowMessageW(string name);
    public static bool BarShown() { return IsWindowVisible(FindWindowW("Shell_TrayWnd", null)); }
    public static void ShowBar() { ShowWindow(FindWindowW("Shell_TrayWnd", null), 8); }
    public static string WorkArea() { RECT r; SystemParametersInfoW(0x30, 0, out r, 0); return r.Left + "," + r.Top + "," + r.Right + "," + r.Bottom; }
    static APPBARDATA Data() { var d = new APPBARDATA(); d.cbSize = Marshal.SizeOf(typeof(APPBARDATA)); d.hWnd = FindWindowW("Shell_TrayWnd", null); return d; }
    public static uint Get() { var d = Data(); return (uint)SHAppBarMessage(4, ref d); }
    public static void Set(uint state) { var d = Data(); d.lParam = new IntPtr(state); SHAppBarMessage(10, ref d); }
}
'@
}

$fail = $false
$invalid = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}
function Show-State([string]$when) {
    $s = [PiloxAppBar]::Get()
    Write-Host ("taskbar state {0}: {1} (auto-hide {2}), shown {3}, work area {4}" -f $when, $s, $(if ($s -band 1) { 'on' } else { 'off' }), [PiloxAppBar]::BarShown(), [PiloxAppBar]::WorkArea())
    return $s
}
# The guard processes of the Pilox with this id (they wait for its end while the dock is on).
function Get-Guards([int]$id) { return @(Get-CimInstance Win32_Process -Filter "Name='pilox.exe'" | Where-Object { $_.CommandLine -match "--guard`"? `"?$id\b" }) }
function Wait-Until($t0, [double]$sec) { $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }

$dataDir = Join-Path $script:Root 'target\taskbardata'
Remove-Item -Recurse -Force $dataDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dataDir | Out-Null
$restoreFile = Join-Path $dataDir 'taskbar-restore.json'
$offsetArgs = @(Get-OffsetArgs)
if ($Glass) { $offsetArgs += '--lens-still' }
$restore = Use-DefaultSettings ('{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off", "taskbar_notch": false' + $(if ($Glass) { ', "real_glass": true' }) + ' }')
$s0 = Show-State 'before the test'
[PiloxNative]::PerMonitorAware()
$hidden = $s0 -bor 1
$work0 = [PiloxAppBar]::WorkArea()
if (-not [PiloxAppBar]::BarShown()) { Write-Host 'the Windows taskbar is hidden already (is Pilox running?)'; exit 1 }
function Test-Back([string]$when) {
    if (-not [PiloxAppBar]::BarShown()) { Fail "the Windows taskbar is still hidden $when" }
    if ([PiloxAppBar]::WorkArea() -ne $work0) { Fail "the work area is $([PiloxAppBar]::WorkArea()) $when, was $work0" }
}
if ($s0 -band 1) { Write-Host 'the owner already auto-hides the taskbar: the dock must leave that as it is (no ABM_SETSTATE expected)' }
function Save-Dock([string]$name, [int]$above) {
    $n = Find-PiloxWindow 'PiloxNotch'; $r = New-Object PiloxNative+RECT
    if ($n -eq [IntPtr]::Zero -or -not [PiloxNative]::GetWindowRect($n, [ref]$r)) { return }
    $bmp = [PiloxScreen]::Capture($r.Left, $r.Top - $above, $r.Right - $r.Left, $r.Bottom - $r.Top + $above)
    Save-Png $bmp (Join-Path $script:Root "target\shots\$name.png"); $bmp.Dispose()
    Write-Host "saved target\shots\$name.png"
}
try {
    if ($Menu) {
        $p = Start-Pilox ($offsetArgs + @('--demo', '12', '--scenario', 'dockmenu', '--data-dir', $dataDir))
        $t0 = Get-Date
        Wait-Until $t0 7; Save-Dock 'dock_name' 60
        Wait-Until $t0 8.6; Save-Dock 'dock_menu' 420
        if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
        Start-Sleep -Milliseconds 1500
        return
    }
    # Run 1: on at 7 s, off at 18 s (demo8.rs DEMO_TASKBAR_STEPS).
    $p = Start-Pilox ($offsetArgs + @('--demo', '25', '--scenario', 'taskbar', '--data-dir', $dataDir))
    $t0 = Get-Date
    Wait-Until $t0 9.7
    $s1 = Show-State 'with the dock on (9.7 s)'
    $notch = (Find-PiloxWindow 'PiloxNotch')
    $visible = ($notch -ne [IntPtr]::Zero) -and [PiloxAppBar]::IsWindowVisible($notch)
    Write-Host "dock window visible: $visible; restore file: $(Test-Path $restoreFile)"
    if ($Shots -and $visible) {
        Save-Dock 'dock' 60
    }
    if ($s1 -ne $hidden) { Fail "G6 the taskbar is not on auto-hide while the dock is on ($s1)" }
    if (-not $visible) { Fail 'G6 the dock is not shown' }
    if ([PiloxAppBar]::BarShown()) { Fail 'the Windows taskbar shows beside the dock' }
    if ([PiloxAppBar]::WorkArea() -ne $work0) { Fail 'the dock keeps a part of the work area' }
    if (-not (Test-Path $restoreFile)) { Fail 'G6 no restore file while the dock is on' }
    $guards = @(Get-Guards $p.Id).Count
    if ($guards -ne 1) { Fail "$guards guard processes while the dock is on, expected 1" }
    Wait-Until $t0 11
    $pop = [PiloxAppBar]::Popup()
    Write-Host "hidden icons (11 s): popup $pop, dock shown $([PiloxAppBar]::IsWindowVisible($notch)), Windows taskbar shown $([PiloxAppBar]::BarShown())"
    if ($Shots) { Save-Dock 'dock_icons' 260 }
    if (-not $pop) { Fail 'the hidden icons did not open over the dock' }
    if ([PiloxAppBar]::BarShown() -or -not [PiloxAppBar]::IsWindowVisible($notch)) { Fail 'the dock went away for the hidden icons' }
    Wait-Until $t0 12.5
    Write-Host "another app in front (12.5 s): popup '$([PiloxAppBar]::Popup())', dock shown $([PiloxAppBar]::IsWindowVisible($notch))"
    if ([PiloxAppBar]::Popup()) { Fail 'the hidden icons stayed open' }
    # Auto-hide: on at 13 s, away by itself, back at 16.5 s.
    Wait-Until $t0 16
    $line = [PiloxAppBar]::RegionHeight($notch)
    Write-Host "auto-hide (16 s): the dock's window shows $line px, work area $([PiloxAppBar]::WorkArea())"
    if ($Shots) { Save-Dock 'dock_away' 60 }
    if ($line -lt 1 -or $line -gt 8) { Fail 'the auto-hiding dock is not away' }
    if ([PiloxAppBar]::WorkArea() -ne $work0) { Fail 'the auto-hiding dock still keeps a part of the work area' }
    if ([PiloxAppBar]::BarShown()) { Fail 'the Windows taskbar shows while the dock is away' }
    Wait-Until $t0 17.5
    $line = [PiloxAppBar]::RegionHeight($notch)
    Write-Host "back (17.5 s): the dock's window shows $line px"
    if ($line -lt 40) { Fail 'the dock did not come back' }
    Wait-Until $t0 20
    $s2 = Show-State 'after the dock went off (20 s)'
    if ($s2 -ne $s0) { Fail "G6 disable left the taskbar at $s2, was $s0" }
    if (Test-Path $restoreFile) { Fail 'G6 the restore file is still there after the restore' }
    Test-Back 'after the dock went off'
    if (@(Get-Guards $p.Id).Count -ne 0) { Fail 'the guard outlived the dock' }
    if ((Find-PiloxWindow 'PiloxNotch') -ne [IntPtr]::Zero) { Fail 'G6 the dock window outlived the dock' }
    if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
    $log1 = Get-PiloxLog $p

    # Run 2: explorer restarts. It cannot be restarted here, so what a restart takes away is taken
    # away (the dock's place among the bars, the tray icon, the hidden bar) and its message posted.
    # The dock is on from 7 s to the end.
    $p = Start-Pilox ($offsetArgs + @('--demo', '14', '--scenario', 'taskbar', '--data-dir', $dataDir))
    $t0 = Get-Date
    Wait-Until $t0 9.4
    $null = Show-State 'with the dock on (9.4 s)'
    $dock = Find-PiloxWindow 'PiloxNotch'; $proxy = Find-PiloxWindow 'PiloxProxy'
    if (-not [PiloxAppBar]::IconThere($proxy)) { Fail 'no tray icon before the explorer test' }
    [PiloxAppBar]::RemoveAppBar($dock); [PiloxAppBar]::RemoveAppBar($proxy)
    $null = [PiloxAppBar]::RemoveIcon($proxy)
    [PiloxAppBar]::ShowBar()
    Start-Sleep -Milliseconds 350
    Write-Host "taken away: icon $(-not [PiloxAppBar]::IconThere($proxy)), bar shown $([PiloxAppBar]::BarShown())"
    $made = [PiloxAppBar]::RegisterWindowMessageW('TaskbarCreated')
    [void][PiloxNative]::PostMessageW($proxy, $made, [IntPtr]::Zero, [IntPtr]::Zero)
    Wait-Until $t0 12.6
    Write-Host "after TaskbarCreated (12.6 s): icon $([PiloxAppBar]::IconThere($proxy)), dock shown $([PiloxAppBar]::IsWindowVisible($dock))"
    $s = Show-State 'after TaskbarCreated (12.6 s)'
    if ($s -ne $hidden) { Fail "the taskbar is not on auto-hide after TaskbarCreated ($s)" }
    if ([PiloxAppBar]::BarShown()) { Fail 'the Windows taskbar shows after TaskbarCreated' }
    if (-not [PiloxAppBar]::IconThere($proxy)) { Fail 'no tray icon after TaskbarCreated' }
    if (-not [PiloxAppBar]::IsWindowVisible($dock)) { Fail 'the dock is gone after TaskbarCreated' }
    if (-not $p.WaitForExit(15000)) { Fail 'the explorer run did not exit' }
    Start-Sleep -Milliseconds 700
    $s = Show-State 'after the exit with the dock on'
    if ($s -ne $s0) { Fail "the exit left the taskbar at $s, was $s0" }
    if (Test-Path $restoreFile) { Fail 'the restore file is still there after the exit' }
    Test-Back 'after the exit with the dock on'
    $logE = Get-PiloxLog $p
    foreach ($w in 'taskbar: explorer has a new one', 'tray: icon there') {
        if (@($logE | Where-Object { $_ -like "*$w*" }).Count -eq 0) { Fail "the explorer run's log has no '$w'" }
    }

    # Run 3: only Pilox is killed. The guard gives the taskbar and its state back.
    $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'taskbar', '--data-dir', $dataDir))
    $t0 = Get-Date
    Wait-Until $t0 9.5
    $null = Show-State 'with the dock on, before Pilox alone is killed (9.5 s)'
    $guards = @(Get-Guards $p.Id)
    if ($guards.Count -ne 1) { Fail "$($guards.Count) guard processes before the kill, expected 1" }
    foreach ($g in $guards) {
        $q = Get-Process -Id $g.ProcessId -ErrorAction SilentlyContinue
        if ($q) { Write-Host ("guard: working set {0:N1} MB, private {1:N1} MB, {2} threads, CPU {3:N0} ms" -f ($q.WorkingSet64 / 1MB), ($q.PrivateMemorySize64 / 1MB), $q.Threads.Count, $q.TotalProcessorTime.TotalMilliseconds) }
    }
    $k = Get-Date
    Stop-Process -Id $p.Id -Force
    $back = $null
    while (((Get-Date) - $k).TotalSeconds -lt 4) {
        if ([PiloxAppBar]::BarShown() -and [PiloxAppBar]::Get() -eq $s0 -and -not (Test-Path $restoreFile)) { $back = ((Get-Date) - $k).TotalMilliseconds; break }
        Start-Sleep -Milliseconds 20
    }
    if ($null -eq $back) { Fail 'the guard did not bring the taskbar and its state back in 4 s' }
    else { Write-Host ("the guard brought the taskbar back {0:N0} ms after the kill" -f $back); if ($back -gt 2000) { Fail 'the guard took longer than 2 s' } }
    Start-Sleep -Milliseconds 500
    $null = Show-State 'after the guard'
    foreach ($g in $guards) { if (Get-Process -Id $g.ProcessId -ErrorAction SilentlyContinue) { Fail 'a guard process is left'; Stop-Process -Id $g.ProcessId -Force -ErrorAction SilentlyContinue } }

    # Run 4: on at 7 s, the guard and Pilox killed at 9.5 s, then a normal start repairs the state.
    $p = Start-Pilox ($offsetArgs + @('--demo', '30', '--scenario', 'taskbar', '--data-dir', $dataDir))
    $t0 = Get-Date
    Wait-Until $t0 9.5
    $s3 = Show-State 'with the dock on, before the forced kill of both (9.5 s)'
    if ([PiloxAppBar]::BarShown()) { Fail 'the Windows taskbar shows beside the dock (kill run)' }
    foreach ($g in @(Get-Guards $p.Id)) { Stop-Process -Id $g.ProcessId -Force -ErrorAction SilentlyContinue }
    Stop-Process -Id $p.Id -Force
    $p.WaitForExit(5000) | Out-Null
    Start-Sleep -Milliseconds 500
    $s4 = Show-State 'after the forced kill (left as the kill found it)'
    Write-Host "restore file after the kill: $(Test-Path $restoreFile)"
    if ($s3 -ne $hidden) { Fail "G6 the taskbar is not on auto-hide while the dock is on ($s3)" }
    if (-not (Test-Path $restoreFile)) { Fail 'G6 the kill left no restore file' }
    $p = Start-Pilox ($offsetArgs + @('--data-dir', $dataDir))
    $t0 = Get-Date
    Wait-Until $t0 7.5
    $s5 = Show-State 'after the restart (7.5 s, the late start applied the rule)'
    if ($s5 -ne $s0) { Fail "G6 the restart left the taskbar at $s5, was $s0" }
    if (Test-Path $restoreFile) { Fail 'G6 the restore file is still there after the restart' }
    Test-Back 'after the restart'
    Stop-Pilox
    $log2 = Get-PiloxLog $p
    foreach ($w in 'taskbar: Enable enabled=true', 'taskbar: dock shown', 'taskbar: tray popup=true', 'taskbar: dock away', 'taskbar: dock back', 'taskbar: Disable enabled=false', 'taskbar: dock hidden') {
        $hit = @($log1 | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "run 1 log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $hit = @($log2 | Where-Object { $_ -like '*taskbar: Start enabled=false*' })
    if ($hit.Count -eq 0) { Fail "restart log has no 'taskbar: Start enabled=false'" } else { Write-Host "log: $($hit[0])" }
    foreach ($l in @($log1 | Where-Object { $_ -match 'taskbar: (place|icons|app|tray|hidden)|window focus|lens: first' })) { Write-Host "log: $l" }

    # Run 5: a window of this script's own comes to the front, is maximised where it is, and goes
    # back. A pointer that rests on the dock keeps it there: then nothing is measured.
    Set-TestSettings '{ "theme": "liquid-glass", "monitor": "primary", "island_visibility": "always", "game_mode": "off", "clocks": [], "taskbar_notch": true }'
    $p = Start-Pilox ($offsetArgs + @('--data-dir', $dataDir))
    $t0 = Get-Date
    $form = New-Object System.Windows.Forms.Form
    $form.StartPosition = 'Manual'; $form.Bounds = New-Object System.Drawing.Rectangle 200, 120, 700, 400; $form.Text = 'Pilox test'; $form.ShowInTaskbar = $false
    try {
        while (((Get-Date) - $t0).TotalSeconds -lt 7) { Wait-Pumping 100 }
        $form.Show(); [PiloxFront]::To($form.Handle); Wait-Pumping 1800
        $dock = Find-PiloxWindow 'PiloxNotch'; $dr = New-Object PiloxNative+RECT; [void][PiloxNative]::GetWindowRect($dock, [ref]$dr)
        $c = [System.Windows.Forms.Cursor]::Position
        $on = $c.X -ge $dr.Left -and $c.X -lt $dr.Right -and $c.Y -ge $dr.Top
        $small = [PiloxAppBar]::RegionHeight($dock); $front = [PiloxFront]::Is($form.Handle)
        $form.WindowState = 'Maximized'; Wait-Pumping 1700
        $big = [PiloxAppBar]::RegionHeight($dock); $wr = New-Object PiloxNative+RECT; [void][PiloxNative]::GetWindowRect($form.Handle, [ref]$wr)
        $form.WindowState = 'Normal'; Wait-Pumping 1000
        $again = [PiloxAppBar]::RegionHeight($dock)
        $edge = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Bottom
        Write-Host "room: test window in front $front; the dock shows $small px beside it, $big px under the maximised one (its bottom $($wr.Bottom) of $edge), $again px afterwards"
        if ($on -or -not $front) { Write-Host 'INVALID: the pointer rests on the dock, or another window kept the front'; $invalid = $true }
        else {
            if ($wr.Bottom -lt $edge) { Fail 'a maximised window does not get the whole monitor' }
            if ($small -lt 40) { Fail 'the dock is away though no window needs its place' }
            if ($big -lt 1 -or $big -gt 8) { Fail 'the dock stays over a maximised window' }
            if ($again -lt 40) { Fail 'the dock did not come back' }
        }
    }
    finally { $form.Close(); Stop-Pilox; Start-Sleep -Milliseconds 1500 }
    $bad = @($log1 + $logE + $log2 | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
}
finally {
    Stop-Pilox
    if (-not [PiloxAppBar]::BarShown()) { Fail 'the Windows taskbar was left hidden; showing it'; [PiloxAppBar]::ShowBar() }
    $final = Show-State 'at the end'
    if ($final -ne $s0) {
        Fail "G6 the taskbar ended at $final, was ${s0}; putting $s0 back"
        [PiloxAppBar]::Set($s0)
        $null = Show-State 'after the script put it back'
    }
    Remove-Item -Recurse -Force $dataDir -ErrorAction SilentlyContinue
    & $restore
}
if ($fail) { Write-Host 'taskbar: FAIL'; exit 1 }
if ($invalid) { Write-Host 'taskbar: INVALID'; exit 2 }
Write-Host 'taskbar: PASS'
exit 0

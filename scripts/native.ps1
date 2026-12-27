# Shared P/Invoke helpers for the Pilox scripts. Dot-source this file.
# Windows PowerShell 5.1 compatible.

$script:Root = Split-Path -Parent $PSScriptRoot
# PILOX_EXE: another build for quick looks (cargo build --profile look); gates never set it.
$script:Exe = if ($env:PILOX_EXE) { $env:PILOX_EXE } else { Join-Path $script:Root 'target\release\pilox.exe' }
# Every scripted run is a test instance (--test-instance): its mutex, agents pipe, ETW session
# and Run value carry a ".test" suffix and its settings and log live in %AppData%\Pilox.test,
# so it shares nothing with the owner's copy (owner\pilox.exe), which may be running.
$script:TestFlag = '--test-instance'
$script:AppDir = Join-Path $env:APPDATA 'Pilox.test'
$script:LogPath = Join-Path $script:AppDir 'pilox.log'
# The log rotates at 1 MB into pilox.1.log; a long run (the soak writes a settle line per
# animation) can start in the old file. Reads take both, oldest first.
function Read-PiloxLogLines {
    $old = Join-Path (Split-Path -Parent $script:LogPath) 'pilox.1.log'
    $lines = @()
    if (Test-Path $old) { $lines += @(Get-Content $old -ErrorAction SilentlyContinue) }
    $lines += @(Get-Content $script:LogPath -ErrorAction SilentlyContinue)
    return $lines
}

if (-not ('PiloxNative' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxNative {
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X; public int Y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr hProcess, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string name);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr parent, IntPtr after, string cls, string name);
    // The first top-level window of class `cls` (and title `name` when not null) owned by `pid`:
    // the owner's copy has windows of the same classes, which a plain FindWindowW could return.
    public static IntPtr FindForPid(string cls, string name, int pid) {
        IntPtr h = IntPtr.Zero;
        while ((h = FindWindowExW(IntPtr.Zero, h, cls, name)) != IntPtr.Zero) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == (uint)pid) return h;
        }
        return IntPtr.Zero;
    }
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rc);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT pt);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool EnumDisplaySettingsW(string dev, int mode, ref DEVMODE dm);
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmDeviceName;
        public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra;
        public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput;
        public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string dmFormName;
        public short dmLogPixels;
        public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency;
        public int dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight;
    }
    public static int RefreshRate() {
        DEVMODE dm = new DEVMODE();
        dm.dmSize = (short)Marshal.SizeOf(typeof(DEVMODE));
        return EnumDisplaySettingsW(null, -1, ref dm) ? dm.dmDisplayFrequency : 0;
    }
    // Per-monitor-v2 for this thread so window rects and points are physical pixels.
    public static void PerMonitorAware() { SetThreadDpiAwarenessContext(new IntPtr(-4)); }
}
'@
}

# Another island overlay may draw a topmost window at the top centre of the screen. Name its process
# in $env:PILOX_OTHER_ISLAND (without .exe): while it runs, screenshots and hit tests shift Pilox sideways with the test-only --offset-x
# flag so Pilox is probed on clear desktop. Without that process the anchor stays top-centre.
# The side is the one the mouse pointer is not on: a pointer resting where the card opens would
# turn every expand into "user input" and invalidate the measurement.
$script:OffsetDip = 400
function Get-OffsetArgs {
    if (-not $env:PILOX_OTHER_ISLAND -or -not (Get-Process $env:PILOX_OTHER_ISLAND -ErrorAction SilentlyContinue)) { return @() }
    Add-Type -AssemblyName System.Windows.Forms
    $cursorX = [System.Windows.Forms.Cursor]::Position.X
    $mid = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Width / 2
    $dip = if ($cursorX -gt $mid) { -$script:OffsetDip } else { $script:OffsetDip }
    return @('--offset-x', "$dip")
}

# Log lines that mean a run measured the owner, not Pilox (the run is INVALID and repeated):
# pointer or tray input on Pilox ("input: ..."), or the owner's foreground being a full-screen
# application, which puts Pilox into game mode (strip, sampler, ETW session) mid-measurement
# (seen in Phase 7: Chrome full screen classified Borderless at start-up). game.ps1 drives game
# mode itself and does not use this.
$script:UserActivity = 'input: |game: view (Strip|Hidden)'

$script:SettingsPath = Join-Path $script:AppDir 'settings.json'
# The gates were written for an island that is always on screen (hit tests, the compact
# waveform, shots): they pin Step 7e's visibility to "always". measure.ps1 -AutoHide gates the
# app's default (auto-hide) with $script:AutoHideSettings.
$script:DefaultSettings = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "exclude_from_capture": false, "island_visibility": "always" }'
$script:AutoHideSettings = '{ "real_glass": true, "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "exclude_from_capture": false }'

# The scripts look at the island through screen captures and hold it to the strict idle budget,
# and they were written for the clock pill, so unless a script asks for them its settings leave
# out the real glass (which hides the island from captures and keeps a GPU device while the
# island shows; lens.ps1 gates it) and Mochi (whose pill is 76 DIP).
function Add-TestDefaults([string]$Json) {
    foreach ($k in 'real_glass', 'mochi') {
        if ($Json -notmatch "`"$k`"") { $Json = $Json -replace '^\s*\{', "{ `"$k`": false," }
    }
    return $Json
}

# Replaces settings.json with $Json for a test and returns a script block that restores the
# user's file (or removes the test file when there was none). A backup left behind by an
# interrupted run is restored first, so the user's settings are never overwritten by a test.
function Use-DefaultSettings([string]$Json = $script:DefaultSettings) {
    $path = $script:SettingsPath
    $bak = "$path.test-backup"
    New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
    if (Test-Path $bak) { Move-Item $bak $path -Force }
    $had = Test-Path $path
    if ($had) { Copy-Item $path $bak -Force }
    [System.IO.File]::WriteAllText($path, (Add-TestDefaults $Json))
    return {
        if ($had) { Move-Item $bak $path -Force } else { Remove-Item $path -ErrorAction SilentlyContinue }
    }.GetNewClosure()
}

function Set-TestSettings([string]$Json) { [System.IO.File]::WriteAllText($script:SettingsPath, (Add-TestDefaults $Json)) }

# Pilox processes this script started (Start-Pilox records each PID); the latest one is
# $script:PiloxPid, which Find-PiloxWindow uses by default.
if (-not $script:StartedPids) { $script:StartedPids = @() }
$script:PiloxPid = 0

# The pilox.exe processes a script may stop: the ones it started, and as a last resort any whose
# executable is a build output of this repository (target\release, target\debug), left by an
# interrupted run. Never anything else: the owner's copy runs from owner\ (and a stand-in for it
# from another folder), and it must keep running.
function Get-OwnPilox {
    $buildDirs = @((Join-Path $script:Root 'target\release\'), (Join-Path $script:Root 'target\debug\'))
    return @(Get-Process pilox -ErrorAction SilentlyContinue | Where-Object {
        if ($script:StartedPids -contains $_.Id) { return $true }
        $path = $null
        try { $path = $_.Path } catch { }
        if (-not $path) { return $false }
        foreach ($d in $buildDirs) { if ($path.StartsWith($d, [System.StringComparison]::OrdinalIgnoreCase)) { return $true } }
        return $false
    })
}

# A top-level window of class $Class (title $Title when given) owned by the Pilox this script
# started last (or by $TargetPid).
function Find-PiloxWindow([string]$Class, [string]$Title = $null, [int]$TargetPid = $script:PiloxPid) {
    $t = if ($Title) { $Title } else { [NullString]::Value }
    return [PiloxNative]::FindForPid($Class, $t, $TargetPid)
}

function Stop-Pilox {
    # WebView2 processes started by a running Pilox (msedgewebview2.exe whose parent chain leads
    # to pilox.exe), noted before it goes: a forced stop must not leave them behind. Nothing else
    # is ever stopped; other apps' WebView2 processes have other parents.
    $own = @(Get-OwnPilox)
    $pilox = @($own | ForEach-Object { $_.Id })
    $webviews = @()
    if ($pilox.Count -gt 0) {
        $all = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue)
        $frontier = $pilox
        while ($frontier.Count -gt 0) {
            $next = @()
            foreach ($c in $all) { if ($frontier -contains $c.ParentProcessId -and $webviews -notcontains $c.ProcessId) { $webviews += $c.ProcessId; $next += $c.ProcessId } }
            $frontier = $next
        }
    }
    # Graceful first (WM_CLOSE to its proxy removes the tray icon), then force; only our own.
    foreach ($id in $pilox) {
        $h = [PiloxNative]::FindForPid('PiloxProxy', [NullString]::Value, $id)
        if ($h -ne [IntPtr]::Zero) { [void][PiloxNative]::PostMessageW($h, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) }
    }
    $alive = { @($pilox | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }) }
    $deadline = (Get-Date).AddSeconds(5)
    while ((& $alive).Count -gt 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100 }
    foreach ($id in (& $alive)) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    if ($webviews.Count -gt 0) {
        $deadline = (Get-Date).AddSeconds(3)
        while ((Get-Date) -lt $deadline -and @($webviews | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }).Count -gt 0) { Start-Sleep -Milliseconds 100 }
        foreach ($id in $webviews) {
            $q = Get-Process -Id $id -ErrorAction SilentlyContinue
            if ($q -and $q.ProcessName -eq 'msedgewebview2') { Write-Host "stopping a WebView2 process left by pilox (pid $id)"; Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
        }
    }
    $deadline = (Get-Date).AddSeconds(2)
    while ((& $alive).Count -gt 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 100 }
    if ((& $alive).Count -eq 0) { Remove-TestData }
}

# Threads whose start address lies in pilox.exe (T0, T1, T2, on-demand threads), as opposed to
# OS thread-pool, COM and injected threads, which the OS creates and retires on its own schedule.
if (-not ('PiloxThreads' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class PiloxThreads {
    [DllImport("kernel32.dll")] static extern IntPtr OpenThread(int access, bool inherit, int id);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("ntdll.dll")] static extern int NtQueryInformationThread(IntPtr h, int cls, out IntPtr info, int len, IntPtr ret);
    public static long StartAddress(int tid) {
        IntPtr h = OpenThread(0x0040, false, tid);
        if (h == IntPtr.Zero) return 0;
        IntPtr a;
        NtQueryInformationThread(h, 9, out a, IntPtr.Size, IntPtr.Zero);
        CloseHandle(h);
        return a.ToInt64();
    }
}
"@
}
function Get-OwnThreadCount($proc) {
    $proc.Refresh()
    $m = $proc.MainModule
    $lo = $m.BaseAddress.ToInt64(); $hi = $lo + $m.ModuleMemorySize
    return @($proc.Threads | Where-Object { $a = [PiloxThreads]::StartAddress($_.Id); $a -ge $lo -and $a -lt $hi }).Count
}

function Get-PiloxSample($proc) {
    $proc.Refresh()
    [pscustomobject]@{
        WorkingSetMB = [math]::Round($proc.WorkingSet64 / 1MB, 2)
        PrivateMB    = [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
        WorkingSet   = $proc.WorkingSet64
        Handles      = $proc.HandleCount
        Gdi          = [PiloxNative]::GetGuiResources($proc.Handle, 0)
        User         = [PiloxNative]::GetGuiResources($proc.Handle, 1)
        Threads      = $proc.Threads.Count
        CpuMs        = $proc.TotalProcessorTime.TotalMilliseconds
    }
}

# Test media source (scripts\mediasource.ps1) in its own hidden process. It stops when the
# stop file appears (Stop-MediaSource) or after $Seconds; Stop-MediaSource also force-stops it.
$script:MediaStopFile = Join-Path $script:Root 'target\media\stop'
function Start-MediaSource([int]$Seconds, [int]$RetitleAt = 0, [int]$PauseAt = 0) {
    New-Item -ItemType Directory -Force (Split-Path -Parent $script:MediaStopFile) | Out-Null
    Remove-Item $script:MediaStopFile -ErrorAction SilentlyContinue
    $file = Join-Path $PSScriptRoot 'mediasource.ps1'
    return Start-Process powershell -WindowStyle Hidden -PassThru -ArgumentList @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $file, '-Seconds', "$Seconds", '-StopFile', $script:MediaStopFile,
        '-RetitleAt', "$RetitleAt", '-PauseAt', "$PauseAt")
}
function Stop-MediaSource($proc) {
    if (-not $proc) { return }
    New-Item -ItemType File -Force $script:MediaStopFile | Out-Null
    if (-not $proc.WaitForExit(5000)) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item $script:MediaStopFile -ErrorAction SilentlyContinue
}

# Media sessions seen by a scripted run (test-only --media-source, approved by the architect):
# media gates see only the test source (its app id is "powershell.exe"); every other run sees
# none, so no gate depends on the owner's browser tabs or players.
$script:TestMediaSource = 'powershell.exe'
$script:NoMediaSource = 'pilox-test-matches-no-session'
function Get-TestMediaArgs { return @('--media-source', $script:TestMediaSource) }

# Test-only data folder (--data-dir): pilox.db, clip\ and shelf\ of every scripted run live
# here, never in the owner's %AppData%\Pilox. It is emptied before each start and after each
# stop, so nothing captured during a test (the owner may copy something meanwhile) is kept.
$script:TestDataDir = Join-Path $script:Root 'target\testdata'
function Remove-TestData {
    if (Test-Path $script:TestDataDir) { Remove-Item -Recurse -Force $script:TestDataDir -ErrorAction SilentlyContinue }
}

# Starts pilox.exe. Without an explicit --media-source in $PiloxArgs, the run sees no media
# session at all; without --data-dir it uses the (fresh) test data folder.
function Start-Pilox([string[]]$PiloxArgs) {
    if (-not (Test-Path $script:Exe)) { throw "missing $script:Exe (run cargo build --release)" }
    Stop-Pilox
    $all = @()
    if ($PiloxArgs) { $all += $PiloxArgs }
    if ($all -notcontains '--media-source') { $all += @('--media-source', $script:NoMediaSource) }
    if ($all -notcontains '--data-dir') { $all += @('--data-dir', $script:TestDataDir) }
    if ($all -notcontains $script:TestFlag) { $all += $script:TestFlag }
    New-Item -ItemType Directory -Force $script:AppDir | Out-Null
    if ($script:TestPhone) {
        # The phone the script is (sealed.ps1), paired from the start.
        $id, $key = $script:TestPhone -split ' '
        New-Item -ItemType Directory -Force $script:TestDataDir | Out-Null
        [IO.File]::WriteAllText((Join-Path $script:TestDataDir 'deck.key'), (@{ pin = '482913'; phones = @(@{ id = $id; key = $key; name = 'Test phone' }); rev = 1 } | ConvertTo-Json -Depth 4 -Compress))
    }
    $p = Start-Process -FilePath $script:Exe -ArgumentList $all -PassThru
    $script:StartedPids += $p.Id
    $script:PiloxPid = $p.Id
    return $p
}

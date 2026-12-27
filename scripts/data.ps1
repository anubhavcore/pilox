# Phase 5 gates (data modules). Every run uses the test data folder (--data-dir, emptied after
# each run); no content is ever printed, only counts.
#   -Clipboard  G3 + G5: the owner's clipboard is saved; 560 distinct texts and 3 images are
#               written (Pilox reads each change), then one text marked
#               ExcludeClipboardContentFromMonitorProcessing and one with
#               CanIncludeInClipboardHistory = 0; --demo opens the Clipboard view at 55 s
#               (working set <= 45 MB at 59 s), collapses at 61 s (within 2 MB of the idle
#               baseline at 71 s); the row cap holds at 500 unpinned; the database closes 30 s
#               after its last use (exclusive open at 95 s). The owner's clipboard is restored.
#   -Shelf      G4: 20 test files dropped on the drop target through OLE (a shell data object,
#               the drop half; drag-out is a manual check), 20 references stored, nothing
#               under shelf\ for file-system items, the Shelf view's working set.
#   -Reminder   G6: "in 5s gate check" submitted at 8 s with no reminder timer before it; the
#               alert fires within 250 ms of its due time; Done clears the timer.
# Exit 1 on a failed gate, 2 when real user input invalidated the run.
param([switch]$Clipboard, [switch]$Shelf, [switch]$Reminder)

. (Join-Path $PSScriptRoot 'native.ps1')

$fail = $false
$invalid = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Show([string]$label, $s) {
    Write-Host ("{0}: working_set={1} MB private={2} MB handles={3} gdi={4} user={5} threads={6}" -f `
        $label, $s.WorkingSetMB, $s.PrivateMB, $s.Handles, $s.Gdi, $s.User, $s.Threads)
}
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}
function Test-UserInput($log) {
    $hits = @($log | Where-Object { $_ -match $script:UserActivity })
    if ($hits.Count -gt 0) { Write-Host "INVALID: $($hits.Count) user input events during the measurement"; $script:invalid = $true }
}
function Want($log, [string]$pattern) {
    $hit = @($log | Where-Object { $_ -match $pattern })
    if ($hit.Count -eq 0) { Fail "log has no line matching '$pattern'"; return $null }
    Write-Host "log: $($hit[-1])"
    return ,$hit
}
function Test-Errors($log) {
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    $bad | ForEach-Object { Write-Host "log: $_" }
    if ($bad.Count -gt 0) { Fail 'error lines in the log' }
}

$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings
try {
    if ($Clipboard) {
        Add-Type -AssemblyName System.Windows.Forms
        Add-Type -AssemblyName System.Drawing
        # Owner's clipboard: every format copied eagerly (best effort), restored at the end.
        $saved = New-Object System.Windows.Forms.DataObject
        $savedCount = 0
        $src = $null
        try { $src = [System.Windows.Forms.Clipboard]::GetDataObject() } catch {}
        if ($src) {
            foreach ($f in $src.GetFormats($false)) {
                try { $d = $src.GetData($f, $false); if ($null -ne $d) { $saved.SetData($f, $false, $d); $savedCount++ } } catch {}
            }
        }
        Write-Host "owner clipboard saved ($savedCount formats)"
        # Texts go through the plain Win32 calls (one clipboard change per write; the OLE path of
        # Windows Forms flushes and retries in 100 ms steps). Pilox briefly opens the clipboard
        # to read each change, so a busy open is retried.
        if (-not ('PiloxClip' -as [type])) {
            Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxClip {
    [DllImport("user32.dll", SetLastError = true)] static extern bool OpenClipboard(IntPtr h);
    [DllImport("user32.dll")] static extern bool CloseClipboard();
    [DllImport("user32.dll")] static extern bool EmptyClipboard();
    [DllImport("user32.dll")] static extern IntPtr SetClipboardData(uint f, IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern uint RegisterClipboardFormatW(string n);
    [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint f, UIntPtr n);
    [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr h);
    [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr h);
    static System.Windows.Forms.NativeWindow owner;
    static IntPtr Owner() {
        if (owner == null) { owner = new System.Windows.Forms.NativeWindow(); owner.CreateHandle(new System.Windows.Forms.CreateParams()); }
        return owner.Handle;
    }
    static IntPtr Block(byte[] b) {
        IntPtr h = GlobalAlloc(2, (UIntPtr)b.Length);
        IntPtr p = GlobalLock(h); Marshal.Copy(b, 0, p, b.Length); GlobalUnlock(h);
        return h;
    }
    // Text, plus an optional named format carrying a DWORD (the exclusion markers).
    public static bool Put(string text, string marker, int value) {
        for (int k = 0; k < 200; k++) {
            if (OpenClipboard(Owner())) {
                try {
                    EmptyClipboard();
                    byte[] t = System.Text.Encoding.Unicode.GetBytes(text + "\0");
                    SetClipboardData(13, Block(t));
                    if (marker != null) SetClipboardData(RegisterClipboardFormatW(marker), Block(BitConverter.GetBytes(value)));
                    return true;
                } finally { CloseClipboard(); }
            }
            System.Threading.Thread.Sleep(2);
        }
        return false;
    }
}
'@
        }
        function Put($obj, [string]$marker = $null, [int]$value = 0) {
            if ($obj -is [string]) {
                if (-not [PiloxClip]::Put($obj, $marker, $value)) { Fail 'clipboard stayed busy' }
                return
            }
            for ($k = 0; $k -lt 50; $k++) {
                try { [System.Windows.Forms.Clipboard]::SetDataObject($obj, $true, 1, 5); return } catch { Start-Sleep -Milliseconds 5 }
            }
            Fail 'clipboard stayed busy'
        }
        try {
            $t0 = Get-Date
            $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
            $p = Start-Pilox ($offsetArgs + @('--demo', '100', '--scenario', 'clipboard'))
            & $at 10
            $base = Get-PiloxSample $p
            Show 'idle baseline@10s' $base
            for ($i = 0; $i -lt 560; $i++) {
                Put ("pilox gate entry {0:D4} " -f $i + ('x' * ($i % 40)))
                Start-Sleep -Milliseconds 25
            }
            for ($i = 0; $i -lt 3; $i++) {
                $bmp = New-Object System.Drawing.Bitmap (300 + 20 * $i), 200
                $g = [System.Drawing.Graphics]::FromImage($bmp)
                $g.Clear([System.Drawing.Color]::FromArgb(255, 40 * $i, 120, 200)); $g.Dispose()
                $o = New-Object System.Windows.Forms.DataObject
                $o.SetImage($bmp)
                Put $o
                $bmp.Dispose()
                Start-Sleep -Milliseconds 200
            }
            Start-Sleep -Milliseconds 800
            Put 'pilox gate private entry one' 'ExcludeClipboardContentFromMonitorProcessing' 0
            Start-Sleep -Milliseconds 400
            Put 'pilox gate private entry two' 'CanIncludeInClipboardHistory' 0
            Write-Host ("writes done at {0:N1} s" -f ((Get-Date) - $t0).TotalSeconds)
            if (((Get-Date) - $t0).TotalSeconds -gt 54) { Fail 'clipboard writes overran the 55 s view step' }
            & $at 59
            $open = Get-PiloxSample $p
            Show 'clipboard view open@59s' $open
            if ($open.WorkingSetMB -gt 45) { Fail "G3 working set with the list open $($open.WorkingSetMB) MB > 45 MB" }
            & $at 71
            $after = Get-PiloxSample $p
            Show 'collapsed +10s@71s' $after
            $d = [math]::Round($after.WorkingSetMB - $base.WorkingSetMB, 2)
            Write-Host "G3 working set 10 s after collapse vs idle: $d MB"
            if ($d -gt 2) { Fail "G3 working set $d MB above idle 10 s after collapse (> 2 MB)" }
            & $at 95
            $db = Join-Path $script:TestDataDir 'pilox.db'
            if (Test-Path $db) {
                try { $fs = [System.IO.File]::Open($db, 'Open', 'ReadWrite', 'None'); $fs.Close(); Write-Host 'G2 pilox.db: exclusive open succeeded 30 s after the last use (no handle)' }
                catch { Fail 'pilox.db still held open 30 s after its last use' }
            } else { Fail 'no pilox.db after the inserts' }
            $clipFiles = @(Get-ChildItem (Join-Path $script:TestDataDir 'clip') -Filter *.png -ErrorAction SilentlyContinue).Count
            Write-Host "clip\ image files: $clipFiles"
            if (-not $p.WaitForExit(15000)) { Fail 'demo did not exit by itself' }
            $log = Get-PiloxLog $p
            $stored = Want $log 'clipboard: stored new='
            if ($stored) {
                $null = $stored[-1] -match 'rows=(\d+) unpinned=(\d+)'
                $rows = [int]$Matches[1]; $unpinned = [int]$Matches[2]
                Write-Host "G3 rows after 563 writes: $rows (unpinned $unpinned), captures logged: $($stored.Count)"
                if ($unpinned -ne 500) { Fail "G3 row cap: $unpinned unpinned rows (want 500)" }
            }
            $ex = @($log | Where-Object { $_ -match 'clipboard: excluded' })
            Write-Host "G5 excluded captures: $($ex.Count) (want 2)"
            if ($ex.Count -ne 2) { Fail "G5 $($ex.Count) exclusions logged, want 2" }
            $lastStored = -1; $firstEx = -1
            for ($i = 0; $i -lt $log.Count; $i++) {
                if ($log[$i] -match 'clipboard: stored new=') { $lastStored = $i }
                if ($firstEx -lt 0 -and $log[$i] -match 'clipboard: excluded') { $firstEx = $i }
            }
            if ($firstEx -ge 0 -and $lastStored -gt $firstEx) { Fail 'G5 an entry was stored after the private writes' }
            foreach ($w in 'data: listeners clipboard=true', 'store: opened', 'artwork: WARP device ready', 'clipboard: copied back', 'store: closed') { $null = Want $log ([regex]::Escape($w)) }
            Test-Errors $log
            Test-UserInput $log
        }
        finally {
            Stop-Pilox
            try {
                if ($savedCount -gt 0) { [System.Windows.Forms.Clipboard]::SetDataObject($saved, $true) } else { [System.Windows.Forms.Clipboard]::Clear() }
                Write-Host "owner clipboard restored ($savedCount formats)"
            } catch { Write-Host 'owner clipboard could not be restored (busy)'; $script:fail = $true }
        }
    }
    if ($Shelf) {
        $files = Join-Path $script:Root 'target\shelftest'
        New-Item -ItemType Directory -Force $files | Out-Null
        for ($i = 1; $i -le 20; $i++) { [System.IO.File]::WriteAllText((Join-Path $files ("shelf item {0:D2}.txt" -f $i)), "pilox shelf gate $i") }
        $p = Start-Pilox ($offsetArgs + @('--demo', '16', '--scenario', 'shelf', '--shelf-test', $files))
        Start-Sleep -Seconds 7
        $base = Get-PiloxSample $p
        Show 'before drop@7s' $base
        Start-Sleep -Seconds 4
        $open = Get-PiloxSample $p
        Show 'shelf view open@11s' $open
        if ($open.WorkingSetMB -gt 65) { Fail "active working set $($open.WorkingSetMB) MB > 65 MB" }
        if (-not $p.WaitForExit(20000)) { Fail 'demo did not exit by itself' }
        $spool = Join-Path $script:TestDataDir 'shelf'
        $spooled = @(Get-ChildItem $spool -File -ErrorAction SilentlyContinue).Count
        Write-Host "G4 files under shelf\ after dropping 20 file-system items: $spooled"
        if ($spooled -ne 0) { Fail "G4 $spooled files spooled for file-system items" }
        $log = Get-PiloxLog $p
        $d = Want $log 'shelf: drop items='
        if ($d -and $d[-1] -notmatch 'items=20') { Fail 'G4 the drop did not carry 20 items' }
        $r = Want $log 'shelf: dropped references='
        if ($r -and $r[-1] -notmatch 'references=20 spooled=0') { Fail 'G4 not 20 references' }
        $l = Want $log 'shelf: items='
        if ($l -and $l[-1] -notmatch 'items=20') { Fail 'G4 the shelf does not list 20 items' }
        $null = Want $log 'data: listeners clipboard=true drop=true'
        Write-Host 'G4 drag-out to Explorer: manual check for the owner (no input injection)'
        Test-Errors $log
        Test-UserInput $log
        Remove-Item -Recurse -Force $files -ErrorAction SilentlyContinue
    }
    if ($Reminder) {
        $p = Start-Pilox ($offsetArgs + @('--demo', '22', '--scenario', 'reminders'))
        if (-not $p.WaitForExit(40000)) { Fail 'demo did not exit by itself' }
        $log = Get-PiloxLog $p
        $sub = -1; $arm = -1
        for ($i = 0; $i -lt $log.Count; $i++) {
            if ($sub -lt 0 -and $log[$i] -match 'reminders: submitted') { $sub = $i }
            if ($arm -lt 0 -and $log[$i] -match 'reminders: timer armed') { $arm = $i }
        }
        if ($sub -lt 0) { Fail 'no reminder submitted' }
        elseif ($arm -ge 0 -and $arm -lt $sub) { Fail 'G6 a reminder timer was armed before the reminder was set' }
        else { Write-Host "G6 no timer before the reminder was set (first 'timer armed' after 'submitted')" }
        foreach ($w in 'reminders: submitted', 'reminders: timer armed', 'reminders: Done', 'reminders: timer cleared') { $null = Want $log ([regex]::Escape($w)) }
        $due = Want $log 'reminders: due late_ms=(-?\d+)'
        if ($due) {
            $null = $due[-1] -match 'late_ms=(-?\d+)'
            $late = [int]$Matches[1]
            Write-Host "G6 the alert fired $late ms after its due time (limit 250)"
            if ($late -lt 0 -or $late -gt 250) { Fail "G6 fired $late ms from its due time" }
        }
        Test-Errors $log
        Test-UserInput $log
    }
}
finally {
    Stop-Pilox
    & $restore
}

if ($invalid) { exit 2 }
if ($fail) { exit 1 }
Write-Host 'data: PASS'
exit 0

# Phase 4 gates that touch the system (owner-safe: every value changed is restored exactly in a
# finally block; radios, power mode and brightness are never changed).
#   -Volume  G3: change the default render endpoint's volume by 0.02 from this script, expect a
#            HUD alert line in pilox.log, restore the exact scalar and mute.
#   -Mic     G4: record every active capture endpoint's mute, run --demo --scenario mic (Pilox
#            toggles at 8 s and 9.5 s through the Ctrl+Alt+M intent), check every endpoint was
#            muted and that the exact prior states are back; restore them regardless.
#   -Tools   G5: --demo --scenario tools --sink <dir>: snip then eyedropper through the hotkey
#            intents, twice. Windows and Pilox threads must be back at the baseline after each
#            pair; the second pair must not change GDI or USER counts at all (the first use of
#            GDI display DCs and of the HUD alert leaves one-time system state, reported); the
#            results land in the sink (never the clipboard or Pictures).
#   -Capture Step 3a: --demo --scenario capture --sink <dir>: built-in screenshot, region snip at
#            a fixed 200 x 100 rectangle, region snip cancelled (Esc intent), screenshot again.
#            Windows and Pilox threads must be back at the baseline afterwards (the D3D device,
#            capture objects and overlay are released), and the working set is reported before,
#            right after, and once the post-capture trim has run; results land in the sink.
#   -Record  Step 3b: --demo --scenario record: native recording from the Record tile at 9 s,
#            stopped by the pill-tap intent at 14 s, then again at 24 / 29 s. Samples around both;
#            at rest the budgets apply, windows and threads are back, nothing grows between the
#            two, and two new complete MP4s are in the Videos folder (left there for the owner).
#   -Probe   G6: the notification listener probe line from pilox.log, verbatim.
# settings.json is backed up and restored. Exit 1 on a failed gate, 2 on user input.
param([switch]$Volume, [switch]$Mic, [switch]$Tools, [switch]$Capture, [switch]$Record, [switch]$Probe)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'coreaudio.ps1')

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
function Test-Input($proc) {
    $hits = @(Get-PiloxLog $proc | Where-Object { $_ -match $script:UserActivity })
    if ($hits.Count -gt 0) { Write-Host "INVALID: $($hits.Count) user input events"; $script:invalid = $true }
}

if (-not ('PiloxWindows' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxWindows {
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    public static int Count(int pid) {
        int n = 0;
        EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid) n++; return true; }, IntPtr.Zero);
        return n;
    }
}
'@
}

$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings
try {
    if ($Volume) {
        $p = Start-Pilox $offsetArgs
        Start-Sleep -Seconds 4
        $s0 = [PiloxCoreAudio]::GetRenderScalar()
        $m0 = [PiloxCoreAudio]::GetRenderMute()
        $target = if ($s0 -gt 0.5) { $s0 - 0.02 } else { $s0 + 0.02 }
        try {
            [PiloxCoreAudio]::SetRenderScalar([single]$target)
            Start-Sleep -Milliseconds 1500
        }
        finally {
            [PiloxCoreAudio]::SetRenderScalar([single]$s0)
            [PiloxCoreAudio]::SetRenderMute($m0)
        }
        Start-Sleep -Milliseconds 500
        $s1 = [PiloxCoreAudio]::GetRenderScalar(); $m1 = [PiloxCoreAudio]::GetRenderMute()
        Write-Host ("G3 volume {0:N4} -> {1:N4} -> restored {2:N4} (mute {3} -> {4})" -f $s0, $target, $s1, $m0, $m1)
        if ([math]::Abs($s1 - $s0) -gt 0.0001 -or $m1 -ne $m0) { Fail 'volume not restored exactly' }
        $hits = @(Get-PiloxLog $p | Where-Object { $_ -match 'hud: alert volume' })
        if ($hits.Count -eq 0) { Fail 'G3 no HUD alert line for the scripted volume change' }
        else { $hits | Select-Object -First 2 | ForEach-Object { Write-Host "log: $_" } }
        Stop-Pilox
        Test-Input $p
    }
    if ($Mic) {
        $saved = Get-CaptureMutes
        Write-Host "G4 capture endpoints: $($saved.Count), muted before: $(@($saved.Values | Where-Object { $_ }).Count)"
        if ($saved.Count -eq 0) { Fail 'G4 no active capture endpoint to test' }
        else {
            try {
                $p = Start-Pilox ($offsetArgs + @('--demo', '13', '--scenario', 'mic'))
                $t0 = Get-Date
                $allMuted = $null; $restoredAt = $null
                while (-not $p.HasExited -and ((Get-Date) - $t0).TotalSeconds -lt 16) {
                    $now = Get-CaptureMutes
                    $muted = @($now.Values | Where-Object { -not $_ }).Count -eq 0
                    if ($muted -and -not $allMuted) { $allMuted = Get-Date }
                    if ($allMuted -and -not $restoredAt) {
                        $same = $true
                        foreach ($k in $saved.Keys) { if ($now[$k] -ne $saved[$k]) { $same = $false } }
                        if ($same -and -not $muted) { $restoredAt = Get-Date }
                    }
                    Start-Sleep -Milliseconds 100
                }
                [void]$p.WaitForExit(5000)
            }
            finally {
                $after = Get-CaptureMutes
                Restore-CaptureMutes $saved
            }
            $exact = $true
            foreach ($k in $saved.Keys) { if ($after[$k] -ne $saved[$k]) { $exact = $false } }
            if (-not $allMuted) { Fail 'G4 the endpoints were never all muted' }
            else {
                $ms = if ($restoredAt) { [int]($restoredAt - $allMuted).TotalMilliseconds } else { -1 }
                Write-Host "G4 all endpoints muted for about $ms ms; prior states restored by Pilox: $exact"
                if ($ms -lt 0 -or $ms -gt 3000) { Fail "G4 muted time $ms ms (limit 3000)" }
            }
            if (-not $exact) { Fail 'G4 Pilox did not restore the exact prior mute states (the script restored them)' }
            Get-PiloxLog $p | Where-Object { $_ -match 'mic: ' } | ForEach-Object { Write-Host "log: $_" }
            Test-Input $p
        }
    }
    if ($Tools) {
        $sink = Join-Path $script:Root 'target\tools-sink'
        Remove-Item $sink -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $sink | Out-Null
        # Tools open at 9 and 12 s, and again at 16 and 19 s, after the listeners registered
        # (about 5.5 s). Samples: before any tool, after the first pair, after the second pair.
        $p = Start-Pilox ($offsetArgs + @('--demo', '26', '--scenario', 'tools', '--sink', $sink))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        $take = { $p.Refresh(); $s = Get-PiloxSample $p; $s | Add-Member -NotePropertyName Own -NotePropertyValue (Get-OwnThreadCount $p); $s | Add-Member -NotePropertyName Win -NotePropertyValue ([PiloxWindows]::Count($p.Id)); $s }
        & $at 8; $b = & $take
        & $at 15.2; $a1 = & $take
        & $at 22.2; $a2 = & $take
        foreach ($row in @(@('before', $b), @('after pair 1', $a1), @('after pair 2', $a2))) {
            $s = $row[1]; Write-Host ("G5 {0}: gdi={1} user={2} windows={3} pilox-threads={4} handles={5}" -f $row[0], $s.Gdi, $s.User, $s.Win, $s.Own, $s.Handles)
        }
        if ($a1.Win -ne $b.Win -or $a2.Win -ne $b.Win) { Fail 'G5 a window outlived its tool' }
        if ($a1.Own -ne $b.Own -or $a2.Own -ne $b.Own) { Fail 'G5 a Pilox thread outlived its tool' }
        # Per use: the second pair must leave nothing at all.
        if ($a2.Gdi -ne $a1.Gdi) { Fail "G5 GDI objects grew on the second use ($($a1.Gdi) -> $($a2.Gdi))" }
        if ($a2.User -ne $a1.User) { Fail "G5 USER objects grew on the second use ($($a1.User) -> $($a2.User))" }
        if ($a2.Handles - $a1.Handles -gt 2) { Fail "G5 handles $($a1.Handles) -> $($a2.Handles) on the second use" }
        Write-Host "G5 first use vs baseline (one-time system state, not tool objects): gdi $($a1.Gdi - $b.Gdi), user $($a1.User - $b.User)"
        [void]$p.WaitForExit(12000)
        $png = Join-Path $sink 'snip.png'; $txt = Join-Path $sink 'colour.txt'
        if (Test-Path $png) {
            Add-Type -AssemblyName System.Drawing
            $img = [System.Drawing.Image]::FromFile($png); Write-Host "G5 snip.png $($img.Width)x$($img.Height)"
            if ($img.Width -ne 200 -or $img.Height -ne 100) { Fail 'G5 snip size is not 200x100' }
            $img.Dispose()
        } else { Fail 'G5 no snip.png in the sink' }
        if (Test-Path $txt) {
            $c = (Get-Content $txt -Raw).Trim(); Write-Host "G5 colour.txt $c"
            if ($c -notmatch '^#[0-9A-F]{6}$') { Fail "G5 colour '$c' is not #RRGGBB" }
        } else { Fail 'G5 no colour.txt in the sink' }
        $log = Get-PiloxLog $p
        $log | Where-Object { $_ -match 'tools: ' } | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Test-Input $p
    }
    if ($Capture) {
        $sink = Join-Path $script:Root 'target\capture-sink'
        Remove-Item $sink -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $sink | Out-Null
        # Grabs at 9, 11 (region, done at 12.5), 14 (region, cancelled at 15.5) and 17 s.
        $p = Start-Pilox ($offsetArgs + @('--demo', '24', '--scenario', 'capture', '--sink', $sink))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        $take = { $p.Refresh(); $s = Get-PiloxSample $p; $s | Add-Member -NotePropertyName Own -NotePropertyValue (Get-OwnThreadCount $p); $s | Add-Member -NotePropertyName Win -NotePropertyValue ([PiloxWindows]::Count($p.Id)); $s }
        & $at 8; $b = & $take
        & $at 13.2; $a1 = & $take
        & $at 16.2; $a2 = & $take
        & $at 21; $a3 = & $take
        foreach ($row in @(@('before', $b), @('after shot+region', $a1), @('after cancel', $a2), @('after 2nd shot +4s', $a3))) {
            $s = $row[1]; Write-Host ("C3a {0}: ws={1} MB private={2} MB gdi={3} user={4} windows={5} pilox-threads={6} threads={8} handles={7}" -f $row[0], $s.WorkingSetMB, $s.PrivateMB, $s.Gdi, $s.User, $s.Win, $s.Own, $s.Handles, $s.Threads)
        }
        foreach ($a in @($a1, $a2, $a3)) {
            if ($a.Win -ne $b.Win) { Fail 'C3a a window outlived its capture' }
            if ($a.Own -ne $b.Own) { Fail 'C3a a Pilox thread outlived its capture' }
        }
        if ($a3.Gdi -gt $a1.Gdi) { Fail "C3a GDI objects grew between uses ($($a1.Gdi) -> $($a3.Gdi))" }
        if ($a3.User -gt $a1.User) { Fail "C3a USER objects grew between uses ($($a1.User) -> $($a3.User))" }
        [void]$p.WaitForExit(12000)
        Add-Type -AssemblyName System.Drawing
        foreach ($f in @('screenshot.png', 'region.png')) {
            $png = Join-Path $sink $f
            if (Test-Path $png) {
                $img = [System.Drawing.Image]::FromFile($png); Write-Host "C3a $f $($img.Width)x$($img.Height)"
                if ($f -eq 'region.png' -and ($img.Width -ne 200 -or $img.Height -ne 100)) { Fail 'C3a region size is not 200x100' }
                $img.Dispose()
            } else { Fail "C3a no $f in the sink" }
        }
        $log = Get-PiloxLog $p
        $log | Where-Object { $_ -match 'capture: ' } | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'failed|panic' }).Count -gt 0) { Fail 'error lines in the log' }
        Test-Input $p
    }
    if ($Record) {
        $dir = Join-Path ([Environment]::GetFolderPath('MyVideos')) 'Pilox'
        $old = @(Get-ChildItem $dir -Filter '*.mp4' -ErrorAction SilentlyContinue | ForEach-Object FullName)
        # Two recordings: Record tile at 9 and 24 s, pill tap (stop) at 14 and 29 s, quit at 49 s.
        $p = Start-Pilox ($offsetArgs + @('--demo', '49', '--scenario', 'record'))
        $t0 = Get-Date
        $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
        $take = { $p.Refresh(); $s = Get-PiloxSample $p; $s | Add-Member -NotePropertyName Own -NotePropertyValue (Get-OwnThreadCount $p); $s | Add-Member -NotePropertyName Win -NotePropertyValue ([PiloxWindows]::Count($p.Id)); $s }
        & $at 8; $b = & $take
        & $at 12.5; $d = & $take
        & $at 23; $a1 = & $take
        & $at 27.5; $d2 = & $take
        & $at 36; $a2 = & $take
        & $at 46; $a3 = & $take
        foreach ($row in @(@('before', $b), @('during 1st', $d), @('1st stop +9s', $a1), @('during 2nd', $d2), @('2nd stop +7s', $a2), @('2nd stop +17s', $a3))) {
            $s = $row[1]; Write-Host ("R3b {0}: ws={1} MB private={2} MB gdi={3} user={4} windows={5} pilox-threads={6} threads={8} handles={7}" -f $row[0], $s.WorkingSetMB, $s.PrivateMB, $s.Gdi, $s.User, $s.Win, $s.Own, $s.Handles, $s.Threads)
        }
        $cpu = [math]::Round($a3.CpuMs - $a2.CpuMs, 1)
        Write-Host ("R3b idle CPU over the 10 s after 2nd stop +7s: {0} ms; handles vs before: {1:+#;-#;0}, 2nd recording vs 1st: {2:+#;-#;0}" -f $cpu, ($a3.Handles - $b.Handles), ($a3.Handles - $a1.Handles))
        if ($a3.Win -ne $b.Win) { Fail 'R3b a window outlived the recording' }
        if ($a3.Own -gt $b.Own -or $a3.Threads -gt $b.Threads) { Fail 'R3b a thread outlived the recording' }
        if ($a3.WorkingSetMB -gt 45) { Fail 'R3b working set at rest after the recording > 45 MB' }
        if ($a3.PrivateMB -gt 25) { Fail 'R3b private bytes after the recording > 25 MB' }
        if ($a3.PrivateMB - $a1.PrivateMB -ge 1) { Fail 'R3b private bytes grew between recordings' }
        if ($a3.Handles - $a1.Handles -gt 2) { Fail 'R3b handles grew between recordings' }
        if ($a3.Gdi -gt $a1.Gdi -or $a3.User -gt $a1.User) { Fail 'R3b GDI/USER grew between recordings' }
        if ($cpu -gt 0) { Fail 'R3b CPU used at idle after the recording' }
        [void]$p.WaitForExit(12000)
        $new = @(Get-ChildItem $dir -Filter '*.mp4' -ErrorAction SilentlyContinue | Where-Object { $old -notcontains $_.FullName } | Sort-Object LastWriteTime)
        if ($new.Count -ne 2) { Fail "R3b expected two new MP4s in Videos\Pilox, found $($new.Count)" }
        foreach ($f in $new) {
            Write-Host "R3b file $($f.Name) $($f.Length) bytes"
            $ffp = Get-Command ffprobe -ErrorAction SilentlyContinue
            if ($ffp) {
                $o = & $ffp.Source -v error -select_streams v:0 -show_entries stream=codec_name,width,height:format=duration -of default=nw=1 $f.FullName
                $o | ForEach-Object { Write-Host "R3b ffprobe $_" }
            } else {
                $bytes = [System.IO.File]::ReadAllBytes($f.FullName)
                $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
                $ftyp = $ascii.Substring(4, 4) -eq 'ftyp'
                $moov = $ascii.Contains('moov'); $mdat = $ascii.Contains('mdat'); $avc = $ascii.Contains('avc1')
                Write-Host "R3b boxes ftyp=$ftyp moov=$moov mdat=$mdat avc1=$avc"
                if (-not ($ftyp -and $moov -and $mdat)) { Fail 'R3b the file is not a complete MP4' }
            }
            if ($f.Length -le 0) { Fail 'R3b empty MP4' }
        }
        $log = Get-PiloxLog $p
        $log | Where-Object { $_ -match 'record: |demo: pill' } | ForEach-Object { Write-Host "log: $_" }
        if (@($log | Where-Object { $_ -match 'failed|panic|demo: pill tap did not' }).Count -gt 0) { Fail 'error lines in the log' }
        Test-Input $p
    }
    if ($Probe) {
        # The listeners register after the start-up trim (about 5.5 s).
        $p = Start-Pilox $offsetArgs
        Start-Sleep -Seconds 8
        Stop-Pilox
        $hit = @(Get-PiloxLog $p | Where-Object { $_ -match 'notifications: probe' })
        if ($hit.Count -eq 0) { Fail 'G6 no probe line in the log' } else { Write-Host "G6 $($hit[0])" }
    }
}
finally {
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { exit 1 }
Write-Host 'system: PASS'
exit 0

# Phase 8 Deck gates, on loopback only (a LAN address raises the Windows Firewall prompt: an
# owner step). `--demo 45 --scenario deck` turns the Deck on at 7 s and off at 32 s; the test
# data folder receives the page address (deck-url.txt, test aid; never logged) and the uploads.
#   G3: one WebSocket client connected: working set <= 45 MB; after the Deck goes off the port
#       refuses connections, Pilox's own threads are back to the baseline and private bytes
#       within 1 MB of it.
#   G4: a wrong token, `..` in a path, percent-encoding, an absolute path or an absolute-form
#       target are refused; an upload named with a path is refused and writes nothing; an
#       upload over the cap is refused before its body; a good upload lands intact.
#   S (Step 9b; on Pilox Remote's socket since Remote Phase 5): Home's state comes once Home is
#       open and carries none of the classic Deck's keys; media commands are acked 200 (a
#       scripted run logs them instead of touching the owner's media), bad arguments 400, a
#       power action's first tap 202 (never a second), the classic Deck's own actions 404;
#       /art answers with its Cache-Control; a socket that closes gives its thread and handles
#       back; the classic page, its event stream, /info and every POST /api/* answer 404.
#       S4 and M4 compare settled handle counts (Get-SettledHandles: the lowest of 3 samples 0.5 s
#       apart, owner-approved 2026-12-14), same limits: Windows' short-lived handles stop flipping them.
#       M4 and R10 run five cycles and compare the lower of cycles 4 and 5 with their baseline cycle
#       (owner-approved 2026-12-19): a leak of one handle a cycle still fails, a Windows handle
#       spike in one cycle does not. A failed handle check prints the handle types that moved.
#   C (Step 9b): a second run turns the remote on and off three times (a Remote socket on Home
#       each time); handles after each off must not grow after the first cycle.
#   M (Step 9c, 9c-mirror-hd): screen mirroring on loopback: frame 1 at 720p and, on a still
#       desktop, frame 2 at 1080p (clamped to the monitor); 409 for a second viewer; 720p and
#       1080p FPS and working set while a test window animates the desktop; threads back after
#       each disconnect; 0 ms idle CPU after the last; 403 once Allow screen mirroring is off.
#       M4 in its own deckon run (the mirror run's 100 s mirror-off step leaves no room): one
#       warm-up session, then five connect / frame / disconnect cycles with threads back, handles,
#       private bytes and threads flat.
#   F (Step 9d; on Pilox Remote's socket since Remote Phase 5): Focus over the remote: start
#       25 min -> Home's state shows it active (1500 s, source pilox); no state for a few seconds
#       of running (no per-second spam); pause -> paused, remaining stable in a fresh socket's
#       state; resume; end -> inactive; 0 and 181 minutes refused (400); +5 min (the classic
#       Deck's) 404.
#   A (Step 9c-audio): the phone speaker on /ws/audio: the first message is the JSON header
#       (sampleRate > 0, 2 channels, 16 bits, pcMuted false); 409 for a second listener; threads back after each
#       disconnect, handles and private bytes flat across three cycles; 0 ms idle CPU after;
#       403 once Allow screen mirroring is off. Never `mute 1` (it would mute the owner's
#       speakers) and never a requirement that the PC is playing anything.
#   R5 (Remote Phase 2): the Home tab over /ws/remote in the deckon run: Home's state carries
#       the island (themes, theme, Game-Gate, hidden), Focus's length and the next reminder; the
#       song's lyrics come once after Home opens and never while another tab is open; Hide
#       Island, Game-Gate, theme and Focus round-trip into the state (each restored); seek,
#       volume, brightness and reminder done are acked but not run by a scripted run (the log
#       says so); malformed arguments 400; no POST route for these commands; a change made
#       while the phone is on another tab sends no Home state.
#   R6 (Remote Phase 3): the Control tab in a deckon run. The Control state is null; three 1 px
#       trackpad moves on /ws, then (only when the system's last-input time and the cursor did
#       not move) every allowlisted key, backspaces and typed text over `cmd`: ack 200 and the log
#       says "scripted run: not injected" by name or count, never the text; win-r, ctrl-alt-del,
#       0 or 65 backspaces and a control character 400; no POST route for keys; three trackpad
#       then Live Screen cycles: a JPEG each time, threads back to the baseline, handles flat;
#       0 ms CPU over 10 s afterwards; the last-input time and the cursor unchanged at the end.
#   R7 (Remote Phase 4A): the Apps tab in a deckon run. Its state carries outputs, mic, pinned
#       apps, mixer rows and the six macro ids; the per-app mixer starts with the first phone on
#       Apps and stops when it leaves (another tab, a closed socket); a change while the phone is
#       on Home sends no Apps state. Every macro is acked: keys "scripted run: not injected",
#       app actions "scripted run: not run", Sleep Display / Lock 202 (never a second tap).
#       Launch, mic, output, mixer volume / mute: acked, logged "not run". Catalog, add, move,
#       remove round-trip into the state and settings.json is unchanged (scripted runs never
#       save). Unknown keys / pids 404, malformed arguments 400, no POST routes; an icon is a PNG
#       behind the token. Three Apps <-> Home cycles: Pilox's own threads back to the baseline,
#       handles and all threads flat from cycle 2 (WASAPI's own worker threads may stay after the
#       first use); 0 ms CPU over 10 s after the socket closed. Phase 4A.2: the state also carries
#       the open windows and the Solo; mixer/solo, mixer/unsolo and win/focus are acked and logged
#       "not run" (a scripted run never mutes the owner's apps or moves the foreground); an
#       unlisted pid or window is 404.
#   R8 (Remote Phase 4B): the Transfer tab in a deckon run. Its state carries the folder label,
#       the upload cap and the received / shared lists. clip/send is acked and kept in the
#       scripted run's stand-in clipboard ("scripted run: not set"; the owner's clipboard
#       sequence number does not move), clip/pull returns it with LF line ends, 64 KB is taken,
#       one byte more is 413, NUL or blank 400; url/open of an https link is acked and logged
#       "not opened", file:, javascript:, ms-settings:, a user part, no host and a command 400. An
#       upload round-trips byte for byte, carries the Internet zone mark and reaches the state; a
#       second one with the same name is "(2)"; three files in one request are all saved; a path,
#       drive, UNC, device or colon name is 400 and writes nothing anywhere; an upload over the cap
#       is 413 before its body; a request cut off mid-body leaves none of its files. Uploads while
#       the phone is on Home send no Transfer state. Three Transfer <-> Home cycles: Pilox's own
#       threads back to the baseline, handles flat from cycle 2; 0 ms CPU over 10 s after the
#       socket closed. No text, link or file name in the log.
#   R9 (Remote Phases 4B.2-4B.3): Send to phone in a deckoffer run (the test folder's `offer`
#       files stand in for the picker). A phone on Home gets `offer` listing the 3 files (id, name
#       and size only, as the Transfer state lists them, which the page saves at once); `/file/<id>` round-trips byte for byte with the file's name; an
#       unknown, zero or non-numeric id is 404; a file deleted on the PC drops off when Transfer
#       opens again and its id is 404; Clear empties the list and its ids are 404; offered again,
#       the `offer` lists the 2 files under new ids, and they survive the remote going off and on (new ids, a new socket lists them). Three
#       Transfer <-> Home cycles: Pilox's own threads back to the baseline, handles flat from
#       cycle 2; 0 ms CPU over 10 s after the socket closed. No file name in the log.
#   R10 (Remote Phase 5B): the System tab in a deckon run. A phone on Home gets `cpu` (0..100)
#       within 5 s; no sampler runs before a phone opens System. System's state comes at once
#       with every card's key, then once a second from the sampler (CPU, thread count, network;
#       never GPU temperature), and no `cpu` while on System. Mute PC, Night Light and Keep Awake
#       round-trip into the state through the scripted run's stand-ins ("scripted run: not run");
#       bad flags 400, sys/dnd 404. reminder/add: 422 without a time or with a past one, 413 over
#       120 characters, 400 for a control character, 200 otherwise (a scripted run adds nothing;
#       the text is never logged). Power: first taps only, never a second: Restart and Shutdown
#       202, a malformed one 400; no power action runs. Leaving System stops the sampler (its child
#       process gone) and `cpu` comes back. Five System <-> Home cycles: Pilox's own threads back
#       to the baseline, handles flat from cycle 2, no sampler child left; 0 ms CPU over 10 s
#       after the socket closed (the pill's timer stops with it). An idle check that fails names
#       every thread that ran or exited by the module it started in (pilox.exe, ntdll's pool,
#       an injected DLL).
# No mirror touch and no trackpad button or wheel is ever sent; the only trackpad frames are 1 px
# moves in a scripted run, which injects nothing (R6 proves it before any key). Exit 1 on a failed
# gate, 2 when real user input invalidated the run.
param([switch]$Shots)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
. (Join-Path $PSScriptRoot 'handles.ps1')

$fail = $false
$invalid = $false
# Pilox Remote's protocol version (proto::VERSION).
$RemoteV = 9
$HelloMsg = '{"t":"hello","v":' + $RemoteV + '}'
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    $mine = $lines[$start..($lines.Count - 1)]
    # Each section's slice, kept by pid so a one-off failure can be traced after the run.
    $keep = Join-Path $script:Root 'target\deck_logs'
    New-Item -ItemType Directory -Force $keep | Out-Null
    $mine | Set-Content -Encoding utf8 (Join-Path $keep "pid-$($proc.Id).txt")
    return $mine
}

# A thread's Win32 start address (NtQueryInformationThread class 9), or a negative number when
# the thread cannot be opened. Reading it runs nothing in the target process.
if (-not ('PiloxThreadStart' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxThreadStart {
    [DllImport("kernel32.dll")] static extern IntPtr OpenThread(int access, bool inherit, int id);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("ntdll.dll")] static extern int NtQueryInformationThread(IntPtr h, int cls, out IntPtr info, int len, IntPtr ret);
    public static long Get(int tid) {
        IntPtr h = OpenThread(0x0040, false, tid);
        if (h == IntPtr.Zero) return -1;
        IntPtr a;
        int st = NtQueryInformationThread(h, 9, out a, IntPtr.Size, IntPtr.Zero);
        CloseHandle(h);
        return st == 0 ? a.ToInt64() : -2;
    }
}
'@
}
# CPU milliseconds and start address per thread id of $proc (to name the thread behind an
# idle-CPU failure; the 0 ms budget counts every thread in the process, Pilox's or not).
function Get-ThreadCpu($proc) {
    $proc.Refresh()
    $t = @{}
    foreach ($th in $proc.Threads) {
        try { $t[$th.Id] = [pscustomobject]@{ Cpu = $th.TotalProcessorTime.TotalMilliseconds; Start = [PiloxThreadStart]::Get($th.Id) } } catch {}
    }
    return $t
}
# Each thread that ran or exited between two Get-ThreadCpu samples, named by the module its start
# address lies in (pilox.exe: Pilox's own; ntdll.dll: a Windows pool worker; anything else: a
# system or injected DLL's thread).
function Show-ThreadCpuDelta([string]$Tag, $Before, $After, $proc) {
    $mods = @()
    try { $proc.Refresh(); $mods = @($proc.Modules | ForEach-Object { [pscustomobject]@{ N = $_.ModuleName; B = $_.BaseAddress.ToInt64(); E = $_.BaseAddress.ToInt64() + $_.ModuleMemorySize } }) } catch {}
    $name = {
        param($a)
        $m = $mods | Where-Object { $a -ge $_.B -and $a -lt $_.E } | Select-Object -First 1
        if ($m) { '{0}+0x{1:x}' -f $m.N, ($a - $m.B) } else { 'start {0}' -f $a }
    }
    foreach ($id in $After.Keys) {
        $d = [math]::Round($After[$id].Cpu - $(if ($Before.ContainsKey($id)) { $Before[$id].Cpu } else { 0 }))
        if ($d -gt 0) { Write-Host ("{0} thread {1} ({2}): {3} ms{4}" -f $Tag, $id, (& $name $After[$id].Start), $d, $(if ($Before.ContainsKey($id)) { '' } else { ' (new)' })) }
    }
    foreach ($id in $Before.Keys) {
        if (-not $After.ContainsKey($id)) { Write-Host ("{0} thread {1} ({2}) exited in the window" -f $Tag, $id, (& $name $Before[$id].Start)) }
    }
}
# The handle types whose counts differ between two Get-HandleTypes tables (after a failed handle
# check, to tell Windows' own handles from Pilox's).
function Show-HandleTypeDiff([string]$Tag, $A, $B) {
    $moved = @()
    foreach ($k in (@($A.Keys) + @($B.Keys) | Sort-Object -Unique)) {
        $x = if ($A.ContainsKey($k)) { $A[$k] } else { 0 }
        $y = if ($B.ContainsKey($k)) { $B[$k] } else { 0 }
        if ($x -ne $y) { $moved += ('{0} {1:+0;-0}' -f $k, ($y - $x)) }
    }
    Write-Host ("{0} handle types moved: {1}" -f $Tag, $(if ($moved.Count) { $moved -join ', ' } else { 'none' }))
}

# One raw request (the exact bytes, so nothing normalises the path); returns the status code.
function Send-Raw([int]$Port, [string]$Head, [byte[]]$Body = $null) {
    $c = New-Object System.Net.Sockets.TcpClient
    try {
        $c.Connect('127.0.0.1', $Port)
        $c.ReceiveTimeout = 5000
        $s = $c.GetStream()
        $b = [System.Text.Encoding]::ASCII.GetBytes($Head)
        $s.Write($b, 0, $b.Length)
        if ($Body) { $s.Write($Body, 0, $Body.Length) }
        $buf = New-Object byte[] 256
        $n = $s.Read($buf, 0, $buf.Length)
        $line = [System.Text.Encoding]::ASCII.GetString($buf, 0, $n)
        if ($line -match '^HTTP/1\.1 (\d{3})') { return [int]$Matches[1] }
        return 0
    } catch { return -1 } finally { $c.Close() }
}

# One raw request; returns the whole response as text (head and body).
function Send-RawText([int]$Port, [string]$Head, [string]$Body = '') {
    $c = New-Object System.Net.Sockets.TcpClient
    try {
        $c.Connect('127.0.0.1', $Port)
        $c.ReceiveTimeout = 5000
        $s = $c.GetStream()
        $b = [System.Text.Encoding]::ASCII.GetBytes($Head + $Body)
        $s.Write($b, 0, $b.Length)
        $ms = New-Object System.IO.MemoryStream
        $buf = New-Object byte[] 8192
        while (($n = $s.Read($buf, 0, $buf.Length)) -gt 0) { $ms.Write($buf, 0, $n) }
        return [System.Text.Encoding]::ASCII.GetString($ms.ToArray())
    } catch { return '' } finally { $c.Close() }
}

# A POST to /<token>/api/<path>: the classic Deck's control route, gone since Remote Phase 5
# (every one answers 404).
function Send-Post([int]$Port, [string]$Token, [string]$Path, [string]$Body = '') {
    $b = [System.Text.Encoding]::ASCII.GetBytes($Body)
    return Send-Raw $Port "POST /$Token/api/$Path HTTP/1.1`r`nHost: 127.0.0.1:$Port`r`nContent-Type: text/plain`r`nContent-Length: $($b.Length)`r`n`r`n" $b
}

# One multipart body of several files: $Parts is a list of @(name, bytes).
function Get-MultipartMany([string]$Boundary, $Parts) {
    $ms = New-Object System.IO.MemoryStream
    $enc = [System.Text.Encoding]::UTF8
    foreach ($pt in $Parts) {
        $h = $enc.GetBytes("--$Boundary`r`nContent-Disposition: form-data; name=`"file`"; filename=`"$($pt[0])`"`r`nContent-Type: application/octet-stream`r`n`r`n")
        $ms.Write($h, 0, $h.Length); $ms.Write($pt[1], 0, $pt[1].Length)
        $t = $enc.GetBytes("`r`n")
        $ms.Write($t, 0, $t.Length)
    }
    $e = $enc.GetBytes("--$Boundary--`r`n")
    $ms.Write($e, 0, $e.Length)
    return $ms.ToArray()
}
# POSTs a multipart body to /upload; returns @{ status; json } (json $null unless 200).
function Send-Upload([int]$Port, [string]$Token, [string]$Boundary, [byte[]]$Body) {
    $c = New-Object System.Net.Sockets.TcpClient
    try {
        $c.Connect('127.0.0.1', $Port)
        $c.ReceiveTimeout = 10000
        $s = $c.GetStream()
        $hd = [System.Text.Encoding]::ASCII.GetBytes("POST /$Token/upload HTTP/1.1`r`nHost: 127.0.0.1:$Port`r`nContent-Type: multipart/form-data; boundary=$Boundary`r`nContent-Length: $($Body.Length)`r`n`r`n")
        $s.Write($hd, 0, $hd.Length)
        $s.Write($Body, 0, $Body.Length)
        $ms = New-Object System.IO.MemoryStream
        $buf = New-Object byte[] 8192
        while (($n = $s.Read($buf, 0, $buf.Length)) -gt 0) { $ms.Write($buf, 0, $n) }
        $text = [System.Text.Encoding]::UTF8.GetString($ms.ToArray())
        $st = if ($text -match '^HTTP/1\.1 (\d{3})') { [int]$Matches[1] } else { 0 }
        $js = $null
        if ($st -eq 200) { try { $js = ($text -split "`r`n`r`n", 2)[1] | ConvertFrom-Json } catch { } }
        return @{ status = $st; json = $js }
    } catch { return @{ status = -1; json = $null } } finally { $c.Close() }
}
# A Transfer `cmd`: its ack (code 0 when none came; text for a Pull).
function Send-TransferCmd($m, [int]$Id, [string]$Op, [string]$Arg = $null, [int]$TimeoutMs = 4000) {
    $o = [ordered]@{ t = 'cmd'; id = $Id; op = $Op }
    if ($null -ne $Arg) { $o.arg = $Arg }
    Send-Text $m ($o | ConvertTo-Json -Compress)
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { break }
        if ($x.t -eq 'ack' -and $x.id -eq $Id) { return $x }
    }
    return [pscustomobject]@{ code = 0; text = $null }
}

function Get-Multipart([string]$Boundary, [string]$FileName, [byte[]]$Data) {
    $ms = New-Object System.IO.MemoryStream
    $enc = [System.Text.Encoding]::UTF8
    $h = $enc.GetBytes("--$Boundary`r`nContent-Disposition: form-data; name=`"file`"; filename=`"$FileName`"`r`nContent-Type: application/octet-stream`r`n`r`n")
    $ms.Write($h, 0, $h.Length); $ms.Write($Data, 0, $Data.Length)
    $t = $enc.GetBytes("`r`n--$Boundary--`r`n")
    $ms.Write($t, 0, $t.Length)
    return $ms.ToArray()
}

# Screen mirroring (Step 9c): a viewer that only acknowledges frames and asks for a size.
function Open-Mirror([int]$Port, [string]$Token) {
    $m = New-Object System.Net.WebSockets.ClientWebSocket
    $m.Options.SetRequestHeader('Origin', "http://127.0.0.1:$Port")
    try { [void]$m.ConnectAsync([Uri]"ws://127.0.0.1:$Port/$Token/ws/mirror", [Threading.CancellationToken]::None).Wait(5000) } catch { }
    return $m
}
# Remote Phase 3: the trackpad socket (5-byte binary frames) and one binary send.
function Open-Pad([int]$Port, [string]$Token) {
    $m = New-Object System.Net.WebSockets.ClientWebSocket
    $m.Options.SetRequestHeader('Origin', "http://127.0.0.1:$Port")
    try { [void]$m.ConnectAsync([Uri]"ws://127.0.0.1:$Port/$Token/ws", [Threading.CancellationToken]::None).Wait(5000) } catch { }
    return $m
}
function Send-Bin($m, [byte[]]$Bytes) {
    if ($m.State -eq 'Open') { [void]$m.SendAsync((New-Object System.ArraySegment[byte] (, $Bytes)), 'Binary', $true, [Threading.CancellationToken]::None).Wait(2000) }
}
# The system's last input time and the cursor position: any input (a person, or SendInput)
# changes the first.
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class PiloxInput {
    [StructLayout(LayoutKind.Sequential)] struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
    [StructLayout(LayoutKind.Sequential)] struct PT { public int X; public int Y; }
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO li);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out PT p);
    public static uint LastInput() { var li = new LASTINPUTINFO(); li.cbSize = 8; GetLastInputInfo(ref li); return li.dwTime; }
    public static string Cursor() { PT p; GetCursorPos(out p); return p.X + "," + p.Y; }
}
"@
# One whole binary message, or $null (closed, or nothing within the timeout: the socket is
# then aborted, so only the last read of a session may time out).
function Receive-Frame($m, [int]$TimeoutMs) {
    if ($m.State -ne 'Open') { return $null }
    $ms = New-Object System.IO.MemoryStream
    $buf = New-Object byte[] 262144
    $cts = New-Object System.Threading.CancellationTokenSource $TimeoutMs
    do {
        $t = $m.ReceiveAsync((New-Object System.ArraySegment[byte] (, $buf)), $cts.Token)
        try { $t.Wait() } catch { return $null }
        $r = $t.Result
        if ($r.MessageType -eq 'Close') { return $null }
        $ms.Write($buf, 0, $r.Count)
    } until ($r.EndOfMessage)
    return , $ms.ToArray()
}
function Send-Ack($m) {
    if ($m.State -eq 'Open') { [void]$m.SendAsync((New-Object System.ArraySegment[byte] (, [byte[]]@(1))), 'Binary', $true, [Threading.CancellationToken]::None).Wait(2000) }
}
function Send-Text($m, [string]$Text) {
    $b = [System.Text.Encoding]::UTF8.GetBytes($Text)
    if ($m.State -eq 'Open') { [void]$m.SendAsync((New-Object System.ArraySegment[byte] (, $b)), 'Text', $true, [Threading.CancellationToken]::None).Wait(2000) }
}
# The phone speaker (Step 9c-audio): a listener that never sends anything.
function Open-Audio([int]$Port, [string]$Token) {
    $m = New-Object System.Net.WebSockets.ClientWebSocket
    $m.Options.SetRequestHeader('Origin', "http://127.0.0.1:$Port")
    try { [void]$m.ConnectAsync([Uri]"ws://127.0.0.1:$Port/$Token/ws/audio", [Threading.CancellationToken]::None).Wait(5000) } catch { }
    return $m
}
# The first message of an audio session as text, or $null (closed, binary, or nothing in time).
function Receive-Header($m, [int]$TimeoutMs) {
    if ($m.State -ne 'Open') { return $null }
    $ms = New-Object System.IO.MemoryStream
    $buf = New-Object byte[] 4096
    $cts = New-Object System.Threading.CancellationTokenSource $TimeoutMs
    do {
        $t = $m.ReceiveAsync((New-Object System.ArraySegment[byte] (, $buf)), $cts.Token)
        try { $t.Wait() } catch { return $null }
        $r = $t.Result
        if ($r.MessageType -ne 'Text') { return $null }
        $ms.Write($buf, 0, $r.Count)
    } until ($r.EndOfMessage)
    return [System.Text.Encoding]::UTF8.GetString($ms.ToArray())
}
# Pilox Remote (Remote Phase 1): the phone app's socket; JSON text messages both ways.
function Open-Remote([int]$Port, [string]$Token) {
    $m = New-Object System.Net.WebSockets.ClientWebSocket
    $m.Options.SetRequestHeader('Origin', "http://127.0.0.1:$Port")
    try { [void]$m.ConnectAsync([Uri]"ws://127.0.0.1:$Port/$Token/ws/remote", [Threading.CancellationToken]::None).Wait(5000) } catch { }
    return $m
}
# The next Remote message as an object, or $null (closed, or nothing in time).
function Receive-Remote($m, [int]$TimeoutMs = 3000) {
    $t = Receive-Header $m $TimeoutMs
    if (-not $t) { return $null }
    try { return ($t | ConvertFrom-Json) } catch { return $null }
}
# Remote messages up to and including the first of type $T (anything a live PC pushed on its
# own before it is kept in the list); empty when none came in time.
function Read-RemoteUntil($m, [string]$T, [int]$TimeoutMs = 3000) {
    $out = @()
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { return @() }
        $out += , $x
        if ($x.t -eq $T) { return $out }
    }
    return @()
}
# Everything the PC sent up to now: a ping, then every message up to its pong (the socket's
# thread answers in order, so what T0 queued before is read first).
function Sync-Remote($m) {
    Send-Text $m '{"t":"ping"}'
    return @(Read-RemoteUntil $m 'pong')
}
# GET /<token>/file/<id>: the status, the response head and the body's bytes.
function Get-Download([int]$Port, [string]$Token, [string]$Id) {
    $c = New-Object System.Net.Sockets.TcpClient
    try {
        $c.Connect('127.0.0.1', $Port)
        $c.ReceiveTimeout = 5000
        $s = $c.GetStream()
        $b = [System.Text.Encoding]::ASCII.GetBytes("GET /$Token/file/$Id HTTP/1.1`r`nHost: 127.0.0.1:$Port`r`n`r`n")
        $s.Write($b, 0, $b.Length)
        $ms = New-Object System.IO.MemoryStream
        $buf = New-Object byte[] 65536
        $headEnd = -1; $len = 0; $head = ''
        while ($true) {
            $n = $s.Read($buf, 0, $buf.Length)
            if ($n -le 0) { break }
            $ms.Write($buf, 0, $n)
            if ($headEnd -lt 0) {
                # One char per byte, so the index is the byte offset.
                $txt = [System.Text.Encoding]::ASCII.GetString($ms.ToArray())
                $headEnd = $txt.IndexOf("`r`n`r`n")
                if ($headEnd -ge 0) {
                    $head = $txt.Substring(0, $headEnd)
                    if ($head -match '(?im)^Content-Length:\s*(\d+)') { $len = [long]$Matches[1] }
                }
            }
            if ($headEnd -ge 0 -and $ms.Length -ge $headEnd + 4 + $len) { break }
        }
        $status = if ($head -match '^HTTP/1\.1 (\d{3})') { [int]$Matches[1] } else { 0 }
        $body = New-Object byte[] $len
        if ($headEnd -ge 0 -and $len -gt 0) { [Array]::Copy($ms.ToArray(), $headEnd + 4, $body, 0, $len) }
        return @{ status = $status; head = $head; body = $body }
    } catch { return @{ status = -1; head = ''; body = (New-Object byte[] 0) } } finally { $c.Close() }
}
# The next `state` of tab $Tab (other messages a live PC pushed before it are skipped); $null
# when none came in time.
function Read-StateOf($m, [string]$Tab, [int]$TimeoutMs = 4000) {
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { return $null }
        if ($x.t -eq 'state' -and $x.tab -eq $Tab) { return $x }
    }
    return $null
}
# A Remote `cmd` on the Apps tab: its ack code (0 when none came) and, with $Pred, the first
# Apps state after it for which $Pred holds (or the first `catalog` with -Catalog).
function Send-AppsCmd($m, [int]$Id, [string]$Op, [string]$Arg = '', [scriptblock]$Pred = $null, [switch]$Catalog, [int]$TimeoutMs = 4000) {
    $o = [ordered]@{ t = 'cmd'; id = $Id; op = $Op }
    if ($Arg -ne '') { $o.arg = $Arg }
    Send-Text $m ($o | ConvertTo-Json -Compress)
    $code = 0; $data = $null
    $want = $Pred -or $Catalog
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until -and ($code -eq 0 -or ($want -and -not $data))) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { break }
        if ($x.t -eq 'ack' -and $x.id -eq $Id) { $code = $x.code; if ($code -ne 200) { break } }
        elseif ($Catalog -and $x.t -eq 'catalog') { $data = $x.data }
        elseif ($Pred -and $x.t -eq 'state' -and $x.tab -eq 'apps' -and (& $Pred $x.data)) { $data = $x.data }
    }
    return @{ code = $code; data = $data }
}
# A Remote `cmd`: its ack code (0 when none came) and, with $Pred, the first Home state after
# it for which $Pred holds.
function Send-HomeCmd($m, [int]$Id, [string]$Op, [string]$Arg = '', [scriptblock]$Pred = $null, [int]$TimeoutMs = 3000) {
    $o = [ordered]@{ t = 'cmd'; id = $Id; op = $Op }
    if ($Arg -ne '') { $o.arg = $Arg }
    Send-Text $m ($o | ConvertTo-Json -Compress)
    $code = 0; $data = $null
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until -and ($code -eq 0 -or ($Pred -and -not $data))) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { break }
        if ($x.t -eq 'ack' -and $x.id -eq $Id) { $code = $x.code }
        elseif ($Pred -and $x.t -eq 'state' -and $x.tab -eq 'home' -and (& $Pred $x.data)) { $data = $x.data }
    }
    return @{ code = $code; data = $data }
}
# A Remote `cmd` on the System tab: its ack code (0 when none came) and, with $Pred, the first
# System state after it for which $Pred holds.
function Send-SystemCmd($m, [int]$Id, [string]$Op, [string]$Arg = '', [scriptblock]$Pred = $null, [int]$TimeoutMs = 3000) {
    $o = [ordered]@{ t = 'cmd'; id = $Id; op = $Op }
    if ($Arg -ne '') { $o.arg = $Arg }
    Send-Text $m ($o | ConvertTo-Json -Compress)
    $code = 0; $data = $null
    $until = (Get-Date).AddMilliseconds($TimeoutMs)
    while ((Get-Date) -lt $until -and ($code -eq 0 -or ($Pred -and $code -eq 200 -and -not $data))) {
        $x = Receive-Remote $m ([math]::Max(50, [int]($until - (Get-Date)).TotalMilliseconds))
        if (-not $x) { break }
        if ($x.t -eq 'ack' -and $x.id -eq $Id) { $code = $x.code }
        elseif ($Pred -and $x.t -eq 'state' -and $x.tab -eq 'system' -and (& $Pred $x.data)) { $data = $x.data }
    }
    return @{ code = $code; data = $data }
}
# The telemetry sampler's child processes (`pilox.exe --sampler`) of $proc.
function Get-SamplerChild($proc) {
    return @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id)" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -like '*--sampler*' })
}
function Test-AudioHeader([string]$h) {
    if (-not $h) { return $false }
    try { $j = $h | ConvertFrom-Json } catch { return $false }
    # Plain /ws/audio (no ?mute=1) must leave the PC's speakers alone.
    return ($j.sampleRate -gt 0 -and $j.channels -eq 2 -and $j.bits -eq 16 -and $j.pcMuted -eq $false)
}
# Closes as a browser does: the Close frame out, then read (and drop) whatever the server still
# sends until its own Close. Not CloseAsync: Windows PowerShell's CloseAsync throws on a frame
# already on the wire and aborts the socket, and a server still writing then ends with "send"
# instead of "closed" (14 of 120 animated mirror cycles, 2026-12-19).
function Close-Mirror($m) {
    if ($m.State -eq 'Open') {
        try {
            [void]$m.CloseOutputAsync('NormalClosure', 'done', [Threading.CancellationToken]::None).Wait(3000)
            $buf = New-Object byte[] 65536
            $cts = New-Object System.Threading.CancellationTokenSource 3000
            while ($m.State -eq 'CloseSent') {
                $r = $m.ReceiveAsync((New-Object System.ArraySegment[byte] (, $buf)), $cts.Token)
                $r.Wait()
                if ($r.Result.MessageType -eq 'Close') { break }
            }
        } catch { }
    }
    $m.Dispose()
}
# After a disconnect: reaps the finished connection thread (admitting a request joins it), then
# waits up to 20 s for Pilox's own threads to be back at `$Threads` and private bytes to come back
# within `$Slack` MB of `$Base` (the GPU driver frees a finished session's memory asynchronously,
# seconds later, and keeps a one-time cache, so the slack is not zero); returns the ms.
# The process's handle count once Windows' own short-lived handles (thread-pool workers, RPC,
# a socket still closing) have had time to go: the lowest of 3 samples 0.5 s apart. A leaked
# handle never goes away, so a limit checked with this is exactly as strict as before.
function Get-SettledHandles($proc) {
    $min = [int]::MaxValue
    foreach ($i in 1..3) {
        if ($i -gt 1) { Start-Sleep -Milliseconds 500 }
        $h = (Get-PiloxSample $proc).Handles
        if ($h -lt $min) { $min = $h }
    }
    return $min
}
function Wait-MirrorGone($proc, [int]$Port, [string]$Token, [int]$Threads, [double]$Base, [double]$Slack = 16) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Sleep -Milliseconds 600
    do {
        [void](Send-Raw $Port "GET /$Token/manifest.webmanifest HTTP/1.1`r`nHost: 127.0.0.1:$Port`r`n`r`n")
        Start-Sleep -Milliseconds 400
        if ((Get-OwnThreadCount $proc) -eq $Threads -and (Get-PiloxSample $proc).PrivateMB - $Base -le $Slack) { break }
    } while ($sw.ElapsedMilliseconds -lt 20000)
    # Then until two samples 1 s apart agree within 0.2 MB.
    $prev = (Get-PiloxSample $proc).PrivateMB
    do {
        Start-Sleep -Milliseconds 1000
        $now = (Get-PiloxSample $proc).PrivateMB
        $flat = [math]::Abs($now - $prev) -le 0.2
        $prev = $now
    } while (-not $flat -and $sw.ElapsedMilliseconds -lt 25000)
    return $sw.ElapsedMilliseconds
}
# A small test window that changes colour every few ms for $Seconds, in its own hidden PowerShell,
# so the desktop animates while frame rates are measured. Topmost, never activated, no input sent.
function Start-Animator([int]$Seconds) {
    $screen = Join-Path $PSScriptRoot 'screen.ps1'
    $code = @"
. '$screen'
`$f = New-Object System.Windows.Forms.Form
`$f.FormBorderStyle = 'None'; `$f.StartPosition = 'Manual'; `$f.ShowInTaskbar = `$false
[PiloxScreen]::ShowTopmostNoActivate(`$f.Handle, 40, 300, 480, 270)
`$sw = [Diagnostics.Stopwatch]::StartNew(); `$i = 0
while (`$sw.ElapsedMilliseconds -lt $($Seconds * 1000)) {
    `$i++; `$f.BackColor = [System.Drawing.Color]::FromArgb((`$i * 7) % 256, (`$i * 13) % 256, (`$i * 29) % 256)
    `$f.Refresh(); [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 5
}
`$f.Close()
"@
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($code))
    return Start-Process powershell -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $enc) -WindowStyle Hidden -PassThru
}
function Test-Jpeg([byte[]]$b) {
    return ($null -ne $b -and $b.Length -gt 4 -and $b[0] -eq 0xFF -and $b[1] -eq 0xD8 -and $b[$b.Length - 2] -eq 0xFF -and $b[$b.Length - 1] -eq 0xD9)
}
# Width and height from the JPEG's SOF marker (0, 0 when not found).
function Get-JpegSize([byte[]]$b) {
    if (-not (Test-Jpeg $b)) { return @(0, 0) }
    $i = 2
    while ($i + 9 -lt $b.Length) {
        if ($b[$i] -ne 0xFF) { return @(0, 0) }
        $mk = $b[$i + 1]; $len = $b[$i + 2] * 256 + $b[$i + 3]
        if ($mk -ge 0xC0 -and $mk -le 0xC3) { return @(($b[$i + 7] * 256 + $b[$i + 8]), ($b[$i + 5] * 256 + $b[$i + 6])) }
        $i += 2 + $len
    }
    return @(0, 0)
}

$offsetArgs = @(Get-OffsetArgs)
$settings = '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off", "deck": { "address": "127.0.0.1", "upload_cap_mb": 1 }, "launcher": [ { "name": "Gate test", "target": "pilox-gate-never-run" } ] }'
$restore = Use-DefaultSettings $settings
$ws = $null
try {
    $p = Start-Pilox ($offsetArgs + @('--demo', '45', '--scenario', 'deck'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 6
    $own0 = Get-OwnThreadCount $p; $s0 = Get-PiloxSample $p
    Write-Host ("baseline @6s (Deck off): pilox threads {0}, private {1} MB, working set {2} MB, handles {3}" -f $own0, $s0.PrivateMB, $s0.WorkingSetMB, $s0.Handles)
    & $at 9
    $urlFile = Join-Path $script:TestDataDir 'deck-url.txt'
    if (-not (Test-Path $urlFile)) { throw 'the Deck did not start (no deck-url.txt)' }
    $url = (Get-Content $urlFile -Raw).Trim()
    if ($url -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { throw "unexpected page address shape" }
    $port = [int]$Matches[1]; $token = $Matches[2]
    Write-Host "Deck listening on 127.0.0.1:$port (token: 32 hex characters, not printed)"
    # Bound to loopback only: the same port on this PC's LAN addresses must refuse a connection
    # (the listener table is not readable from this test shell, so the check is functional).
    $lan = @([System.Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces() |
        Where-Object { $_.OperationalStatus -eq 'Up' } |
        ForEach-Object { $_.GetIPProperties().UnicastAddresses } |
        Where-Object { $_.Address.AddressFamily -eq 'InterNetwork' -and -not [System.Net.IPAddress]::IsLoopback($_.Address) } |
        ForEach-Object { $_.Address.ToString() })
    foreach ($ip in $lan) {
        $t = New-Object System.Net.Sockets.TcpClient
        $open = $false
        try { $open = $t.ConnectAsync($ip, $port).Wait(1500) } catch { $open = $false } finally { $t.Close() }
        Write-Host ("LAN address {0}:{1} refuses the Deck: {2}" -f $ip, $port, (-not $open))
        if ($open) { Fail "the Deck answers on $ip (bound wider than 127.0.0.1)" }
    }
    if ($lan.Count -eq 0) { Write-Host 'no LAN address to probe (loopback binding not cross-checked)' }

    # One phone: a WebSocket client (it never sends a trackpad frame).
    $ws = New-Object System.Net.WebSockets.ClientWebSocket
    $ws.Options.SetRequestHeader('Origin', "http://127.0.0.1:$port")
    $ws.ConnectAsync([Uri]"ws://127.0.0.1:$port/$token/ws", [Threading.CancellationToken]::None).Wait(5000) | Out-Null
    Write-Host "WebSocket state: $($ws.State)"
    if ($ws.State -ne 'Open') { Fail 'G3 the WebSocket client could not connect' }
    & $at 12
    $s1 = Get-PiloxSample $p; $own1 = Get-OwnThreadCount $p
    Write-Host ("G3 one client connected @12s: working set {0} MB (limit 45), private {1} MB, pilox threads {2}" -f $s1.WorkingSetMB, $s1.PrivateMB, $own1)
    if ($s1.WorkingSetMB -gt 45) { Fail "G3 working set $($s1.WorkingSetMB) MB > 45 MB" }

    # G4: requests that must be refused, and ones that must work.
    $h = "Host: 127.0.0.1:$port`r`nConnection: close`r`n"
    $wrong = ('f' * 32)
    $cases = @(
        @('page with the token', "GET /$token/ HTTP/1.1`r`n$h`r`n", 200),
        @('manifest with the token', "GET /$token/manifest.webmanifest HTTP/1.1`r`n$h`r`n", 200),
        @('wrong token', "GET /$wrong/ HTTP/1.1`r`n$h`r`n", 404),
        @('PIN page without a token', "GET / HTTP/1.1`r`n$h`r`n", 200),
        @('a route without the token', "GET /manifest.webmanifest HTTP/1.1`r`n$h`r`n", 404),
        @('pairing by GET', "GET /pair HTTP/1.1`r`n$h`r`n", 404),
        @('token one character short', "GET /$($token.Substring(1))/ HTTP/1.1`r`n$h`r`n", 404),
        @('.. in the path', "GET /$token/../$token/ HTTP/1.1`r`n$h`r`n", 400),
        @('.. after a route', "GET /$token/file/../../win.ini HTTP/1.1`r`n$h`r`n", 400),
        @('percent-encoded ..', "GET /$token/%2e%2e/x HTTP/1.1`r`n$h`r`n", 400),
        @('absolute Windows path', "GET /C:/Windows/win.ini HTTP/1.1`r`n$h`r`n", 400),
        @('backslash path', "GET /$token/file/..\..\x HTTP/1.1`r`n$h`r`n", 400),
        @('absolute-form target', "GET http://127.0.0.1:$port/$token/ HTTP/1.1`r`n$h`r`n", 400),
        @('empty segment', "GET //$token/ HTTP/1.1`r`n$h`r`n", 400),
        @('unshared file id', "GET /$token/file/0 HTTP/1.1`r`n$h`r`n", 404),
        @('method not allowed', "PUT /$token/upload HTTP/1.1`r`n$h`r`n", 405),
        @('chunked body', "POST /$token/upload HTTP/1.1`r`n${h}Transfer-Encoding: chunked`r`n`r`n", 501),
        @('upload over the 1 MB cap', "POST /$token/upload HTTP/1.1`r`n${h}Content-Type: multipart/form-data; boundary=x`r`nContent-Length: 3145728`r`n`r`n", 413)
    )
    foreach ($c in $cases) {
        $got = Send-Raw $port $c[1]
        $ok = ($got -eq $c[2])
        Write-Host ("G4 {0}: {1} (want {2}) {3}" -f $c[0], $got, $c[2], $(if ($ok) { 'ok' } else { 'WRONG' }))
        if (-not $ok) { Fail "G4 $($c[0]) answered $got, want $($c[2])" }
    }
    $uploads = Join-Path $script:TestDataDir 'uploads'
    $data = New-Object byte[] 70000
    (New-Object System.Random 7).NextBytes($data)
    $bnd = '----PiloxGate7MA4YWxkTrZu0gW'
    foreach ($u in @(@('path in the name', '..\\evil.txt', 400), @('device name', 'CON.txt', 400), @('good upload', 'gate photo.jpg', 200))) {
        $body = Get-Multipart $bnd $u[1] $data
        $head = "POST /$token/upload HTTP/1.1`r`n${h}Content-Type: multipart/form-data; boundary=$bnd`r`nContent-Length: $($body.Length)`r`n`r`n"
        $got = Send-Raw $port $head $body
        Write-Host ("G4 upload {0}: {1} (want {2})" -f $u[0], $got, $u[2])
        if ($got -ne $u[2]) { Fail "G4 upload $($u[0]) answered $got, want $($u[2])" }
    }
    $files = @(Get-ChildItem $uploads -File -ErrorAction SilentlyContinue)
    Write-Host ("uploads folder: {0} file(s): {1}" -f $files.Count, (($files | ForEach-Object { $_.Name }) -join ', '))
    if ($files.Count -ne 1 -or $files[0].Name -ne 'gate photo.jpg') { Fail 'G4 the uploads folder does not hold exactly the good upload' }
    elseif (-not ([System.Linq.Enumerable]::SequenceEqual([byte[]][System.IO.File]::ReadAllBytes($files[0].FullName), $data))) { Fail 'G4 the uploaded bytes differ' }
    if (Test-Path (Join-Path $script:TestDataDir 'evil.txt')) { Fail 'G4 a file was written outside the uploads folder' }

    # Step 9b, on Pilox Remote's socket: Home's state, the controls, the artwork, a socket's
    # clean-up, and the classic Deck's routes gone.
    $thrBefore = Get-OwnThreadCount $p; $hBefore = Get-SettledHandles $p
    $sr = Open-Remote $port $token
    Send-Text $sr $HelloMsg
    $null = @(Read-RemoteUntil $sr 'welcome')
    Send-Text $sr '{"t":"sub","tab":"home"}'
    $hs = Read-StateOf $sr 'home'
    $hd = if ($hs) { $hs.data } else { $null }
    $left = @('ask', 'apps', 'recording', 'widgets' | Where-Object { $hd -and $hd.PSObject.Properties.Name -contains $_ })
    Write-Host ("S1 Home state on the socket: {0}; island {1}; focus {2}; classic Deck keys left: {3}" -f [bool]$hd, [bool]$hd.island, [bool]$hd.focus, $(if ($left.Count) { $left -join ',' } else { 'none' }))
    if (-not $hd -or -not $hd.island -or -not $hd.focus) { Fail 'S1 no Home state (or it lacks the island and Focus)' }
    if ($left.Count) { Fail "S1 Home's state still carries the classic Deck's $($left -join ', ')" }
    Start-Sleep -Milliseconds 300
    $thrOpen = Get-OwnThreadCount $p
    $cmds = @(
        @('media play/pause', 'media/play-pause', '', 200),
        @('media next', 'media/next', '', 200),
        @('media previous', 'media/previous', '', 200),
        @('volume 250', 'volume', '250', 400),
        @('power lock, first tap', 'power/lock', '', 202),
        @('unknown control', 'nope', '', 404),
        @('classic seek +10 s', 'seek', '10', 404),
        @('classic launch', 'launch', '0', 404),
        @('classic widget pin', 'widget', '0', 404),
        @('classic record', 'record/start', '', 404),
        @('classic AI allow', 'ai/allow', '1', 404)
    )
    $sid = 100
    foreach ($c in $cmds) {
        $sid++
        $r = Send-HomeCmd $sr $sid $c[1] $c[2]
        Write-Host ("S2 cmd {0}: {1} (want {2})" -f $c[0], $r.code, $c[3])
        if ($r.code -ne $c[3]) { Fail "S2 $($c[0]) answered $($r.code), want $($c[3])" }
    }
    $wrongWs = Send-Raw $port "GET /$wrong/ws/remote HTTP/1.1`r`n$h`r`n"
    Write-Host "S2 the socket with a wrong token: $wrongWs (want 404)"
    if ($wrongWs -ne 404) { Fail 'S2 a wrong token reached the Remote socket' }
    $retired = @(
        @('classic page', "GET /$token/classic HTTP/1.1`r`n$h`r`n"),
        @('event stream', "GET /$token/events HTTP/1.1`r`n$h`r`n"),
        @('info', "GET /$token/info HTTP/1.1`r`n$h`r`n"),
        @('POST media/next', "POST /$token/api/media/next HTTP/1.1`r`n${h}Content-Length: 0`r`n`r`n"),
        @('POST power/lock', "POST /$token/api/power/lock HTTP/1.1`r`n${h}Content-Length: 0`r`n`r`n")
    )
    foreach ($c in $retired) {
        $got = Send-Raw $port $c[1]
        Write-Host ("S5 retired {0}: {1} (want 404)" -f $c[0], $got)
        if ($got -ne 404) { Fail "S5 the retired $($c[0]) answered $got" }
    }
    $art = Send-RawText $port "GET /$token/art?v=1 HTTP/1.1`r`n$h`r`n"
    $artStatus = if ($art -match '^HTTP/1\.1 (\d{3})') { [int]$Matches[1] } else { 0 }
    $artCache = if ($art -match "Cache-Control: ([^`r]*)") { $Matches[1] } else { '' }
    Write-Host ("S3 /art?v=1: {0}, Cache-Control: {1}" -f $artStatus, $artCache)
    if (-not (($artStatus -eq 404 -and $artCache -eq 'no-store') -or ($artStatus -eq 200 -and $artCache -eq 'private, max-age=31536000, immutable'))) { Fail 'S3 the art route answered with the wrong status or Cache-Control' }
    $artBad = Send-Raw $port "GET /$token/art?x=1 HTTP/1.1`r`n$h`r`n"
    Write-Host "S3 /art with another query: $artBad (want 400)"
    if ($artBad -ne 400) { Fail 'S3 the art route took another query' }
    $null = Sync-Remote $sr
    $sr.CloseAsync('NormalClosure', 'done', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
    $sr.Dispose(); $sr = $null
    Start-Sleep -Milliseconds 600
    # A finished connection's thread handle is released when the next connection is admitted.
    [void](Send-Raw $port "GET /$token/manifest.webmanifest HTTP/1.1`r`n$h`r`n")
    Start-Sleep -Milliseconds 300
    $thrAfter = Get-OwnThreadCount $p; $hAfter = Get-SettledHandles $p
    Write-Host ("S4 socket clean-up: pilox threads {0} before, {1} open, {2} after close; settled handles {3} before, {4} after" -f $thrBefore, $thrOpen, $thrAfter, $hBefore, $hAfter)
    if ($thrOpen -le $thrBefore) { Fail 'S4 the socket had no thread of its own' }
    if ($thrAfter -gt $thrBefore) { Fail 'S4 the socket thread outlived its phone' }
    if ($hAfter -gt $hBefore + 2) { Fail "S4 handles grew by $($hAfter - $hBefore) after the socket closed" }

    # Step 9a: the PIN (read from the test profile's deck.key, never printed) trades for the
    # page address; five wrong PINs lock pairing (429) and replace the PIN; the token stays.
    $keyFile = Join-Path $script:TestDataDir 'deck.key'
    $key = if (Test-Path $keyFile) { Get-Content $keyFile -Raw | ConvertFrom-Json } else { $null }
    if (-not $key) { Fail 'P1 no deck.key in the test profile' }
    else {
        if ($key.token -ne $token) { Fail 'P1 deck.key holds another token than the page address' }
        $pin = [string]$key.pin
        function Send-Pin([string]$digits) {
            $b = [System.Text.Encoding]::ASCII.GetBytes($digits)
            return Send-Raw $port "POST /pair HTTP/1.1`r`n${h}Content-Type: text/plain`r`nContent-Length: $($b.Length)`r`n`r`n" $b
        }
        $bad = if ($pin -eq '000000') { '111111' } else { '000000' }
        $pairs = @(, @('good PIN', $pin, 200))
        for ($i = 1; $i -le 4; $i++) { $pairs += , @("wrong PIN $i", $bad, 401) }
        $pairs += , @('wrong PIN 5 (locks)', $bad, 429)
        $pairs += , @('good PIN while locked', $pin, 429)
        foreach ($c in $pairs) {
            $got = Send-Pin $c[1]
            Write-Host ("P1 pair {0}: {1} (want {2})" -f $c[0], $got, $c[2])
            if ($got -ne $c[2]) { Fail "P1 pair $($c[0]) answered $got, want $($c[2])" }
        }
        $key2 = Get-Content $keyFile -Raw | ConvertFrom-Json
        $rotated = ($key2.pin -ne $pin) -and ($key2.pin -match '^\d{6}$')
        Write-Host "P1 after the lockout: PIN replaced: $rotated; token kept: $($key2.token -eq $token)"
        if (-not $rotated) { Fail 'P1 the PIN was not replaced after the lockout' }
        if ($key2.token -ne $token) { Fail 'P1 the token changed with the PIN' }
    }

    # Remote Phase 1. R1: the Pilox Remote shell and its files exist only behind the token,
    # and revalidate with 304. R2: the socket answers
    # hello, sends a tab's state only after the phone opens that tab, answers ping and refuses
    # an unknown command. R3: three sockets opened and closed give their threads and handles
    # back. R4 (after the demo's Regenerate at 30 s): the open socket is told `bye unpaired`.
    $shell = Send-RawText $port "GET /$token/ HTTP/1.1`r`n$h`r`n"
    $etag = if ($shell -match '(?m)^ETag: (".+")\r?$') { $Matches[1] } else { '' }
    $okShell = ($shell -match '^HTTP/1\.1 200') -and ($shell -match "manifest-src 'self'") -and ($shell -match '<title>Pilox Remote</title>')
    $fresh = Send-Raw $port "GET /$token/ HTTP/1.1`r`n${h}If-None-Match: $etag`r`n`r`n"
    $files = @{}
    foreach ($f in 'manifest.webmanifest', 'sw.js', 'icon-192.png', 'icon-512.png') {
        $files[$f] = Send-Raw $port "GET /$token/$f HTTP/1.1`r`n$h`r`n"
    }
    $bare = Send-Raw $port "GET /manifest.webmanifest HTTP/1.1`r`n$h`r`n"
    Write-Host ("R1 shell 200 with its policy: {0}; 304 when current: {1}; files {2}; manifest without the token: {3} (want 404)" -f $okShell, $fresh, (($files.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ' '), $bare)
    if (-not $okShell) { Fail 'R1 the Remote shell is missing or lacks its policy' }
    if ($fresh -ne 304) { Fail "R1 a current shell answered $fresh, want 304" }
    foreach ($kv in $files.GetEnumerator()) { if ($kv.Value -ne 200) { Fail "R1 /$($kv.Name) answered $($kv.Value)" } }
    if ($bare -ne 404) { Fail "R1 the manifest without the token answered $bare" }

    Start-Sleep -Milliseconds 300
    $thrR0 = Get-OwnThreadCount $p; $hR0 = (Get-PiloxSample $p).Handles
    $rem = Open-Remote $port $token
    Send-Text $rem $HelloMsg
    $wel = Receive-Remote $rem
    Send-Text $rem '{"t":"sub","tab":"apps"}'
    $apps = Read-StateOf $rem 'apps'
    Send-Text $rem '{"t":"sub","tab":"home"}'
    $homeSt = Read-StateOf $rem 'home'
    # Home also brings the song's lyrics (Remote Phase 2) before the answer to the ping.
    Send-Text $rem '{"t":"ping"}'
    $pong = @(Read-RemoteUntil $rem 'pong') | Select-Object -Last 1
    Send-Text $rem '{"t":"cmd","id":3,"op":"no/such"}'
    $ack = @(Read-RemoteUntil $rem 'ack') | Select-Object -Last 1
    $okWel = $wel -and $wel.t -eq 'welcome' -and $wel.v -eq $RemoteV
    $okApps = $apps -and $apps.t -eq 'state' -and $apps.tab -eq 'apps' -and $apps.data -and ($apps.data.PSObject.Properties.Name -contains 'macros')
    $okHome = $homeSt -and $homeSt.t -eq 'state' -and $homeSt.tab -eq 'home' -and $homeSt.data -and ($homeSt.data.PSObject.Properties.Name -contains 'volume')
    $okPong = $pong -and $pong.t -eq 'pong'
    $okAck = $ack -and $ack.t -eq 'ack' -and $ack.id -eq 3 -and $ack.code -eq 404
    Write-Host ("R2 socket {0}: welcome {1}; apps state (Apps data) {2}; home state (snapshot) {3}; pong {4}; unknown command 404 {5}" -f $rem.State, $okWel, $okApps, $okHome, $okPong, $okAck)
    if (-not ($okWel -and $okApps -and $okHome -and $okPong -and $okAck)) { Fail 'R2 the Remote socket did not answer as the protocol says' }
    $thrR1 = Get-OwnThreadCount $p
    $cyc = @()
    for ($i = 1; $i -le 3; $i++) {
        $c = Open-Remote $port $token
        Send-Text $c $HelloMsg
        $w = Receive-Remote $c
        if (-not ($w -and $w.t -eq 'welcome')) { Fail "R3 cycle $i got no welcome" }
        $c.CloseAsync('NormalClosure', 'bye', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
        $c.Dispose()
        Start-Sleep -Milliseconds 400
        $cyc += , @((Get-OwnThreadCount $p), (Get-PiloxSample $p).Handles)
    }
    Write-Host ("R3 threads with one socket {0} (before {1}); after each of 3 open/close cycles: {2}" -f $thrR1, $thrR0, (($cyc | ForEach-Object { "threads $($_[0]) handles $($_[1])" }) -join '; '))
    foreach ($c in $cyc) { if ($c[0] -gt $thrR1) { Fail "R3 a closed socket left a thread ($($c[0]) > $thrR1)" } }
    if ($cyc[2][1] -gt $cyc[0][1] + 2) { Fail "R3 handles grew across cycles ($($cyc[0][1]) -> $($cyc[2][1]))" }

    if ($Shots) { & $at 25; Save-IslandShot 'deck_tab' }
    & $at 28
    $ws.CloseAsync('NormalClosure', 'done', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
    $ws.Dispose(); $ws = $null
    # A phone on Home also gets the CPU pill's `cpu` every 2 s (Remote Phase 5B): skip them.
    $bye = @(Read-RemoteUntil $rem 'bye' 4000) | Select-Object -Last 1
    $okBye = $bye -and $bye.t -eq 'bye' -and $bye.reason -eq 'unpaired'
    Write-Host ("R4 after Regenerate the open Remote socket is told: {0} (want bye unpaired)" -f $(if ($bye) { "$($bye.t) $($bye.reason)" } else { 'nothing' }))
    if (-not $okBye) { Fail 'R4 Regenerate did not tell the Remote socket it is unpaired' }
    $rem.Dispose(); $rem = $null
    # The demo presses Regenerate at 30 s: the old token is refused at once, the new one works.
    & $at 31
    $url2 = (Get-Content $urlFile -Raw).Trim()
    $token2 = if ($url2 -match '/([0-9a-f]{32})/$') { $Matches[1] } else { '' }
    $oldGet = Send-Raw $port "GET /$token/manifest.webmanifest HTTP/1.1`r`n$h`r`n"
    $newGet = Send-Raw $port "GET /$token2/manifest.webmanifest HTTP/1.1`r`n$h`r`n"
    $key3 = Get-Content $keyFile -Raw | ConvertFrom-Json
    Write-Host ("P2 after Regenerate: new token differs: {0}; old token {1} (want 404); new token {2} (want 200); deck.key updated: {3}" -f ($token2 -and $token2 -ne $token), $oldGet, $newGet, ($key3.token -eq $token2))
    if (-not $token2 -or $token2 -eq $token) { Fail 'P2 Regenerate did not change the token' }
    if ($oldGet -ne 404) { Fail "P2 the old token answered $oldGet after Regenerate" }
    if ($newGet -ne 200) { Fail "P2 the new token answered $newGet" }
    if ($key3.token -ne $token2 -or $key3.pin -eq $key2.pin) { Fail 'P2 deck.key was not rotated (token and PIN)' }
    # The demo turns the Deck off at 32 s.
    & $at 37
    $own2 = Get-OwnThreadCount $p; $s2 = Get-PiloxSample $p
    $refused = (Send-Raw $port "GET /$token/ HTTP/1.1`r`n$h`r`n") -eq -1
    Write-Host ("G3 after off @37s: port refuses connections: {0}; pilox threads {1} (baseline {2}); private {3} MB (baseline {4}); handles {5} (baseline {6})" -f $refused, $own2, $own0, $s2.PrivateMB, $s0.PrivateMB, $s2.Handles, $s0.Handles)
    if (-not $refused) { Fail 'G3 the port still accepts connections after the Deck went off' }
    if ($own2 -ne $own0) { Fail "G3 Pilox threads $own2 after off, baseline $own0" }
    if ($s2.PrivateMB - $s0.PrivateMB -gt 1.0) { Fail ("G3 private bytes {0} MB above the baseline" -f [math]::Round($s2.PrivateMB - $s0.PrivateMB, 2)) }
    if (Test-Path $urlFile) { Fail 'the page address file outlived the Deck' }
    if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
    $log = Get-PiloxLog $p
    foreach ($w in 'deck: listening port=', 'deck: phone connected', 'deck: upload files=1', 'deck: phone disconnected', 'deck: stopped') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    if (@($log | Where-Object { $_ -match $token -or ($token2 -and $_ -match $token2) -or $_ -match 'gate photo' -or $_ -match 'evil' }).Count -gt 0) { Fail 'the token or a file name is in the log' }
    if ($key -and @($log | Where-Object { $_ -match "\b$($key.pin)\b" -or ($key3 -and $_ -match "\b$($key3.pin)\b") }).Count -gt 0) { Fail 'a PIN is in the log' }
    foreach ($w in 'deck: pairing locked, new PIN', 'deck: key regenerated') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    foreach ($w in 'deck: remote connected', 'deck: remote disconnected', '(scripted run: not run)') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $bad = @($log | Where-Object { $_ -match 'failed|panic' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the log' }
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; $invalid = $true }

    # C: three on/off cycles; handles after each off (a Remote socket is on Home during each on).
    $p = Start-Pilox ($offsetArgs + @('--demo', '34', '--scenario', 'deckcycle'))
    $t0 = Get-Date
    & $at 7
    $c0 = Get-PiloxSample $p; $ct0 = Get-OwnThreadCount $p
    $cycles = @()
    foreach ($k in 0..2) {
        $on = 8 + 8 * $k
        & $at ($on + 1.5)
        $u = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
        if ($u -match '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') {
            $cs = Open-Remote ([int]$Matches[1]) $Matches[2]
            Send-Text $cs $HelloMsg
            Send-Text $cs '{"t":"sub","tab":"home"}'
            if (-not (Read-StateOf $cs 'home')) { Fail "C cycle $($k + 1): no Home state on the socket" }
            & $at ($on + 3)
            # Home's lyrics follow its state: read everything first (a close with an unread
            # message throws in .NET's ClientWebSocket).
            $null = Sync-Remote $cs
            $cs.CloseAsync('NormalClosure', 'bye', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
            $cs.Dispose()
        } else { Fail "C cycle $($k + 1): the remote did not start" }
        & $at ($on + 6.5)
        $cs2 = Get-PiloxSample $p
        $cycles += , @($cs2.Handles, (Get-OwnThreadCount $p), $cs2.PrivateMB)
        Write-Host ("C cycle {0} after off: handles {1} (before any cycle {2}); pilox threads {3} (baseline {4}); private {5} MB (baseline {6})" -f ($k + 1), $cs2.Handles, $c0.Handles, $cycles[$k][1], $ct0, $cs2.PrivateMB, $c0.PrivateMB)
        if ($cycles[$k][1] -ne $ct0) { Fail "C cycle $($k + 1): pilox threads $($cycles[$k][1]), baseline $ct0" }
    }
    if ($cycles[2][0] - $cycles[0][0] -gt 2) { Fail ("C handles grew {0} between cycle 1 and cycle 3" -f ($cycles[2][0] - $cycles[0][0])) }
    if (-not $p.WaitForExit(15000)) { Fail 'the cycle demo did not exit' }

    # F (Step 9d): Focus over the remote (loopback, the remote on from 1 s).
    $p = Start-Pilox ($offsetArgs + @('--demo', '40', '--scenario', 'deckon'))
    $t0 = Get-Date
    & $at 3
    $fu = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($fu -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'F the remote did not start' }
    else {
        $fp = [int]$Matches[1]; $ft = $Matches[2]
        $fs = Open-Remote $fp $ft
        Send-Text $fs $HelloMsg
        Send-Text $fs '{"t":"sub","tab":"home"}'
        $fh = Read-StateOf $fs 'home'
        $f0 = if ($fh) { $fh.data.focus } else { $null }
        Write-Host ("F0 Home state focus: active {0}, source {1}" -f $f0.active, $(if ($null -eq $f0.source) { 'none' } else { $f0.source }))
        if (-not $f0 -or $f0.active) { Fail 'F0 the Home state lacks an inactive focus' }
        $fid = 300
        foreach ($c in @(@('0 minutes', '0', 400), @('181 minutes', '181', 400), @('no argument', '', 400))) {
            $fid++
            $got = (Send-HomeCmd $fs $fid 'focus/start' $c[1]).code
            Write-Host ("F1 cmd focus/start {0}: {1} (want {2})" -f $c[0], $got, $c[2])
            if ($got -ne $c[2]) { Fail "F1 focus/start $($c[0]) answered $got" }
        }
        $fid++
        $r = Send-HomeCmd $fs $fid 'focus/start' '25' { param($d) $d.focus.active }
        $f1 = if ($r.data) { $r.data.focus } else { $null }
        Write-Host ("F1 start 25: {0}; active {1}, paused {2}, remaining {3} s, total {4} s, source {5}" -f $r.code, $f1.active, $f1.paused, $f1.remaining_secs, $f1.total_secs, $f1.source)
        if ($r.code -ne 200 -or -not $f1 -or -not $f1.active -or $f1.paused -or $f1.total_secs -ne 1500 -or $f1.remaining_secs -lt 1495 -or $f1.remaining_secs -gt 1500 -or $f1.source -ne 'pilox') { Fail 'F1 Home did not show a running 25 min session' }
        # Running: the PC sends no state just because a second passed (only a change sends one).
        Start-Sleep -Milliseconds 3500
        $ev = @(Sync-Remote $fs | Where-Object { $_.t -eq 'state' -and $_.tab -eq 'home' })
        Write-Host ("F2 3.5 s of running: {0} Home state(s) (want fewer than 3)" -f $ev.Count)
        if ($ev.Count -ge 3) { Fail 'F2 the PC sends Focus every second' }
        $fid++
        $r = Send-HomeCmd $fs $fid 'focus/pause' '' { param($d) $d.focus.paused }
        $f3 = if ($r.data) { $r.data.focus } else { $null }
        Write-Host ("F3 pause: {0}; paused {1}, remaining {2} s" -f $r.code, $f3.paused, $f3.remaining_secs)
        if ($r.code -ne 200 -or -not $f3 -or -not $f3.paused -or -not $f3.active) { Fail 'F3 the session did not pause' }
        Start-Sleep -Milliseconds 2000
        $fs2 = Open-Remote $fp $ft
        Send-Text $fs2 $HelloMsg
        Send-Text $fs2 '{"t":"sub","tab":"home"}'
        $fh2 = Read-StateOf $fs2 'home'
        $f3b = if ($fh2) { $fh2.data.focus } else { $null }
        $null = Sync-Remote $fs2
        $fs2.CloseAsync('NormalClosure', 'bye', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
        $fs2.Dispose()
        Write-Host ("F3 2 s later, a fresh socket's Home state: paused {0}, remaining {1} s (was {2})" -f $f3b.paused, $f3b.remaining_secs, $f3.remaining_secs)
        if (-not $f3b -or $f3b.remaining_secs -ne $f3.remaining_secs) { Fail 'F3 the paused remaining time moved' }
        $fid++
        $r = Send-HomeCmd $fs $fid 'focus/resume' '' { param($d) $d.focus.active -and -not $d.focus.paused }
        $f4 = if ($r.data) { $r.data.focus } else { $null }
        Write-Host ("F4 resume: {0}; paused {1}, remaining {2} s" -f $r.code, $f4.paused, $f4.remaining_secs)
        if ($r.code -ne 200 -or -not $f4 -or $f4.paused -or [math]::Abs($f4.remaining_secs - $f3.remaining_secs) -gt 2) { Fail 'F4 the session did not resume where it paused' }
        $fid++
        $got = (Send-HomeCmd $fs $fid 'focus/extend').code
        Write-Host "F5 +5 min (the classic Deck's): $got (want 404)"
        if ($got -ne 404) { Fail "F5 focus/extend answered $got" }
        $fid++
        $r = Send-HomeCmd $fs $fid 'focus/end' '' { param($d) -not $d.focus.active }
        $f6 = if ($r.data) { $r.data.focus } else { $null }
        Write-Host ("F6 end: {0}; active {1}, source {2}" -f $r.code, $f6.active, $(if ($f6 -and $null -ne $f6.source) { $f6.source } else { 'none' }))
        if ($r.code -ne 200 -or -not $f6 -or $f6.active) { Fail 'F6 the session did not end' }
        $null = Sync-Remote $fs
        $fs.CloseAsync('NormalClosure', 'bye', [Threading.CancellationToken]::None).Wait(3000) | Out-Null
        $fs.Dispose()

        # R5 (Remote Phase 2): the Home tab over the socket (see the header).
        $hr = Open-Remote $fp $ft
        Send-Text $hr $HelloMsg
        $null = @(Read-RemoteUntil $hr 'welcome')
        Send-Text $hr '{"t":"sub","tab":"apps"}'
        Send-Text $hr '{"t":"ping"}'
        $offHome = @(Read-RemoteUntil $hr 'pong')
        $leak = @($offHome | Where-Object { $_.t -eq 'lyrics' }).Count
        Send-Text $hr '{"t":"sub","tab":"home"}'
        Send-Text $hr '{"t":"ping"}'
        $onHome = @(Read-RemoteUntil $hr 'pong')
        $hs = @($onHome | Where-Object { $_.t -eq 'state' -and $_.tab -eq 'home' }) | Select-Object -Last 1
        $lyr = @($onHome | Where-Object { $_.t -eq 'lyrics' }) | Select-Object -First 1
        $h0 = if ($hs) { $hs.data } else { $null }
        $isl0 = if ($h0) { $h0.island } else { $null }
        $okShape = $isl0 -and @($isl0.themes).Count -ge 2 -and $null -ne $isl0.theme -and $null -ne $isl0.game -and $null -ne $isl0.hidden -and $h0.focus.minutes -ge 1 -and ($h0.PSObject.Properties.Name -contains 'reminder') -and ($h0.PSObject.Properties.Name -contains 'brightness')
        Write-Host ("R5 home state: island {0} themes, theme {1}, game {2}, hidden {3}; focus minutes {4}; reminder key {5}" -f @($isl0.themes).Count, $isl0.theme, $isl0.game, $isl0.hidden, $h0.focus.minutes, ($h0.PSObject.Properties.Name -contains 'reminder'))
        $lyrOk = $lyr -and $lyr.data -and ('off', 'idle', 'finding', 'synced', 'plain', 'none') -contains $lyr.data.status
        Write-Host ("R5 lyrics after Home opened: {0} (status {1}, {2} lines); lyrics while on Apps: {3} (want 0)" -f [bool]$lyr, $lyr.data.status, @($lyr.data.lines).Count, $leak)
        if (-not $okShape) { Fail 'R5 the Home state lacks the island, Focus length or reminder' }
        if (-not $lyrOk -or $leak -ne 0) { Fail 'R5 lyrics did not come once Home opened, or came on another tab' }
        if ($okShape) {
            $hid0 = [bool]$isl0.hidden; $gate0 = [bool]$isl0.game; $th0 = [int]$isl0.theme
            $th1 = ($th0 + 1) % @($isl0.themes).Count; $min0 = [int]$h0.focus.minutes
            $b = { param($v) if ($v) { '1' } else { '0' } }
            $steps = @(
                @('hide', 'island/hide', (& $b (-not $hid0)), { param($d) [bool]$d.island.hidden -ne $hid0 }),
                @('show', 'island/hide', (& $b $hid0), { param($d) [bool]$d.island.hidden -eq $hid0 }),
                @('game gate', 'island/game', (& $b (-not $gate0)), { param($d) [bool]$d.island.game -ne $gate0 }),
                @('game back', 'island/game', (& $b $gate0), { param($d) [bool]$d.island.game -eq $gate0 }),
                @('theme', 'island/theme', "$th1", { param($d) [int]$d.island.theme -eq $th1 }),
                @('theme back', 'island/theme', "$th0", { param($d) [int]$d.island.theme -eq $th0 }),
                @('focus start', 'focus/start', "$min0", { param($d) $d.focus.active -and $d.focus.total_secs -eq 60 * $min0 }),
                @('focus end', 'focus/end', '', { param($d) -not $d.focus.active })
            )
            $id = 200
            foreach ($st in $steps) {
                $id++
                $r = Send-HomeCmd $hr $id $st[1] $st[2] $st[3]
                Write-Host ("R5 {0} ({1} {2}): ack {3}, state follows {4}" -f $st[0], $st[1], $st[2], $r.code, [bool]$r.data)
                if ($r.code -ne 200 -or -not $r.data) { Fail "R5 $($st[0]) did not reach the Home state" }
            }
            foreach ($c in @(@('media/seek-to', '30'), @('volume', '40'), @('brightness', '50'), @('reminder/done', '1'))) {
                $id++
                $r = Send-HomeCmd $hr $id $c[0] $c[1]
                Write-Host ("R5 {0} {1}: ack {2} (want 200; a scripted run does not carry it out)" -f $c[0], $c[1], $r.code)
                if ($r.code -ne 200) { Fail "R5 $($c[0]) answered $($r.code)" }
            }
            foreach ($c in @(@('island/theme', '99'), @('island/game', '2'), @('island/hide', 'true'), @('media/seek-to', '-1'), @('reminder/done', '0'))) {
                $id++
                $r = Send-HomeCmd $hr $id $c[0] $c[1]
                Write-Host ("R5 {0} {1}: ack {2} (want 400)" -f $c[0], $c[1], $r.code)
                if ($r.code -ne 400) { Fail "R5 $($c[0]) $($c[1]) answered $($r.code)" }
            }
            foreach ($op in 'island/hide', 'reminder/done', 'media/seek-to') {
                $got = Send-Post $fp $ft $op '1'
                Write-Host ("R5 POST /api/{0}: {1} (want 404)" -f $op, $got)
                if ($got -ne 404) { Fail "R5 POST /api/$op answered $got" }
            }
            # Off Home: the change is made, but no Home state is built or sent.
            Send-Text $hr '{"t":"sub","tab":"apps"}'
            $id++; $r = Send-HomeCmd $hr $id 'island/hide' (& $b (-not $hid0))
            Start-Sleep -Milliseconds 400
            Send-Text $hr '{"t":"ping"}'
            $quiet = @(Read-RemoteUntil $hr 'pong')
            # Apps has its own state since Remote Phase 4A: only Home's state and lyrics count.
            $sent = @($quiet | Where-Object { ($_.t -eq 'state' -and $_.tab -eq 'home') -or $_.t -eq 'lyrics' }).Count
            $id++; $r2 = Send-HomeCmd $hr $id 'island/hide' (& $b $hid0)
            Write-Host ("R5 on Apps, Hide Island {0} / back {1}: Home messages sent {2} (want 0)" -f $r.code, $r2.code, $sent)
            if ($r.code -ne 200 -or $r2.code -ne 200 -or $sent -ne 0) { Fail 'R5 a change off Home sent Home messages' }
        }
        $hr.Dispose()
    }
    Stop-Pilox
    $flog = Get-PiloxLog $p
    foreach ($w in 'focus: Start(25) changed=true', 'focus: Pause changed=true', 'focus: Resume changed=true', 'focus: End changed=true',
        'deck: remote SeekTo(30) (scripted run: not run)', 'deck: remote Volume(40) (scripted run: not run)',
        'deck: remote Brightness(50) (scripted run: not run)', 'deck: remote ReminderDone(1) (scripted run: not run)') {
        $hit = @($flog | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "F log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $hit = @($flog | Where-Object { $_ -match 'focus: windows focus' })
    if ($hit.Count -gt 0) { Write-Host "log: $($hit[0])" }
    if (@($flog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the Focus run'; $invalid = $true }

    # R6 (Remote Phase 3): the Control tab in its own deckon run (see the header). The scripted
    # run must inject nothing: the system's last-input time and the cursor stay put across every
    # step, and keys are sent only after 1 px trackpad moves proved that.
    $p = Start-Pilox ($offsetArgs + @('--demo', '75', '--scenario', 'deckon'))
    $t0 = Get-Date
    & $at 7.5
    $cu = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($cu -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R6 the remote did not start' }
    else {
        $cp = [int]$Matches[1]; $ct = $Matches[2]
        $thr0 = Get-OwnThreadCount $p; $h0 = (Get-PiloxSample $p).Handles
        $in0 = [PiloxInput]::LastInput(); $cur0 = [PiloxInput]::Cursor()
        $still = {
            param($what)
            $in1 = [PiloxInput]::LastInput(); $cur1 = [PiloxInput]::Cursor()
            Write-Host ("R6 {0}: last input unchanged {1}, cursor unchanged {2}" -f $what, ($in1 -eq $in0), ($cur1 -eq $cur0))
            return ($in1 -eq $in0 -and $cur1 -eq $cur0)
        }
        $cr = Open-Remote $cp $ct
        Send-Text $cr $HelloMsg
        $w = @(Read-RemoteUntil $cr 'welcome')
        Send-Text $cr '{"t":"sub","tab":"control"}'
        $cs = @(Read-RemoteUntil $cr 'state')
        $okState = $cs.Count -gt 0 -and $cs[-1].tab -eq 'control' -and $null -eq $cs[-1].data
        Write-Host ("R6 welcome v{0}; control state (null data) {1}" -f $(if ($w.Count) { $w[-1].v } else { '?' }), $okState)
        if (-not $w.Count -or $w[-1].v -ne $RemoteV -or -not $okState) { Fail "R6 no v$RemoteV welcome or control state" }
        # The baseline for the cycles: the Remote socket stays open through them, as on the phone.
        $thrR = Get-OwnThreadCount $p
        # Trackpad: three 1 px moves on /ws, never a button or a wheel.
        $pd = Open-Pad $cp $ct
        $padOpen = $pd.State -eq 'Open'
        $thrPad = Get-OwnThreadCount $p
        foreach ($i in 1..3) { Send-Bin $pd ([byte[]]@(0, 1, 0, 0, 0)); Start-Sleep -Milliseconds 30 }
        Start-Sleep -Milliseconds 300
        Close-Mirror $pd
        Write-Host "R6 trackpad socket open: $padOpen; threads with it $thrPad (Remote socket alone $thrR)"
        $safe = & $still 'after 3 trackpad moves'
        if (-not $padOpen) { Fail 'R6 the trackpad socket did not open' }
        if (-not $safe) {
            # Either the owner used the PC (the run is invalid) or the guard failed: no key is sent.
            Write-Host 'R6 something moved the pointer or typed: keys are not sent'
            $invalid = $true
        } else {
            $id = 100
            foreach ($k in 'esc', 'win-d', 'alt-tab', 'ctrl-c', 'ctrl-v', 'ctrl-z', 'enter') {
                $id++; $r = Send-HomeCmd $cr $id 'key/press' $k
                Write-Host ("R6 key/press {0}: ack {1}" -f $k, $r.code)
                if ($r.code -ne 200) { Fail "R6 key/press $k answered $($r.code)" }
            }
            foreach ($c in @(@('key/back', '3', 200), @('key/type', 'zqx', 200), @('key/back', '64', 200))) {
                $id++; $r = Send-HomeCmd $cr $id $c[0] $c[1]
                Write-Host ("R6 {0} {1}: ack {2} (want {3})" -f $c[0], $c[1], $r.code, $c[2])
                if ($r.code -ne $c[2]) { Fail "R6 $($c[0]) $($c[1]) answered $($r.code)" }
            }
            # Non-ASCII text, sent as a JSON escape: "caf" + e-acute is 5 bytes, 4 characters.
            $id++; Send-Text $cr ('{"t":"cmd","id":' + $id + ',"op":"key/type","arg":"caf\u00e9"}')
            $ack = @(Read-RemoteUntil $cr 'ack')
            $code = if ($ack.Count) { $ack[-1].code } else { 0 }
            Write-Host "R6 key/type (4 characters, one non-ASCII): ack $code"
            if ($code -ne 200) { Fail "R6 non-ASCII text answered $code" }
            foreach ($c in @(@('key/press', 'win-r'), @('key/press', 'ctrl-alt-del'), @('key/press', 'ESC'), @('key/back', '0'),
                    @('key/back', '65'), @('key/type', "a`tb"))) {
                $id++; $r = Send-HomeCmd $cr $id $c[0] $c[1]
                Write-Host ("R6 {0} {1}: ack {2} (want 400)" -f $c[0], ($c[1] -replace "`t", '\t'), $r.code)
                if ($r.code -ne 400) { Fail "R6 $($c[0]) $($c[1]) answered $($r.code)" }
            }
            foreach ($op in 'key/press', 'key/back', 'key/type') {
                $got = Send-Post $cp $ct $op 'esc'
                Write-Host "R6 POST /api/${op}: $got (want 404)"
                if ($got -ne 404) { Fail "R6 POST /api/$op answered $got" }
            }
            if (-not (& $still 'after every key command')) { Fail 'R6 a scripted key reached Windows'; $invalid = $true }
        }
        # Mode and tab cycles as the phone makes them: trackpad socket, then Live Screen (one frame,
        # acknowledged), then both closed; threads back to the baseline each time.
        $cyc = @()
        foreach ($k in 1..3) {
            $pd = Open-Pad $cp $ct
            Send-Bin $pd ([byte[]]@(0, 0, 0, 1, 0))
            Start-Sleep -Milliseconds 150
            Close-Mirror $pd
            $mw = Open-Mirror $cp $ct
            $fr = Receive-Frame $mw 5000
            $jpeg = $fr -and (Test-Jpeg $fr)
            Send-Ack $mw
            $thrM = Get-OwnThreadCount $p
            Close-Mirror $mw
            $until = (Get-Date).AddSeconds(15)
            while ((Get-Date) -lt $until -and (Get-OwnThreadCount $p) -ne $thrR) { Start-Sleep -Milliseconds 200 }
            Start-Sleep -Milliseconds 500
            $cyc += , @((Get-OwnThreadCount $p), (Get-PiloxSample $p).Handles)
            Write-Host ("R6 cycle {0}: mirror frame {1}, threads while mirroring {2}; after close threads {3} (baseline {4}), handles {5}" -f $k, $jpeg, $thrM, $cyc[-1][0], $thrR, $cyc[-1][1])
            if (-not $jpeg) { Fail "R6 cycle ${k}: no mirror frame" }
            if ($cyc[-1][0] -ne $thrR) { Fail "R6 cycle ${k}: threads $($cyc[-1][0]), baseline $thrR" }
        }
        if ($cyc[2][1] - $cyc[0][1] -gt 2) { Fail ("R6 handles grew {0} between cycle 1 and cycle 3" -f ($cyc[2][1] - $cyc[0][1])) }
        $cr.Dispose()
        Start-Sleep -Milliseconds 2000
        $i0 = Get-PiloxSample $p
        Start-Sleep -Milliseconds 10000
        $i1 = Get-PiloxSample $p
        $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
        $thrEnd = Get-OwnThreadCount $p
        Write-Host ("R6 idle 10 s after the last socket closed: process CPU {0} ms, threads {1} (before any socket {2}), handles {3} (start {4})" -f $cpu, $thrEnd, $thr0, $i1.Handles, $h0)
        if ($cpu -gt 0) { Fail "R6 $cpu ms of CPU over 10 s idle" }
        if ($thrEnd -ne $thr0) { Fail "R6 threads $thrEnd after every socket closed, $thr0 before" }
        if (-not (& $still 'at the end')) { Fail 'R6 the run moved the pointer or typed'; $invalid = $true }
    }
    Stop-Pilox
    $rlog = Get-PiloxLog $p
    $want = @('deck: remote key esc (scripted run: not injected)', 'deck: remote key win-d (scripted run: not injected)',
        'deck: remote key alt-tab (scripted run: not injected)', 'deck: remote key ctrl-c (scripted run: not injected)',
        'deck: remote key ctrl-v (scripted run: not injected)', 'deck: remote key ctrl-z (scripted run: not injected)',
        'deck: remote key enter (scripted run: not injected)', 'deck: remote backspace x3 (scripted run: not injected)',
        'deck: remote typed 3 chars (scripted run: not injected)', 'deck: remote typed 4 chars (scripted run: not injected)',
        'deck: pad frames=3 (scripted run: not injected)', 'deck: pad frames=1 (scripted run: not injected)')
    foreach ($w in $want) {
        $hit = @($rlog | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "R6 log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $ended = @($rlog | Where-Object { $_ -like '*deck: mirror ended (closed)*' }).Count
    Write-Host "R6 log: mirror ended (closed) x$ended (want 3)"
    if ($ended -ne 3) {
        Fail "R6 the mirror ended $ended times, want 3"
        $rlog | Where-Object { $_ -like '*deck: mirror ended (*' } | ForEach-Object { Write-Host "R6 log: $_" }
    }
    # Typed text never reaches the log.
    if (@($rlog | Where-Object { $_ -match 'zqx|caf' }).Count -gt 0) { Fail 'R6 typed text in the log' }
    if (@($rlog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the Control run'; $invalid = $true }

    # R7 (Remote Phase 4A): the Apps tab in its own deckon run (see the header). Nothing the
    # owner has is touched: a scripted run acks and logs launches, mic, output, mixer and
    # macros, and edits the pinned list and the tiles only in memory.
    $sHash0 = if (Test-Path $script:SettingsPath) { (Get-FileHash $script:SettingsPath).Hash } else { '' }
    $p = Start-Pilox ($offsetArgs + @('--demo', '90', '--scenario', 'deckon'))
    $t0 = Get-Date
    & $at 7.5
    $au = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($au -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R7 the remote did not start' }
    else {
        $ap = [int]$Matches[1]; $at7 = $Matches[2]
        $in0 = [PiloxInput]::LastInput(); $cur0 = [PiloxInput]::Cursor()
        $thrNone = Get-OwnThreadCount $p
        $ar = Open-Remote $ap $at7
        Send-Text $ar $HelloMsg
        $w = @(Read-RemoteUntil $ar 'welcome')
        Send-Text $ar '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $ar 'home')
        Start-Sleep -Milliseconds 500
        $thr0 = Get-OwnThreadCount $p; $s0 = Get-PiloxSample $p
        Send-Text $ar '{"t":"sub","tab":"apps"}'
        $st = Read-StateOf $ar 'apps'
        $d = if ($st) { $st.data } else { $null }
        $names = if ($d) { @($d.PSObject.Properties.Name) } else { @() }
        $okShape = $d -and (@('out', 'mic', 'pins', 'max', 'mixer', 'macros', 'solo', 'windows') | Where-Object { $names -notcontains $_ }).Count -eq 0
        Write-Host ("R7 welcome v{0}; apps state keys {1}; macros {2}; pins {3}; outputs {4}; mixer rows {5}" -f $(if ($w.Count) { $w[-1].v } else { '?' }),
            ($names -join ','), $(if ($d) { $d.macros -join ',' }), $(if ($d) { @($d.pins).Count }), $(if ($d) { @($d.out.list).Count }), $(if ($d) { @($d.mixer).Count }))
        if (-not $w.Count -or $w[-1].v -ne $RemoteV) { Fail "R7 no v$RemoteV welcome" }
        if (-not $okShape) { Fail 'R7 the Apps state lacks a part' }
        if ($d -and @($d.macros).Count -ne 6) { Fail 'R7 the Apps state has not six macros' }
        # T2's first answers (outputs, mixer, icons) come after the tab opens; a ping is the
        # barrier (a read that times out aborts the socket, so none may).
        Start-Sleep -Milliseconds 2500
        foreach ($x in @(Sync-Remote $ar)) { if ($x.t -eq 'state' -and $x.tab -eq 'apps') { $d = $x.data } }
        Write-Host ("R7 after T2 answered: outputs {0}, mixer rows {1}, open windows {2}" -f @($d.out.list).Count, @($d.mixer).Count, @($d.windows).Count)
        $id = 700
        # Macros: keys never reach Windows, app macros are not run, power asks for a second tap.
        foreach ($mc in 'cut', 'copy', 'paste', 'undo', 'snip', 'desktop', 'task-view', 'task-mgr', 'explorer',
                'screenshot', 'record', 'mic', 'mute-all', 'play-pause', 'next', 'previous') {
            $id++; $r = Send-AppsCmd $ar $id 'macro/run' $mc
            Write-Host ("R7 macro/run {0}: ack {1}" -f $mc, $r.code)
            if ($r.code -ne 200) { Fail "R7 macro $mc answered $($r.code)" }
        }
        foreach ($mc in 'display-off', 'lock') {
            $id++; $r = Send-AppsCmd $ar $id 'macro/run' $mc
            Write-Host ("R7 macro/run {0} (first tap): ack {1} (want 202)" -f $mc, $r.code)
            if ($r.code -ne 202) { Fail "R7 macro $mc first tap answered $($r.code)" }
        }
        $id++; $r = Send-AppsCmd $ar $id 'macro/set' '5:lock' { param($x) $x.macros[5] -eq 'lock' }
        Write-Host ("R7 macro/set 5:lock: ack {0}, state follows {1}" -f $r.code, [bool]$r.data)
        if ($r.code -ne 200 -or -not $r.data) { Fail 'R7 macro/set did not reach the state' }
        $id++; $r = Send-AppsCmd $ar $id 'macro/set' '5:display-off' { param($x) $x.macros[5] -eq 'display-off' }
        if ($r.code -ne 200 -or -not $r.data) { Fail 'R7 macro/set back did not reach the state' }
        # Mic, output, mixer: acked, not run.
        $id++; $r = Send-AppsCmd $ar $id 'mic/mute' '1'
        Write-Host "R7 mic/mute 1: ack $($r.code)"
        if ($r.code -ne 200) { Fail "R7 mic/mute answered $($r.code)" }
        $outs = @($d.out.list)
        if ($outs.Count) {
            $id++; $r = Send-AppsCmd $ar $id 'audio/output' $outs[0].k
            Write-Host "R7 audio/output (first listed): ack $($r.code)"
            if ($r.code -ne 200) { Fail "R7 audio/output answered $($r.code)" }
        } else { Write-Host 'R7 audio/output: this PC lists no output (skipped)' }
        $rows = @($d.mixer)
        if ($rows.Count) {
            $pid0 = $rows[0].pid
            $id++; $r1 = Send-AppsCmd $ar $id 'mixer/volume' "${pid0}:50"
            $id++; $r2 = Send-AppsCmd $ar $id 'mixer/mute' "${pid0}:1"
            $id++; $r3 = Send-AppsCmd $ar $id 'mixer/solo' "$pid0"
            Write-Host "R7 mixer/volume, mixer/mute, mixer/solo on a listed app: ack $($r1.code) / $($r2.code) / $($r3.code)"
            if ($r1.code -ne 200 -or $r2.code -ne 200 -or $r3.code -ne 200) { Fail 'R7 a mixer command on a listed app was refused' }
        } else { Write-Host 'R7 mixer: no app makes sound on this PC now (volume / mute / solo on a listed app skipped)' }
        $id++; $r = Send-AppsCmd $ar $id 'mixer/unsolo'
        Write-Host "R7 mixer/unsolo: ack $($r.code)"
        if ($r.code -ne 200) { Fail "R7 mixer/unsolo answered $($r.code)" }
        # Open windows: a tap names a listed window; a scripted run never moves the foreground.
        $wins = @($d.windows)
        if ($wins.Count) {
            $id++; $r = Send-AppsCmd $ar $id 'win/focus' "$($wins[0].h)"
            Write-Host ("R7 win/focus (first listed of {0}): ack {1}" -f $wins.Count, $r.code)
            if ($r.code -ne 200) { Fail "R7 win/focus answered $($r.code)" }
        } else { Write-Host 'R7 open windows: none listed (focus on a listed window skipped)' }
        # Catalog, add, move, launch, remove: in memory only.
        $id++; $r = Send-AppsCmd $ar $id 'app/catalog' -Catalog
        $items = if ($r.data) { @($r.data.items) } else { @() }
        Write-Host ("R7 app/catalog: ack {0}, {1} apps listed" -f $r.code, $items.Count)
        if ($r.code -ne 200 -or $items.Count -eq 0) { Fail 'R7 no catalog' }
        $pinned = @($d.pins | ForEach-Object { $_.k })
        $pick = $items | Where-Object { $pinned -notcontains $_.k } | Select-Object -First 1
        if ($pick) {
            $k = $pick.k
            $id++; $r = Send-AppsCmd $ar $id 'app/add' $k { param($x) @($x.pins | Where-Object { $_.k -eq $k }).Count -eq 1 }
            Write-Host ("R7 app/add: ack {0}, pinned in the state {1}" -f $r.code, [bool]$r.data)
            if ($r.code -ne 200 -or -not $r.data) { Fail 'R7 app/add did not reach the state' }
            $id++; $r = Send-AppsCmd $ar $id 'app/add' $k
            Write-Host "R7 app/add again: ack $($r.code) (want 409)"
            if ($r.code -ne 409) { Fail "R7 a second add answered $($r.code)" }
            $id++; $r = Send-AppsCmd $ar $id 'app/move' "${k}:0" { param($x) @($x.pins)[0].k -eq $k }
            Write-Host ("R7 app/move to 0: ack {0}, first in the state {1}" -f $r.code, [bool]$r.data)
            if ($r.code -ne 200 -or -not $r.data) { Fail 'R7 app/move did not reach the state' }
            # The icon, when the shell had one for it.
            $ic = $false
            foreach ($try in 1..6) {
                Start-Sleep -Milliseconds 1000
                foreach ($x in @(Sync-Remote $ar)) {
                    if ($x.t -eq 'state' -and $x.tab -eq 'apps' -and @($x.data.pins | Where-Object { $_.k -eq $k -and $_.ic }).Count) { $ic = $true }
                }
                if ($ic) { break }
            }
            if ($ic) {
                $res = Invoke-WebRequest -UseBasicParsing "http://127.0.0.1:$ap/$at7/icon/$k"
                $b = $res.RawContentStream.ToArray()
                $png = $b.Length -gt 8 -and $b[0] -eq 0x89 -and $b[1] -eq 0x50 -and $b[2] -eq 0x4E -and $b[3] -eq 0x47
                Write-Host ("R7 icon: {0} {1}, {2} bytes, PNG {3}, cache {4}" -f $res.StatusCode, $res.Headers['Content-Type'], $b.Length, $png, $res.Headers['Cache-Control'])
                if (-not $png) { Fail 'R7 the icon is not a PNG' }
            } else { Write-Host 'R7 icon: the shell gave no image for this app (the phone shows its letter)' }
            $id++; $r = Send-AppsCmd $ar $id 'app/launch' $k
            Write-Host "R7 app/launch: ack $($r.code)"
            if ($r.code -ne 200) { Fail "R7 app/launch answered $($r.code)" }
            $id++; $r = Send-AppsCmd $ar $id 'app/remove' $k { param($x) @($x.pins | Where-Object { $_.k -eq $k }).Count -eq 0 }
            Write-Host ("R7 app/remove: ack {0}, gone from the state {1}" -f $r.code, [bool]$r.data)
            if ($r.code -ne 200 -or -not $r.data) { Fail 'R7 app/remove did not reach the state' }
        } else { Fail 'R7 every catalog app is pinned already' }
        # Refusals.
        foreach ($c in @(@('app/launch', '00000000', 404), @('app/remove', '00000000', 404), @('app/add', '00000000', 404),
                @('audio/output', '00000000', 404), @('mixer/volume', '1:50', 404), @('mixer/mute', '1:1', 404),
                @('mixer/solo', '1', 404), @('win/focus', '1', 404), @('mixer/solo', '0', 400), @('win/focus', 'x', 400),
                @('mixer/unsolo', '5', 400), @('app/launch', 'notepad', 400), @('app/launch', 'C:/x.exe', 400), @('app/move', '0123abcd:12', 400),
                @('mixer/volume', '0:50', 400), @('mixer/volume', '42:101', 400), @('mic/mute', '2', 400),
                @('macro/run', 'cmd', 400), @('macro/run', 'shutdown', 400), @('macro/set', '6:cut', 400), @('app/catalog', 'x', 400))) {
            $id++; $r = Send-AppsCmd $ar $id $c[0] $c[1]
            Write-Host ("R7 {0} {1}: ack {2} (want {3})" -f $c[0], $c[1], $r.code, $c[2])
            if ($r.code -ne $c[2]) { Fail "R7 $($c[0]) $($c[1]) answered $($r.code)" }
        }
        foreach ($op in 'app/launch', 'mixer/volume', 'macro/run', 'mic/mute', 'audio/output') {
            $got = Send-Post $ap $at7 $op '1'
            Write-Host "R7 POST /api/${op}: $got (want 404)"
            if ($got -ne 404) { Fail "R7 POST /api/$op answered $got" }
        }
        foreach ($q in @(@('icon/zzzzzzzz', 400), @('icon/00000000', 404))) {
            $got = Send-Raw $ap "GET /$at7/$($q[0]) HTTP/1.1`r`nHost: 127.0.0.1:$ap`r`n`r`n"
            Write-Host "R7 GET /$($q[0]): $got (want $($q[1]))"
            if ($got -ne $q[1]) { Fail "R7 GET /$($q[0]) answered $got" }
        }
        # Tab-scoped: on Home, an Apps change sends no Apps state.
        Send-Text $ar '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $ar 'home')
        $id++; Send-Text $ar ('{"t":"cmd","id":' + $id + ',"op":"macro/set","arg":"0:snip"}')
        Start-Sleep -Milliseconds 1500
        $msgs = @(Sync-Remote $ar)
        $appsMsgs = @($msgs | Where-Object { ($_.t -eq 'state' -and $_.tab -eq 'apps') -or $_.t -eq 'catalog' }).Count
        Write-Host "R7 on Home, macro/set: Apps messages sent $appsMsgs (want 0)"
        if ($appsMsgs -ne 0) { Fail "R7 $appsMsgs Apps messages reached a phone on Home" }
        # Cycles Apps <-> Home: the mixer starts and stops; threads and handles measured on Home.
        $cyc = @()
        foreach ($k2 in 1..3) {
            Send-Text $ar '{"t":"sub","tab":"apps"}'
            $x = Read-StateOf $ar 'apps'
            Start-Sleep -Milliseconds 1500
            Send-Text $ar '{"t":"sub","tab":"home"}'
            [void](Read-StateOf $ar 'home')
            Start-Sleep -Milliseconds 1500
            $sm = Get-PiloxSample $p
            $cyc += , @((Get-OwnThreadCount $p), $sm.Handles, $sm.Threads)
            Write-Host ("R7 cycle {0}: apps state {1}; on Home again: pilox threads {2} (baseline {3}), all threads {4} (baseline {5}), handles {6} (baseline {7})" -f $k2, [bool]$x, $cyc[-1][0], $thr0, $cyc[-1][2], $s0.Threads, $cyc[-1][1], $s0.Handles)
            if ($cyc[-1][0] -ne $thr0) { Fail "R7 cycle ${k2}: pilox threads $($cyc[-1][0]), baseline $thr0" }
        }
        Write-Host ("R7 first use (cycle 1 vs before): all threads {0:+0;-0;0}, handles {1:+0;-0;0}" -f ($cyc[0][2] - $s0.Threads), ($cyc[0][1] - $s0.Handles))
        if ($cyc[2][1] - $cyc[1][1] -gt 2) { Fail ("R7 handles grew {0} from cycle 2 to cycle 3" -f ($cyc[2][1] - $cyc[1][1])) }
        if ($cyc[2][2] -gt $cyc[1][2]) { Fail ("R7 threads grew {0} from cycle 2 to cycle 3" -f ($cyc[2][2] - $cyc[1][2])) }
        # A phone that leaves while on Apps.
        Send-Text $ar '{"t":"sub","tab":"apps"}'
        [void](Read-StateOf $ar 'apps')
        Start-Sleep -Milliseconds 800
        $ar.Dispose()
        Start-Sleep -Milliseconds 2000
        $i0 = Get-PiloxSample $p
        Start-Sleep -Milliseconds 10000
        $i1 = Get-PiloxSample $p
        $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
        $thrEnd = Get-OwnThreadCount $p
        Write-Host ("R7 idle 10 s after the socket closed on Apps: process CPU {0} ms, pilox threads {1} (before any socket {2}), all threads {3}, handles {4}" -f $cpu, $thrEnd, $thrNone, $i1.Threads, $i1.Handles)
        if ($cpu -gt 0) { Fail "R7 $cpu ms of CPU over 10 s idle" }
        if ($thrEnd -ne $thrNone) { Fail "R7 pilox threads $thrEnd after the socket closed, $thrNone before any socket" }
        $in1 = [PiloxInput]::LastInput(); $cur1 = [PiloxInput]::Cursor()
        Write-Host ("R7 at the end: last input unchanged {0}, cursor unchanged {1}" -f ($in1 -eq $in0), ($cur1 -eq $cur0))
        if ($in1 -ne $in0 -or $cur1 -ne $cur0) { Fail 'R7 the run moved the pointer or typed'; $invalid = $true }
    }
    Stop-Pilox
    $sHash1 = if (Test-Path $script:SettingsPath) { (Get-FileHash $script:SettingsPath).Hash } else { '' }
    Write-Host "R7 settings.json unchanged by the run: $($sHash1 -eq $sHash0)"
    if ($sHash1 -ne $sHash0) { Fail 'R7 a scripted run saved settings' }
    $alog = Get-PiloxLog $p
    $want = @('deck: apps tab open', 'deck: apps tab closed', 'mixer: started apps=', 'mixer: stopped',
        'deck: remote key ctrl-x (scripted run: not injected)', 'deck: remote key win-shift-s (scripted run: not injected)',
        'deck: remote key ctrl-shift-esc (scripted run: not injected)', 'deck: remote key win-e (scripted run: not injected)',
        'deck: remote key win-tab (scripted run: not injected)',
        'deck: apps screenshot (scripted run: not run)', 'deck: apps record (scripted run: not run)', 'deck: apps mic (scripted run: not run)',
        'deck: remote MuteToggle (scripted run: not run)', 'deck: remote Media(PlayPause) (scripted run: not run)',
        'deck: apps launch (scripted run: not run)', 'deck: apps unsolo (scripted run: not run)', 'launcher: catalog apps=', 'deck: apps add', 'deck: apps move', 'deck: apps remove',
        'deck: icons made=')
    if ($outs.Count) { $want += 'deck: apps output (scripted run: not run)' }
    if ($rows.Count) { $want += @('deck: apps volume (scripted run: not run)', 'deck: apps mute (scripted run: not run)', 'deck: apps solo (scripted run: not run)') }
    if ($wins.Count) { $want += 'deck: apps focus window (scripted run: not run)' }
    foreach ($w2 in $want) {
        $hit = @($alog | Where-Object { $_ -like "*$w2*" })
        if ($hit.Count -eq 0) { Fail "R7 log has no '$w2'" } else { Write-Host "log: $($hit[0])" }
    }
    $opens = @($alog | Where-Object { $_ -like '*deck: apps tab open*' }).Count
    $stops = @($alog | Where-Object { $_ -like '*mixer: stopped*' }).Count
    Write-Host "R7 log: apps tab open x$opens, mixer stopped x$stops (want 5 each)"
    if ($opens -ne 5 -or $stops -ne 5) { Fail "R7 the mixer started $opens and stopped $stops times, want 5" }
    if ($pick -and @($alog | Where-Object { $_ -like "*$($pick.name)*" }).Count -gt 0) { Fail 'R7 an app name in the log' }
    if (@($alog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the Apps run'; $invalid = $true }

    # R8 (Remote Phase 4B): the Transfer tab in its own deckon run (see the header). Nothing the
    # owner has is touched: the clipboard text stays in the scripted run's stand-in, links are
    # never opened and uploads land in the test folder.
    try { Add-Type -Namespace PiloxR8 -Name Clip -MemberDefinition '[DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();' } catch { }
    $clipSeq0 = [PiloxR8.Clip]::GetClipboardSequenceNumber()
    $p = Start-Pilox ($offsetArgs + @('--demo', '90', '--scenario', 'deckon'))
    $t0 = Get-Date
    & $at 7.5
    $tu = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    $upDir = Join-Path $script:TestDataDir 'uploads'
    $secret = 'Pilox R8 clip ' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $testUrl = 'https://example.com/pilox-r8?q=' + [guid]::NewGuid().ToString('N').Substring(0, 8)
    if ($tu -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R8 the remote did not start' }
    else {
        $tp = [int]$Matches[1]; $tt = $Matches[2]
        $thrNone = Get-OwnThreadCount $p
        $tr = Open-Remote $tp $tt
        Send-Text $tr $HelloMsg
        $w = @(Read-RemoteUntil $tr 'welcome')
        Send-Text $tr '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $tr 'home')
        Start-Sleep -Milliseconds 500
        $thr0 = Get-OwnThreadCount $p; $s0 = Get-PiloxSample $p
        Send-Text $tr '{"t":"sub","tab":"transfer"}'
        $st = Read-StateOf $tr 'transfer'
        $d = if ($st) { $st.data } else { $null }
        # Scripted runs keep the settings default of the test folder (a small cap: the files below fit).
        $okShape = $d -and $d.folder -eq 'Downloads\Pilox' -and $d.cap -ge 1MB -and $null -ne $d.received -and $null -ne $d.shared
        Write-Host ("R8 welcome v{0}; transfer state folder '{1}', cap {2}, received {3}, shared {4}" -f $(if ($w.Count) { $w[-1].v } else { '?' }),
            $d.folder, $d.cap, @($d.received).Count, @($d.shared).Count)
        if (-not $w.Count -or $w[-1].v -ne $RemoteV) { Fail "R8 no v$RemoteV welcome" }
        if (-not $okShape) { Fail 'R8 the Transfer state is not as expected' }

        # Clipboard: Send then Pull through the stand-in; limits.
        $id = 800
        $r = Send-TransferCmd $tr (++$id) 'clip/pull' $null
        Write-Host "R8 clip/pull before any send: ack $($r.code) (want 204)"
        if ($r.code -ne 204) { Fail "R8 an empty stand-in pulled $($r.code)" }
        $sent = $secret + "`nline 2 " + [char]0xE9 + ' ' + [char]0x2713
        $r = Send-TransferCmd $tr (++$id) 'clip/send' $sent
        Write-Host "R8 clip/send (two lines, accents): ack $($r.code)"
        if ($r.code -ne 200) { Fail "R8 clip/send answered $($r.code)" }
        $r = Send-TransferCmd $tr (++$id) 'clip/pull' $null
        $same = $r.text -ceq $sent
        Write-Host "R8 clip/pull: ack $($r.code), same text with LF line ends $same"
        if ($r.code -ne 200 -or -not $same) { Fail 'R8 clip/pull did not return what was sent' }
        $r = Send-TransferCmd $tr (++$id) 'clip/send' ('x' * 65536)
        $r2 = Send-TransferCmd $tr (++$id) 'clip/pull' $null
        Write-Host ("R8 clip/send 64 KB: ack {0}; pull back {1} chars" -f $r.code, $(if ($r2.text) { $r2.text.Length } else { 0 }))
        if ($r.code -ne 200 -or $r2.code -ne 200 -or $r2.text.Length -ne 65536) { Fail 'R8 64 KB did not round-trip' }
        foreach ($c in @(@('65537 bytes', ('x' * 65537), 413), @('a NUL', "a`0b", 400), @('blank', " `n ", 400))) {
            $r = Send-TransferCmd $tr (++$id) 'clip/send' $c[1]
            Write-Host ("R8 clip/send {0}: ack {1} (want {2})" -f $c[0], $r.code, $c[2])
            if ($r.code -ne $c[2]) { Fail "R8 clip/send $($c[0]) answered $($r.code)" }
        }
        $r = Send-TransferCmd $tr (++$id) 'clip/pull' 'x'
        Write-Host "R8 clip/pull with an argument: ack $($r.code) (want 400)"
        if ($r.code -ne 400) { Fail "R8 clip/pull with an argument answered $($r.code)" }

        # Links: only plain http(s) with a host.
        $r = Send-TransferCmd $tr (++$id) 'url/open' $testUrl
        Write-Host "R8 url/open https link: ack $($r.code)"
        if ($r.code -ne 200) { Fail "R8 url/open of an https link answered $($r.code)" }
        foreach ($bad in @('file:///C:/Windows/System32/calc.exe', 'javascript:alert(1)', 'ms-settings:privacy', 'https://bank.example@evil.example/',
                'http://', 'cmd /c calc', 'https://example.com/a b', '\\host\share\x.exe', ('https://example.com/' + ('a' * 2100)))) {
            $want = if ($bad.Length -gt 2048) { 413 } else { 400 }
            $r = Send-TransferCmd $tr (++$id) 'url/open' $bad
            $label = if ($bad.Length -gt 60) { $bad.Substring(0, 40) + '... (' + $bad.Length + ' chars)' } else { $bad }
            Write-Host ("R8 url/open {0}: ack {1} (want {2})" -f $label, $r.code, $want)
            if ($r.code -ne $want) { Fail "R8 url/open $label answered $($r.code)" }
        }
        foreach ($op in @('clip/send', 'clip/pull', 'url/open')) {
            $got = Send-Post $tp $tt $op 'x'
            Write-Host "R8 POST /api/${op}: $got (want 404)"
            if ($got -ne 404) { Fail "R8 POST /api/$op answered $got" }
        }

        # Files: a round trip, the zone mark, the state, a name taken, several in one request.
        $bnd = '----PiloxR8Boundary4B'
        # Under the cap: a refused upload sends no state, and a read that times out aborts .NET's
        # WebSocket, so every wait below expects something that does come.
        $data = New-Object byte[] (700 * 1024 + 17)
        (New-Object System.Random 48).NextBytes($data)
        $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd @(, @('r8 photo.jpg', $data)))
        $saved = if ($u.json) { $u.json.files[0].name } else { '' }
        $path = Join-Path $upDir $saved
        $intact = $saved -and (Test-Path -LiteralPath $path) -and ((Get-FileHash -LiteralPath $path).Hash -eq (Get-FileHash -InputStream (New-Object IO.MemoryStream (, $data))).Hash)
        $zone = if ($saved) { (Get-Content -LiteralPath $path -Stream Zone.Identifier -ErrorAction SilentlyContinue) -join ' ' } else { '' }
        Write-Host ("R8 upload 700 KB: {0}, saved as '{1}', intact {2}, zone mark '{3}'" -f $u.status, $saved, $intact, $zone)
        if ($u.status -ne 200 -or $saved -ne 'r8 photo.jpg' -or -not $intact) { Fail 'R8 the upload did not land intact' }
        if ($zone -notmatch 'ZoneId=3') { Fail 'R8 the received file has no Internet zone mark' }
        $st = Read-StateOf $tr 'transfer'
        $rx = @(if ($st) { $st.data.received })
        Write-Host ("R8 transfer state after the upload: received {0}, first '{1}' {2} bytes" -f $rx.Count, $(if ($rx.Count) { $rx[0].name }), $(if ($rx.Count) { $rx[0].bytes }))
        if (-not $rx.Count -or $rx[0].name -ne 'r8 photo.jpg' -or $rx[0].bytes -ne $data.Length) { Fail 'R8 the upload did not reach the Transfer state' }
        $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd @(, @('r8 photo.jpg', [byte[]](1, 2, 3))))
        $saved2 = if ($u.json) { $u.json.files[0].name } else { '' }
        Write-Host "R8 same name again: $($u.status), saved as '$saved2' (want 'r8 photo (2).jpg')"
        if ($saved2 -ne 'r8 photo (2).jpg') { Fail 'R8 a taken name was not given (2)' }
        $three = @(@('a.txt', [byte[]](97)), @('b.txt', [byte[]](98)), @('c.txt', [byte[]](99)))
        $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd $three)
        $names = if ($u.json) { @($u.json.files | ForEach-Object { $_.name }) -join ',' } else { '' }
        Write-Host "R8 three files in one request: $($u.status), saved $($u.json.saved): $names"
        if ($u.status -ne 200 -or $names -ne 'a.txt,b.txt,c.txt') { Fail 'R8 a multi-file request did not save every file' }
        $before = @(Get-ChildItem -LiteralPath $upDir -File).Count
        # Unsafe names: refused, nothing written in the folder or next to it.
        foreach ($bad in @('..\evil.txt', '../evil.txt', 'C:\evil.txt', '\\host\share\evil.txt', 'CON.txt', 'nul.jpg', 'a:b.txt', 'evil.txt::$DATA')) {
            $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd @(, @($bad, [byte[]](1))))
            Write-Host ("R8 upload named {0}: {1} (want 400)" -f $bad, $u.status)
            if ($u.status -ne 400) { Fail "R8 an upload named $bad answered $($u.status)" }
        }
        $after = @(Get-ChildItem -LiteralPath $upDir -File).Count
        $outside = @(Get-ChildItem -LiteralPath $script:TestDataDir -Recurse -File -Filter 'evil*').Count
        Write-Host "R8 after the unsafe names: files in the folder $after (was $before), evil* anywhere in the test folder $outside"
        if ($after -ne $before -or $outside -ne 0) { Fail 'R8 an unsafe name wrote a file' }
        $got = Send-Raw $tp "POST /$tt/upload HTTP/1.1`r`nHost: 127.0.0.1:$tp`r`nContent-Type: multipart/form-data; boundary=$bnd`r`nContent-Length: $($d.cap + 1MB)`r`n`r`n"
        Write-Host "R8 upload over the cap (cap + 1 MB declared): $got (want 413, before any body)"
        if ($got -ne 413) { Fail "R8 an upload over the cap answered $got" }
        # Cut off mid-body: the finished part and the open one are both deleted.
        $cut = Get-MultipartMany $bnd @(@('done part.bin', [byte[]](1, 2, 3)), @('half part.bin', (New-Object byte[] (1024 * 1024))))
        $c = New-Object System.Net.Sockets.TcpClient
        $c.Connect('127.0.0.1', $tp)
        $cs = $c.GetStream()
        $hd = [System.Text.Encoding]::ASCII.GetBytes("POST /$tt/upload HTTP/1.1`r`nHost: 127.0.0.1:$tp`r`nContent-Type: multipart/form-data; boundary=$bnd`r`nContent-Length: $($cut.Length)`r`n`r`n")
        $cs.Write($hd, 0, $hd.Length)
        $cs.Write($cut, 0, 600 * 1024)
        Start-Sleep -Milliseconds 400
        $mid = @(Get-ChildItem -LiteralPath $upDir -File).Count
        $c.Close()
        Start-Sleep -Milliseconds 1500
        $left = @(Get-ChildItem -LiteralPath $upDir -File).Count
        Write-Host "R8 upload cut off mid-body: files while sending $mid, after the cut $left (want $before)"
        if ($left -ne $before) { Fail 'R8 a broken-off upload left files behind' }
        if ($mid -le $before) { Write-Host 'R8 note: the cut came before the server opened the parts' }
        # Tab-scoped: uploads while the phone is on Home send no Transfer state.
        Send-Text $tr '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $tr 'home')
        $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd @(, @('on home.txt', [byte[]](1))))
        Start-Sleep -Milliseconds 800
        $msgs = @(Sync-Remote $tr)
        $trMsgs = @($msgs | Where-Object { $_.t -eq 'state' -and $_.tab -eq 'transfer' }).Count
        Write-Host "R8 on Home, an upload ($($u.status)): Transfer states sent $trMsgs (want 0)"
        if ($trMsgs -ne 0) { Fail "R8 $trMsgs Transfer states reached a phone on Home" }
        # Cycles Transfer <-> Home, a Pull and an upload each time.
        $cyc = @()
        foreach ($k2 in 1..3) {
            Send-Text $tr '{"t":"sub","tab":"transfer"}'
            $x = Read-StateOf $tr 'transfer'
            $r = Send-TransferCmd $tr (++$id) 'clip/pull' $null
            $u = Send-Upload $tp $tt $bnd (Get-MultipartMany $bnd @(, @("cycle $k2.bin", $data)))
            [void](Read-StateOf $tr 'transfer')
            Send-Text $tr '{"t":"sub","tab":"home"}'
            [void](Read-StateOf $tr 'home')
            Start-Sleep -Milliseconds 1500
            $sm = Get-PiloxSample $p
            $cyc += , @((Get-OwnThreadCount $p), $sm.Handles, $sm.Threads)
            Write-Host ("R8 cycle {0}: state {1}, pull {2}, upload {3}; on Home again: pilox threads {4} (baseline {5}), all threads {6} (baseline {7}), handles {8} (baseline {9})" -f $k2, [bool]$x, $r.code, $u.status, $cyc[-1][0], $thr0, $cyc[-1][2], $s0.Threads, $cyc[-1][1], $s0.Handles)
            if ($cyc[-1][0] -ne $thr0) { Fail "R8 cycle ${k2}: pilox threads $($cyc[-1][0]), baseline $thr0" }
            if ($r.code -ne 200 -or $u.status -ne 200) { Fail "R8 cycle ${k2}: pull $($r.code), upload $($u.status)" }
        }
        if ($cyc[2][1] - $cyc[1][1] -gt 2) { Fail ("R8 handles grew {0} from cycle 2 to cycle 3" -f ($cyc[2][1] - $cyc[1][1])) }
        if ($cyc[2][2] -gt $cyc[1][2]) { Fail ("R8 threads grew {0} from cycle 2 to cycle 3" -f ($cyc[2][2] - $cyc[1][2])) }
        # A phone that leaves while on Transfer.
        Send-Text $tr '{"t":"sub","tab":"transfer"}'
        [void](Read-StateOf $tr 'transfer')
        Start-Sleep -Milliseconds 800
        $tr.Dispose()
        # The last upload's island alert ("Received ...") shows for 4 s; idle starts after it.
        Start-Sleep -Milliseconds 5000
        $i0 = Get-PiloxSample $p
        Start-Sleep -Milliseconds 10000
        $i1 = Get-PiloxSample $p
        $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
        $thrEnd = Get-OwnThreadCount $p
        Write-Host ("R8 idle 10 s after the socket closed on Transfer: process CPU {0} ms, pilox threads {1} (before any socket {2}), all threads {3}, handles {4}" -f $cpu, $thrEnd, $thrNone, $i1.Threads, $i1.Handles)
        if ($cpu -gt 0) { Fail "R8 $cpu ms of CPU over 10 s idle" }
        if ($thrEnd -ne $thrNone) { Fail "R8 pilox threads $thrEnd after the socket closed, $thrNone before any socket" }
    }
    Stop-Pilox
    $clipSeq1 = [PiloxR8.Clip]::GetClipboardSequenceNumber()
    Write-Host "R8 the owner's clipboard untouched (sequence number unchanged): $($clipSeq1 -eq $clipSeq0)"
    if ($clipSeq1 -ne $clipSeq0) { Write-Host 'INVALID: the clipboard changed during the Transfer run (a scripted run never writes it; another app or the owner did)'; $invalid = $true }
    $tlog = Get-PiloxLog $p
    $want = @('chars (scripted run: not set)', 'deck: clip set 65536 chars (scripted run: not set)',
        'deck: clip pull code=204', 'deck: clip pull code=200', 'deck: url open (scripted run: not opened)',
        'deck: upload files=1 bytes=', 'deck: upload files=3 bytes=', 'deck: upload refused status=400')
    foreach ($w2 in $want) {
        $hit = @($tlog | Where-Object { $_ -like "*$w2*" })
        if ($hit.Count -eq 0) { Fail "R8 log has no '$w2'" } else { Write-Host "log: $($hit[0])" }
    }
    foreach ($leak in @($secret, 'example.com', 'pilox-r8', 'r8 photo', 'evil', 'half part')) {
        if (@($tlog | Where-Object { $_ -like "*$leak*" }).Count -gt 0) { Fail "R8 the log holds '$leak'" }
    }
    if (@($tlog | Where-Object { $_ -like '*launcher: open*' }).Count -gt 0) { Fail 'R8 a scripted run opened a link' }
    if (@($tlog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the Transfer run'; $invalid = $true }

    # R9 (Remote Phase 4B.2): Send to phone in its own deckoffer run (see the header). The test
    # folder's `offer` files stand in for the picker; nothing outside the test folder is offered.
    $p = Start-Pilox ($offsetArgs + @('--demo', '80', '--scenario', 'deckoffer'))
    $t0 = Get-Date
    # The test folder is emptied before the start: the files go in after it, well before 10 s.
    $offerDir = Join-Path $script:TestDataDir 'offer'
    New-Item -ItemType Directory -Force $offerDir | Out-Null
    $rng = New-Object Random 49
    $oneData = New-Object byte[] (300KB + 17); $rng.NextBytes($oneData)
    $twoName = 'r9 two ' + [char]0xE9 + '.txt'
    $twoData = [System.Text.Encoding]::UTF8.GetBytes('Pilox R9 ' + [char]0xE9 + "`r`nline two`r`n")
    $goneData = [System.Text.Encoding]::ASCII.GetBytes('r9 gone')
    [System.IO.File]::WriteAllBytes((Join-Path $offerDir 'r9 one.bin'), $oneData)
    [System.IO.File]::WriteAllBytes((Join-Path $offerDir $twoName), $twoData)
    [System.IO.File]::WriteAllBytes((Join-Path $offerDir 'r9 gone.txt'), $goneData)
    & $at 6
    $ou = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($ou -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R9 the remote did not start' }
    else {
        $op = [int]$Matches[1]; $ot = $Matches[2]
        $thrNone = Get-OwnThreadCount $p
        $or = Open-Remote $op $ot
        Send-Text $or $HelloMsg
        [void](Read-RemoteUntil $or 'welcome')
        Send-Text $or '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $or 'home')
        # The offer comes at 10 s, to a phone on Home.
        $got = @(Read-RemoteUntil $or 'offer' 9000)
        $of = @(if ($got.Count) { $got[-1].files })
        Write-Host ("R9 on Home at the offer: offer lists {0} files: {1} (want 3)" -f $of.Count, (($of | ForEach-Object { '{0}={1} ({2} B)' -f $_.id, $_.name, $_.bytes }) -join ', '))
        if ($of.Count -ne 3) { Fail 'R9 no offer listing 3 files reached a phone on Home' }
        foreach ($f in $of) {
            $keys = @($f.PSObject.Properties.Name) -join ','
            if ($keys -ne 'id,name,bytes') { Fail "R9 an offered file carries '$keys', want only id,name,bytes" }
        }
        Send-Text $or '{"t":"sub","tab":"transfer"}'
        $st = Read-StateOf $or 'transfer'
        $sh = @(if ($st) { $st.data.shared })
        $byName = @{}; foreach ($f in $sh) { $byName[[string]$f.name] = $f }
        $want = @(@('r9 one.bin', $oneData), @($twoName, $twoData), @('r9 gone.txt', $goneData))
        Write-Host ("R9 Transfer state: {0} offered: {1}" -f $sh.Count, (($sh | ForEach-Object { '{0}={1} ({2} B)' -f $_.id, $_.name, $_.bytes }) -join ', '))
        if ($sh.Count -ne 3) { Fail "R9 the Transfer state lists $($sh.Count) files, want 3" }
        $match = ($of | ForEach-Object { '{0}|{1}|{2}' -f $_.id, $_.name, $_.bytes }) -join '/'
        if ($match -ne (($sh | ForEach-Object { '{0}|{1}|{2}' -f $_.id, $_.name, $_.bytes }) -join '/')) { Fail 'R9 the offer and the Transfer state disagree' }
        foreach ($w in $want) {
            $f = $byName[$w[0]]
            if (-not $f) { Fail "R9 '$($w[0])' is not listed"; continue }
            if ([long]$f.bytes -ne $w[1].Length) { Fail "R9 '$($w[0])' listed as $($f.bytes) bytes, is $($w[1].Length)" }
            $dl = Get-Download $op $ot ([string]$f.id)
            $same = [System.Linq.Enumerable]::SequenceEqual([byte[]]$dl.body, [byte[]]$w[1])
            $cd = if ($dl.head -match '(?im)^Content-Disposition:\s*(.+)$') { $Matches[1].Trim() } else { '' }
            $enc = [Uri]::EscapeDataString($w[0])
            Write-Host ("R9 GET /file/{0}: {1}, {2} bytes, intact {3}, named {4}" -f $f.id, $dl.status, $dl.body.Length, $same, ($cd -like "*UTF-8''$enc"))
            if ($dl.status -ne 200 -or -not $same) { Fail "R9 /file/$($f.id) did not round-trip" }
            if ($cd -notlike "*UTF-8''$enc") { Fail "R9 /file/$($f.id) is not named '$($w[0])': $cd" }
        }
        $maxId = [int]($sh | Measure-Object -Property id -Maximum).Maximum
        foreach ($bad in @('0', [string]($maxId + 1), '99999', 'abc', '1x', '-1')) {
            $code = (Get-Download $op $ot $bad).status
            Write-Host "R9 GET /file/${bad}: $code (want 404)"
            if ($code -ne 404) { Fail "R9 /file/$bad answered $code" }
        }
        # A file deleted on the PC drops off the next time Transfer opens.
        $goneId = if ($byName['r9 gone.txt']) { $byName['r9 gone.txt'].id } else { 0 }
        Remove-Item -LiteralPath (Join-Path $offerDir 'r9 gone.txt') -Force
        Send-Text $or '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $or 'home')
        Send-Text $or '{"t":"sub","tab":"transfer"}'
        $x = Read-StateOf $or 'transfer'
        if ($x -and @($x.data.shared).Count -eq 3) { $x = Read-StateOf $or 'transfer' }
        $left = @(if ($x) { $x.data.shared })
        $code = (Get-Download $op $ot ([string]$goneId)).status
        Write-Host ("R9 after deleting 'r9 gone.txt' and opening Transfer: {0} offered ({1}); its id {2}: {3} (want 404)" -f $left.Count, (($left | ForEach-Object { $_.name }) -join ', '), $goneId, $code)
        if ($left.Count -ne 2 -or @($left | Where-Object { $_.name -eq 'r9 gone.txt' }).Count) { Fail 'R9 a deleted file did not drop off' }
        if ($code -ne 404) { Fail "R9 a deleted file's id answered $code" }
        # Clear at 24 s: the list empties and the ids are withdrawn.
        $cl = Read-StateOf $or 'transfer' 16000
        $cleared = $cl -and @($cl.data.shared).Count -eq 0
        $codes = @($left | ForEach-Object { (Get-Download $op $ot ([string]$_.id)).status })
        Write-Host ("R9 Clear: state empty {0}; the old ids answer {1} (want 404)" -f $cleared, ($codes -join ', '))
        if (-not $cleared) { Fail 'R9 Clear did not empty the Transfer state' }
        if (@($codes | Where-Object { $_ -ne 404 }).Count) { Fail 'R9 a cleared id still downloads' }
        # Offered again at 27 s (two files: one was deleted), then the remote off at 30 s and on at 32 s.
        $got = @(Read-RemoteUntil $or 'offer' 6000)
        $of2 = @(if ($got.Count) { $got[-1].files })
        $newIds = @($of2 | Where-Object { [int]$_.id -gt $maxId }).Count
        Write-Host ("R9 offered again: offer lists {0} files ({1}), {2} under new ids (want 2, 2)" -f $of2.Count, (($of2 | ForEach-Object { '{0}={1}' -f $_.id, $_.name }) -join ', '), $newIds)
        if ($of2.Count -ne 2 -or $newIds -ne 2) { Fail 'R9 the second offer did not list the 2 files under new ids' }
        & $at 34
        $or.Dispose()
        $ou2 = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
        if ($ou2 -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R9 the remote did not start again' }
        else {
            $op = [int]$Matches[1]; $ot = $Matches[2]
            $or = Open-Remote $op $ot
            Send-Text $or $HelloMsg
            [void](Read-RemoteUntil $or 'welcome')
            Send-Text $or '{"t":"sub","tab":"transfer"}'
            $x = Read-StateOf $or 'transfer'
            $again = @(if ($x) { $x.data.shared })
            $ids = @($again | ForEach-Object { [int]$_.id })
            $one = @($again | Where-Object { $_.name -eq 'r9 one.bin' })
            $dl = if ($one.Count) { Get-Download $op $ot ([string]$one[0].id) } else { @{ status = 0; body = (New-Object byte[] 0) } }
            $same = [System.Linq.Enumerable]::SequenceEqual([byte[]]$dl.body, [byte[]]$oneData)
            Write-Host ("R9 after the remote went off and on: {0} offered, ids {1} (all above {2}), 'r9 one.bin' {3} intact {4}" -f $again.Count, ($ids -join ','), $maxId, $dl.status, $same)
            if ($again.Count -ne 2) { Fail 'R9 the offers did not outlive the remote' }
            if (@($ids | Where-Object { $_ -le $maxId }).Count) { Fail 'R9 an id was given twice' }
            if ($dl.status -ne 200 -or -not $same) { Fail 'R9 an offered file did not download after the restart' }
            Send-Text $or '{"t":"sub","tab":"home"}'
            [void](Read-StateOf $or 'home')
            Start-Sleep -Milliseconds 500
            $thr0 = Get-OwnThreadCount $p
            $cyc = @()
            foreach ($k2 in 1..3) {
                Send-Text $or '{"t":"sub","tab":"transfer"}'
                $x = Read-StateOf $or 'transfer'
                Send-Text $or '{"t":"sub","tab":"home"}'
                [void](Read-StateOf $or 'home')
                Start-Sleep -Milliseconds 1500
                $sm = Get-PiloxSample $p
                $cyc += , @((Get-OwnThreadCount $p), (Get-SettledHandles $p), $sm.Threads)
                Write-Host ("R9 cycle {0}: state {1}; on Home again: pilox threads {2} (baseline {3}), all threads {4}, handles {5}" -f $k2, [bool]$x, $cyc[-1][0], $thr0, $cyc[-1][2], $cyc[-1][1])
                if ($cyc[-1][0] -ne $thr0) { Fail "R9 cycle ${k2}: pilox threads $($cyc[-1][0]), baseline $thr0" }
            }
            if ($cyc[2][1] - $cyc[1][1] -gt 2) { Fail ('R9 handles grew {0} from cycle 2 to cycle 3' -f ($cyc[2][1] - $cyc[1][1])) }
            if ($cyc[2][2] -gt $cyc[1][2]) { Fail ('R9 threads grew {0} from cycle 2 to cycle 3' -f ($cyc[2][2] - $cyc[1][2])) }
            $or.Dispose()
            Start-Sleep -Milliseconds 3000
            $i0 = Get-PiloxSample $p
            Start-Sleep -Milliseconds 10000
            $i1 = Get-PiloxSample $p
            $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
            $thrEnd = Get-OwnThreadCount $p
            Write-Host ('R9 idle 10 s after the socket closed: process CPU {0} ms, pilox threads {1} (before any socket {2}), handles {3}' -f $cpu, $thrEnd, $thrNone, $i1.Handles)
            if ($cpu -gt 0) { Fail "R9 $cpu ms of CPU over 10 s idle" }
            if ($thrEnd -ne $thrNone) { Fail "R9 pilox threads $thrEnd after the socket closed, $thrNone before any socket" }
        }
    }
    Stop-Pilox
    $olog = Get-PiloxLog $p
    foreach ($w2 in @('deck: offer picker skipped (scripted run)', 'deck: offered files=+3 of 3 total=3',
            'deck: offered files checked, now=2', 'deck: offered files cleared', 'deck: offered files=+2 of 2 total=2')) {
        $hit = @($olog | Where-Object { $_ -like "*$w2*" })
        if ($hit.Count -eq 0) { Fail "R9 log has no '$w2'" } else { Write-Host "log: $($hit[0])" }
    }
    foreach ($leak in @('r9 one', 'r9 two', 'r9 gone', 'offer\')) {
        if (@($olog | Where-Object { $_ -like "*$leak*" }).Count -gt 0) { Fail "R9 the log holds '$leak'" }
    }
    if (@($olog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the Send to phone run'; $invalid = $true }

    # R10 (Remote Phase 5B): the System tab in its own deckon run (see the header). Power gets
    # first taps only: a second could confirm, and nothing here may end the session.
    $p = Start-Pilox ($offsetArgs + @('--demo', '100', '--scenario', 'deckon'))
    $t0 = Get-Date
    # The baseline waits for the threads Pilox starts in its first seconds (as R9's does).
    & $at 6
    $su = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($su -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { Fail 'R10 the remote did not start' }
    else {
        $sp = [int]$Matches[1]; $sk = $Matches[2]
        $thrNone = Get-OwnThreadCount $p
        $sr = Open-Remote $sp $sk
        Send-Text $sr $HelloMsg
        [void](Read-RemoteUntil $sr 'welcome')
        Send-Text $sr '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $sr 'home')
        $got = @(Read-RemoteUntil $sr 'cpu' 5000)
        $c1 = if ($got.Count) { $got[-1] } else { $null }
        $kids0 = @(Get-SamplerChild $p).Count
        Write-Host ("R10 on Home: cpu {0} within 5 s (want 0..100); sampler children before System: {1} (want 0)" -f $(if ($c1) { $c1.pct } else { 'none' }), $kids0)
        if (-not $c1 -or $c1.pct -lt 0 -or $c1.pct -gt 100) { Fail 'R10 no CPU pill reading reached a phone on Home' }
        if ($kids0 -ne 0) { Fail 'R10 a sampler ran before any phone opened System' }
        Send-Text $sr '{"t":"sub","tab":"system"}'
        $s0 = Read-StateOf $sr 'system'
        $keys = if ($s0) { ($s0.data.PSObject.Properties.Name | Sort-Object) -join ',' } else { '' }
        Write-Host "R10 System state at once: keys $keys"
        if ($keys -ne 'awake,bat,cpu,focus,gpu,mute,net,night,ram,screen') { Fail "R10 the System state carries '$keys'" }
        $s1 = $null
        $until = (Get-Date).AddSeconds(6)
        while ((Get-Date) -lt $until -and -not $s1) {
            $x = Read-StateOf $sr 'system' 2500
            if ($x -and $null -ne $x.data.cpu.pct -and $x.data.cpu.threads -gt 0 -and $x.data.net) { $s1 = $x.data }
        }
        if (-not $s1) { Fail 'R10 no sampled System state (CPU, threads, network) within 6 s' }
        else {
            $bat = if ($s1.bat) { '{0}% plugged {1}' -f $s1.bat.pct, $s1.bat.plugged } else { 'none' }
            Write-Host ("R10 sampled: CPU {0}% {1} threads; RAM {2}% {3} of {4} MB; GPU {5}% '{6}' {7} MB; battery {8}; net {9} / {10} B/s; screen today {11} s, session {12} s" -f $s1.cpu.pct, $s1.cpu.threads, $s1.ram.pct, [math]::Round($s1.ram.used / 1MB), [math]::Round($s1.ram.total / 1MB), $s1.gpu.pct, $s1.gpu.name, $(if ($s1.gpu.vram) { [math]::Round($s1.gpu.vram / 1MB) } else { 0 }), $bat, $s1.net.down, $s1.net.up, $s1.screen.today, $s1.screen.session)
            if (-not ($s1.ram.total -gt 0) -or $null -eq $s1.ram.used) { Fail 'R10 the RAM card lacks used / total' }
            if ($s1.screen.today -lt 0 -or $s1.screen.session -lt 0) { Fail 'R10 the screen time is negative' }
            if ($null -eq $s1.focus -or $null -eq $s1.focus.active) { Fail 'R10 the System state lacks Focus (the Timer row)' }
        }
        Start-Sleep -Milliseconds 3200
        $q = @(Sync-Remote $sr)
        $nSys = @($q | Where-Object { $_.t -eq 'state' -and $_.tab -eq 'system' }).Count
        $nCpu = @($q | Where-Object { $_.t -eq 'cpu' }).Count
        Write-Host "R10 3.2 s on System: $nSys System states (want 2 to 5), cpu messages $nCpu (want 0)"
        if ($nSys -lt 2 -or $nSys -gt 5) { Fail "R10 $nSys System states in 3.2 s, want one a second" }
        if ($nCpu -ne 0) { Fail "R10 $nCpu cpu messages reached a phone on System" }
        $sid = 500
        foreach ($tg in @(@('sys/mute', 'mute'), @('sys/night-light', 'night'), @('sys/keep-awake', 'awake'))) {
            foreach ($v in @('1', '0')) {
                $sid++
                $want = $v -eq '1'; $key = $tg[1]
                $r = Send-SystemCmd $sr $sid $tg[0] $v ({ param($d) $d.$key -eq $want }.GetNewClosure())
                Write-Host ("R10 cmd {0} {1}: {2}, state {3}={4} (want 200, {5})" -f $tg[0], $v, $r.code, $key, $(if ($r.data) { $r.data.$key } else { 'none' }), $want)
                if ($r.code -ne 200 -or -not $r.data) { Fail "R10 $($tg[0]) $v did not round-trip into the state" }
            }
        }
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $soon = $now + 600000
        foreach ($c in @(@('sys/mute 2', 'sys/mute', '2', 400), @('sys/keep-awake, no flag', 'sys/keep-awake', '', 400), @('sys/dnd 1', 'sys/dnd', '1', 404),
                @('reminder, no time', 'reminder/add', 'R10 call mum', 422), @('reminder, an hour ago', 'reminder/add', "$($now - 3600000) R10 call mum", 422),
                @('reminder, 121 characters', 'reminder/add', ("$soon " + ('x' * 121)), 413), @('reminder, a control character', 'reminder/add', "$soon a`nb", 400),
                @('reminder in 10 min', 'reminder/add', "$soon R10 secret reminder", 200), @('reminder, a time alone', 'reminder/add', "$soon", 200),
                @('power/restart, first tap', 'power/restart', '', 202), @('power/shutdown, first tap', 'power/shutdown', '', 202),
                @('power/restart now', 'power/restart', 'now', 400))) {
            $sid++
            $code = (Send-SystemCmd $sr $sid $c[1] $c[2]).code
            Write-Host ("R10 cmd {0}: {1} (want {2})" -f $c[0], $code, $c[3])
            if ($code -ne $c[3]) { Fail "R10 $($c[0]) answered $code" }
        }
        Send-Text $sr '{"t":"sub","tab":"home"}'
        [void](Read-StateOf $sr 'home')
        Start-Sleep -Milliseconds 800
        $kids = @(Get-SamplerChild $p).Count
        $got = @(Read-RemoteUntil $sr 'cpu' 5000)
        Write-Host ("R10 back on Home: sampler children {0} (want 0); cpu again {1}" -f $kids, [bool]$got.Count)
        if ($kids -ne 0) { Fail 'R10 the sampler outlived the System tab' }
        if (-not $got.Count) { Fail 'R10 the CPU pill did not come back on Home' }
        Start-Sleep -Milliseconds 500
        $thr0 = Get-OwnThreadCount $p
        $cyc = @()
        foreach ($k2 in 1..5) {
            Send-Text $sr '{"t":"sub","tab":"system"}'
            $x = $null
            $until = (Get-Date).AddSeconds(5)
            while ((Get-Date) -lt $until -and -not $x) {
                $y = Read-StateOf $sr 'system' 2500
                if ($y -and $null -ne $y.data.cpu.pct) { $x = $y }
            }
            Send-Text $sr '{"t":"sub","tab":"home"}'
            [void](Read-StateOf $sr 'home')
            Start-Sleep -Milliseconds 1500
            $sm = Get-PiloxSample $p
            $cyc += , @((Get-OwnThreadCount $p), (Get-SettledHandles $p), $sm.Threads, @(Get-SamplerChild $p).Count, (Get-HandleTypes $p.Id))
            Write-Host ("R10 cycle {0}: sampled state {1}; on Home again: pilox threads {2} (baseline {3}), all threads {4}, handles {5}, sampler children {6}" -f $k2, [bool]$x, $cyc[-1][0], $thr0, $cyc[-1][2], $cyc[-1][1], $cyc[-1][3])
            if (-not $x) { Fail "R10 cycle ${k2}: no sampled System state" }
            if ($cyc[-1][0] -ne $thr0) { Fail "R10 cycle ${k2}: pilox threads $($cyc[-1][0]), baseline $thr0" }
            if ($cyc[-1][3] -ne 0) { Fail "R10 cycle ${k2}: a sampler child is left" }
        }
        # Cycle 2 is the baseline (cycle 1 pays the first System open); see the header.
        $lo = if ($cyc[4][1] -lt $cyc[3][1]) { 4 } else { 3 }
        $dh = $cyc[$lo][1] - $cyc[1][1]
        Write-Host ("R10 handles cycle 2 -> lower of cycles 4 and 5 (cycle {0}): {1:+0;-0;0}" -f ($lo + 1), $dh)
        if ($dh -gt 2) { Fail ('R10 handles grew {0} from cycle 2 to cycle {1}' -f $dh, ($lo + 1)); Show-HandleTypeDiff 'R10' $cyc[1][4] $cyc[$lo][4] }
        if ($cyc[4][2] -gt $cyc[1][2]) { Fail ('R10 threads grew {0} from cycle 2 to cycle 5' -f ($cyc[4][2] - $cyc[1][2])) }
        $sr.Dispose()
        Start-Sleep -Milliseconds 3000
        $t0 = Get-ThreadCpu $p
        $i0 = Get-PiloxSample $p
        Start-Sleep -Milliseconds 10000
        $i1 = Get-PiloxSample $p
        $t1 = Get-ThreadCpu $p
        $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
        $thrEnd = Get-OwnThreadCount $p
        Write-Host ('R10 idle 10 s after the socket closed: process CPU {0} ms, pilox threads {1} (before any socket {2}), handles {3}' -f $cpu, $thrEnd, $thrNone, $i1.Handles)
        if ($cpu -gt 0) { Fail "R10 $cpu ms of CPU over 10 s idle"; Show-ThreadCpuDelta 'R10 idle' $t0 $t1 $p }
        if ($thrEnd -ne $thrNone) { Fail "R10 pilox threads $thrEnd after the socket closed, $thrNone before any socket" }
    }
    Stop-Pilox
    $slog = Get-PiloxLog $p
    foreach ($w2 in @('deck: system tab open', 'deck: system info gpu=', 'telemetry: sampler started (gpu_temp=false fps=false net=true slow=false threads=true)',
            'deck: system tab closed', 'telemetry: sampler joined', 'deck: system mute (scripted run: not run)', 'deck: system night-light (scripted run: not run)',
            'deck: system keep-awake (scripted run: not run)', 'deck: system reminder (scripted run: not run)')) {
        $hit = @($slog | Where-Object { $_ -like "*$w2*" })
        if ($hit.Count -eq 0) { Fail "R10 log has no '$w2'" } else { Write-Host "log: $($hit[0])" }
    }
    foreach ($leak in @('R10 call', 'secret reminder', 'deck: remote Power(', 'power: end session')) {
        if (@($slog | Where-Object { $_ -like "*$leak*" }).Count -gt 0) { Fail "R10 the log holds '$leak'" }
    }
    if (@($slog | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the System run'; $invalid = $true }

    # M (Step 9c, HD in 9c-mirror-hd): screen mirroring over loopback. Frame 1 at the 720p default,
    # frame 2 at 1080p on a still desktop (both clamped to this monitor's height); a second viewer
    # gets 409; FPS for 720p and 1080p while a test window animates the desktop (each frame acked
    # on receipt); threads, handles and private bytes after three connect/disconnect cycles; 0 ms
    # CPU over 10 s afterwards; 403 once the setting is off. Never a touch frame.
    $p = Start-Pilox ($offsetArgs + @('--demo', '110', '--scenario', 'mirror'))
    $t0 = Get-Date
    # After the start-up modules (agents pipe, listeners at ~5.5 s) and the trim.
    & $at 7.5
    $u = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($u -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { throw 'M the remote did not start' }
    $mport = [int]$Matches[1]; $mtoken = $Matches[2]
    [void](Send-Raw $mport "GET /$mtoken/manifest.webmanifest HTTP/1.1`r`nHost: 127.0.0.1:$mport`r`n`r`n")
    Start-Sleep -Milliseconds 400
    $m0 = Get-PiloxSample $p; $mt0 = Get-OwnThreadCount $p
    Write-Host ("M baseline (remote on, no mirror): pilox threads {0}, all threads {1}, handles {2}, private {3} MB, working set {4} MB" -f $mt0, $m0.Threads, $m0.Handles, $m0.PrivateMB, $m0.WorkingSetMB)

    $first = Open-Mirror $mport $mtoken
    Write-Host "M1 mirror WebSocket: $($first.State)"
    if ($first.State -ne 'Open') { Fail 'M1 the mirror WebSocket did not open' }
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $f1 = Receive-Frame $first 5000
    $f1ms = $sw.ElapsedMilliseconds
    Send-Ack $first
    $d1 = Get-JpegSize $f1
    # The monitor's size as the session saw it, for the expected (clamped) heights.
    $startLine = @(Get-PiloxLog $p | Where-Object { $_ -match 'deck: mirror started (\d+)x(\d+)' }) | Select-Object -Last 1
    $monH = if ($startLine -match 'started (\d+)x(\d+)') { [int]$Matches[2] } else { 0 }
    if ($monH -le 0) { Fail 'M1 no "mirror started WxH" line in the log' }
    $e720 = [math]::Min(720, $monH) -band (-bnot 1); $e1080 = [math]::Min(1080, $monH) -band (-bnot 1)
    Write-Host ("M monitor height {0}: expected 720p tier {1} lines, 1080p tier {2} lines" -f $monH, $e720, $e1080)
    Write-Host ("M1 frame 1 (default 720p): {0} bytes, valid JPEG {1}, {2}x{3}, {4} ms after connect" -f $(if ($f1) { $f1.Length } else { 0 }), (Test-Jpeg $f1), $d1[0], $d1[1], $f1ms)
    if (-not (Test-Jpeg $f1)) { Fail 'M1 frame 1 is not a JPEG' }
    if ($d1[1] -ne $e720) { Fail "M1 frame 1 is $($d1[1]) lines, want $e720" }
    # 1080p on a still desktop: the kept frame again at the new size (frames the desktop sent
    # before the switch may come first; each is acked).
    Send-Text $first 'q 1080'
    $sw.Restart(); $f2 = $null; $d2 = @(0, 0)
    while ($sw.ElapsedMilliseconds -lt 5000) {
        $f = Receive-Frame $first 5000
        if (-not $f) { break }
        Send-Ack $first
        $d = Get-JpegSize $f
        if ($d[1] -eq $e1080) { $f2 = $f; $d2 = $d; break }
    }
    $f2ms = $sw.ElapsedMilliseconds
    Write-Host ("M1 frame 2 (1080p, still desktop): {0} bytes, valid JPEG {1}, {2}x{3}, {4} ms after the switch" -f $(if ($f2) { $f2.Length } else { 0 }), (Test-Jpeg $f2), $d2[0], $d2[1], $f2ms)
    if (-not (Test-Jpeg $f2)) { Fail "M1 no $e1080-line frame after 'q 1080'" }
    # A second phone while one watches.
    $second = Send-Raw $mport "GET /$mtoken/ws/mirror HTTP/1.1`r`nHost: 127.0.0.1:$mport`r`n`r`n"
    Write-Host "M2 second viewer: $second (want 409)"
    if ($second -ne 409) { Fail "M2 a second viewer got $second" }
    Close-Mirror $first
    $back = Wait-MirrorGone $p $mport $mtoken $mt0 $m0.PrivateMB

    # M3: an animating desktop, one session per tier; every frame acked on receipt.
    $anim = Start-Animator 30
    Start-Sleep -Milliseconds 1500
    $rates = @{}
    foreach ($tier in 720, 1080) {
        $want = if ($tier -eq 720) { $e720 } else { $e1080 }
        $c = Open-Mirror $mport $mtoken
        if ($tier -ne 720) { Send-Text $c "q $tier" }
        # Warm-up: until a frame of the tier's size arrives.
        $sw.Restart()
        while ($sw.ElapsedMilliseconds -lt 3000) {
            $f = Receive-Frame $c 3000
            if (-not $f) { break }
            Send-Ack $c
            if ((Get-JpegSize $f)[1] -eq $want) { break }
        }
        $n = 0; $bytes = 0; $bad = 0; $sw.Restart()
        while ($sw.ElapsedMilliseconds -lt 4000) {
            $f = Receive-Frame $c 3000
            if (-not $f) { break }
            Send-Ack $c
            $n++; $bytes += $f.Length
            if ((Get-JpegSize $f)[1] -ne $want) { $bad++ }
        }
        $ms = $sw.ElapsedMilliseconds
        $fps = [math]::Round($n * 1000.0 / [math]::Max(1, $ms), 1)
        $ma = Get-PiloxSample $p
        $rates[$tier] = $fps
        Write-Host ("M3 {0}p streaming (animated desktop, acked on receipt): {1} frames in {2} ms = {3} FPS, avg {4} KB, wrong-size frames {5}; working set {6} MB, private {7} MB, all threads {8}" -f $tier, $n, $ms, $fps, [math]::Round($bytes / [math]::Max(1, $n) / 1KB, 1), $bad, $ma.WorkingSetMB, $ma.PrivateMB, $ma.Threads)
        if ($fps -lt 20) { Fail "M3 ${tier}p $fps FPS < 20" }
        if ($bad -gt 0) { Fail "M3 ${tier}p $bad frame(s) not $want lines" }
        if ($ma.WorkingSetMB -gt 150) { Fail "M3 ${tier}p active working set $($ma.WorkingSetMB) MB > 150" }
        if ($tier -eq 1080 -and $Shots) { Save-IslandShot 'mirror_pill' }
        Close-Mirror $c
        $back = Wait-MirrorGone $p $mport $mtoken $mt0 $m0.PrivateMB
    }
    if (-not $anim.HasExited) { Stop-Process -Id $anim.Id -Force -ErrorAction SilentlyContinue }
    [void]$anim.WaitForExit(3000)

    # M5: idle after the last disconnect (M4 has its own run, below).
    Start-Sleep -Milliseconds 2000
    $i0 = Get-PiloxSample $p
    Start-Sleep -Milliseconds 10000
    $i1 = Get-PiloxSample $p
    $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
    Write-Host ("M5 idle 10 s after the last disconnect: process CPU {0} ms, private {1} MB, working set {2} MB, handles {3}" -f $cpu, $i1.PrivateMB, $i1.WorkingSetMB, $i1.Handles)
    if ($cpu -gt 0) { Fail "M5 $cpu ms of CPU over 10 s idle" }
    # The demo turns "Allow screen mirroring" off at 100 s.
    & $at 102
    $denied = Send-Raw $mport "GET /$mtoken/ws/mirror HTTP/1.1`r`nHost: 127.0.0.1:$mport`r`n`r`n"
    Write-Host "M6 with Allow screen mirroring off: $denied (want 403)"
    if ($denied -ne 403) { Fail "M6 a disabled mirror answered $denied" }
    if (-not $p.WaitForExit(20000)) { Fail 'the mirror demo did not exit' }
    $log = Get-PiloxLog $p
    foreach ($w in 'deck: mirror started', 'deck: mirror ended', 'deck: allow mirror=false') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $sessions = @($log | Where-Object { $_ -like '*deck: mirror frames=*' })
    if ($sessions.Count -lt 3) { Fail "log has $($sessions.Count) mirror session line(s)" }
    $sessions | ForEach-Object { Write-Host "log: $_" }
    $bad = @($log | Where-Object { $_ -match 'failed|panic|refused|unavailable|unusable' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" } }
    if (@($log | Where-Object { $_ -match 'failed|panic|refused' }).Count -gt 0) { Fail 'error lines in the mirror log' }

    # M4 in its own deckon run (see the header): one warm-up session pays the GPU driver's first
    # use, then connect, one frame, disconnect, five times; nothing may grow after cycle 1.
    $p = Start-Pilox ($offsetArgs + @('--demo', '90', '--scenario', 'deckon'))
    $t0 = Get-Date
    & $at 7.5
    $u = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($u -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { throw 'M4 the remote did not start' }
    $mport = [int]$Matches[1]; $mtoken = $Matches[2]
    [void](Send-Raw $mport "GET /$mtoken/manifest.webmanifest HTTP/1.1`r`nHost: 127.0.0.1:$mport`r`n`r`n")
    Start-Sleep -Milliseconds 400
    $m0 = Get-PiloxSample $p; $mt0 = Get-OwnThreadCount $p
    Write-Host ("M4 baseline (remote on, no mirror): pilox threads {0}, all threads {1}, handles {2}, private {3} MB" -f $mt0, $m0.Threads, $m0.Handles, $m0.PrivateMB)
    $mc = @()
    foreach ($k in 0..5) {
        $what = if ($k -eq 0) { 'warm-up' } else { "cycle $k" }
        $c = Open-Mirror $mport $mtoken
        $cf = Receive-Frame $c 5000
        if (-not (Test-Jpeg $cf)) { Fail "M4 ${what}: no frame" }
        Send-Ack $c
        Close-Mirror $c
        $back = Wait-MirrorGone $p $mport $mtoken $mt0 $m0.PrivateMB
        $cs = Get-PiloxSample $p
        $row = @((Get-SettledHandles $p), (Get-OwnThreadCount $p), $cs.PrivateMB, $cs.Threads, (Get-HandleTypes $p.Id))
        Write-Host ("M4 {0} after disconnect (settled in {5} ms): settled handles {1}, pilox threads {2} (baseline {6}), all threads {3}, private {4} MB (baseline {7})" -f $what, $row[0], $row[1], $row[3], $row[2], $back, $mt0, $m0.PrivateMB)
        if ($row[1] -ne $mt0) { Fail "M4 ${what}: pilox threads $($row[1]), baseline $mt0" }
        if ($k -gt 0) { $mc += , $row }
    }
    $lo = if ($mc[4][0] -lt $mc[3][0]) { 4 } else { 3 }
    $dh = $mc[$lo][0] - $mc[0][0]; $dp = [math]::Round($mc[4][2] - $mc[0][2], 2); $d0 = [math]::Round($mc[0][2] - $m0.PrivateMB, 2)
    Write-Host ("M4 cycle 1 -> lower of cycles 4 and 5 (cycle {3}): handles {0:+0;-0;0}; cycle 1 -> 5: private {1:+0.00;-0.00;0} MB; cycle 1 private is {2} MB above the pre-mirror baseline (the GPU driver's one-time cache)" -f $dh, $dp, $d0, ($lo + 1))
    # Growth only: a drop is Windows retiring idle pool threads (their handles go with them).
    if ($dh -gt 2) { Fail "M4 handles grew $dh between cycle 1 and cycle $($lo + 1)"; Show-HandleTypeDiff 'M4' $mc[0][4] $mc[$lo][4] }
    if ($dp -ge 1.0) { Fail "M4 private bytes grew $dp MB between cycle 1 and cycle 5" }
    if ($d0 -gt 20) { Fail "M4 cycle 1 private $d0 MB above the baseline (> 20)" }
    if ($mc[4][3] - $mc[0][3] -gt 0) { Fail ("M4 threads grew {0} between cycle 1 and cycle 5" -f ($mc[4][3] - $mc[0][3])) }
    Stop-Pilox
    $log = Get-PiloxLog $p
    if (@($log | Where-Object { $_ -match 'failed|panic|refused' }).Count -gt 0) { Fail 'error lines in the M4 log' }

    # A (Step 9c-audio): the phone speaker over loopback, in its own run of the mirror scenario
    # (the setting turns off at 100 s). The header must come first; nothing is ever sent to the
    # PC (no `mute 1`), and silence is fine (a silent PC sends no packets).
    $p = Start-Pilox ($offsetArgs + @('--demo', '110', '--scenario', 'mirror'))
    $t0 = Get-Date
    & $at 7.5
    $u = if (Test-Path $urlFile) { (Get-Content $urlFile -Raw).Trim() } else { '' }
    if ($u -notmatch '^http://127\.0\.0\.1:(\d+)/([0-9a-f]{32})/$') { throw 'A the remote did not start' }
    $aport = [int]$Matches[1]; $atoken = $Matches[2]
    [void](Send-Raw $aport "GET /$atoken/manifest.webmanifest HTTP/1.1`r`nHost: 127.0.0.1:$aport`r`n`r`n")
    Start-Sleep -Milliseconds 400
    $a0 = Get-PiloxSample $p; $at0 = Get-OwnThreadCount $p
    Write-Host ("A baseline (remote on, no audio): pilox threads {0}, all threads {1}, handles {2}, private {3} MB" -f $at0, $a0.Threads, $a0.Handles, $a0.PrivateMB)
    $first = Open-Audio $aport $atoken
    $h = Receive-Header $first 5000
    Write-Host "A1 audio WebSocket: $($first.State), first message: $h"
    if (-not (Test-AudioHeader $h)) { Fail 'A1 the first audio message is not the JSON header' }
    $second = Send-Raw $aport "GET /$atoken/ws/audio HTTP/1.1`r`nHost: 127.0.0.1:$aport`r`n`r`n"
    Write-Host "A2 a second listener: $second (want 409)"
    if ($second -ne 409) { Fail "A2 a second listener answered $second" }
    Close-Mirror $first
    [void](Wait-MirrorGone $p $aport $atoken $at0 $a0.PrivateMB 4)
    $ac = @()
    foreach ($k in 1..3) {
        $c = Open-Audio $aport $atoken
        $ch = Receive-Header $c 5000
        if (-not (Test-AudioHeader $ch)) { Fail "A3 cycle ${k}: no header" }
        Close-Mirror $c
        $back = Wait-MirrorGone $p $aport $atoken $at0 $a0.PrivateMB 4
        $cs = Get-PiloxSample $p
        $ac += , @($cs.Handles, (Get-OwnThreadCount $p), $cs.PrivateMB, $cs.Threads)
        Write-Host ("A3 cycle {0} after disconnect (settled in {5} ms): handles {1}, pilox threads {2} (baseline {6}), all threads {3}, private {4} MB (baseline {7})" -f $k, $cs.Handles, $ac[$k - 1][1], $cs.Threads, $cs.PrivateMB, $back, $at0, $a0.PrivateMB)
        if ($ac[$k - 1][1] -ne $at0) { Fail "A3 cycle ${k}: pilox threads $($ac[$k - 1][1]), baseline $at0" }
    }
    $dh = $ac[2][0] - $ac[0][0]; $dp = [math]::Round($ac[2][2] - $ac[0][2], 2)
    Write-Host ("A3 cycle 1 -> 3: handles {0:+0;-0;0}, private {1:+0.00;-0.00;0} MB, all threads {2:+0;-0;0}" -f $dh, $dp, ($ac[2][3] - $ac[0][3]))
    if ($dh -gt 2) { Fail "A3 handles grew $dh between cycle 1 and cycle 3" }
    if ($dp -ge 1.0) { Fail "A3 private bytes grew $dp MB between cycle 1 and cycle 3" }
    if ($ac[2][3] - $ac[0][3] -gt 0) { Fail ("A3 threads grew {0} between cycle 1 and cycle 3" -f ($ac[2][3] - $ac[0][3])) }
    Start-Sleep -Milliseconds 2000
    $i0 = Get-PiloxSample $p
    Start-Sleep -Milliseconds 10000
    $i1 = Get-PiloxSample $p
    $cpu = [math]::Round($i1.CpuMs - $i0.CpuMs)
    Write-Host ("A4 idle 10 s after the last disconnect: process CPU {0} ms, private {1} MB, working set {2} MB, handles {3}" -f $cpu, $i1.PrivateMB, $i1.WorkingSetMB, $i1.Handles)
    if ($cpu -gt 0) { Fail "A4 $cpu ms of CPU over 10 s idle" }
    & $at 102
    $denied = Send-Raw $aport "GET /$atoken/ws/audio HTTP/1.1`r`nHost: 127.0.0.1:$aport`r`n`r`n"
    Write-Host "A5 with Allow screen mirroring off: $denied (want 403)"
    if ($denied -ne 403) { Fail "A5 a disabled audio stream answered $denied" }
    if (-not $p.WaitForExit(20000)) { Fail 'the audio demo did not exit' }
    $log = Get-PiloxLog $p
    foreach ($w in 'deck: audio started', 'deck: audio ended', 'deck: audio packets') {
        $hit = @($log | Where-Object { $_ -like "*$w*" })
        if ($hit.Count -eq 0) { Fail "log has no '$w'" } else { Write-Host "log: $($hit[0])" }
    }
    $bad = @($log | Where-Object { $_ -match 'failed|panic|refused|lost' })
    if ($bad.Count -gt 0) { $bad | ForEach-Object { Write-Host "log: $_" }; Fail 'error lines in the audio log' }
}
finally {
    if ($ws) { $ws.Dispose() }
    Stop-Pilox
    & $restore
}
if ($invalid) { exit 2 }
if ($fail) { Write-Host 'deck: FAIL'; exit 1 }
Write-Host 'deck: PASS'
exit 0

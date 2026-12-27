# A fake obs-websocket v5 server for scripts\creator.ps1 -Fake: one session on a loopback port,
# then exit. It speaks just enough of the protocol (protocol.md) to test Pilox's real client:
# the WebSocket upgrade, Hello with an authentication challenge (it checks the string Pilox
# sends), Identified, answers to GetRecordStatus / GetStreamStatus (recording for 5 s), one
# RecordStateChanged "stopped" event, then a normal close. The outcome goes to -Result.
param([int]$Port, [string]$Password, [string]$Result)

$ErrorActionPreference = 'Stop'
$lines = New-Object System.Collections.Generic.List[string]
function Note([string]$s) { $lines.Add($s) }

function Send-Frame($stream, [byte]$op, [byte[]]$payload) {
    $hdr = New-Object System.Collections.Generic.List[byte]
    $hdr.Add([byte](0x80 -bor $op))
    if ($payload.Length -lt 126) { $hdr.Add([byte]$payload.Length) }
    else { $hdr.Add(126); $hdr.Add([byte]($payload.Length -shr 8)); $hdr.Add([byte]($payload.Length -band 0xFF)) }
    $stream.Write($hdr.ToArray(), 0, $hdr.Count)
    $stream.Write($payload, 0, $payload.Length)
    $stream.Flush()
}
function Send-Text($stream, [string]$text) { Send-Frame $stream 1 ([System.Text.Encoding]::UTF8.GetBytes($text)) }
function Read-Exact($stream, [int]$n) {
    $buf = New-Object byte[] $n
    $got = 0
    while ($got -lt $n) { $r = $stream.Read($buf, $got, $n - $got); if ($r -le 0) { throw 'closed' }; $got += $r }
    return , $buf
}
# One client frame (always masked); returns the text payload.
function Read-Text($stream) {
    $h = Read-Exact $stream 2
    $len = $h[1] -band 0x7F
    if ($len -eq 126) { $e = Read-Exact $stream 2; $len = ([int]$e[0] -shl 8) -bor $e[1] }
    elseif ($len -eq 127) { throw 'frame too long' }
    $mask = Read-Exact $stream 4
    $data = Read-Exact $stream $len
    for ($i = 0; $i -lt $len; $i++) { $data[$i] = $data[$i] -bxor $mask[$i % 4] }
    return [System.Text.Encoding]::UTF8.GetString($data)
}
function B64Sha256([string]$s) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    return [Convert]::ToBase64String($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($s)))
}

$listener = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, $Port)
$listener.Start()
try {
    $accept = $listener.BeginAcceptTcpClient($null, $null)
    if (-not $accept.AsyncWaitHandle.WaitOne(30000)) { Note 'no client within 30 s'; return }
    $client = $listener.EndAcceptTcpClient($accept)
    $client.ReceiveTimeout = 10000
    $s = $client.GetStream()
    # HTTP upgrade.
    $req = New-Object System.Text.StringBuilder
    while (-not $req.ToString().EndsWith("`r`n`r`n")) { $b = $s.ReadByte(); if ($b -lt 0) { throw 'closed in the upgrade' }; [void]$req.Append([char]$b) }
    $key = ([regex]::Match($req.ToString(), 'Sec-WebSocket-Key:\s*(\S+)', 'IgnoreCase')).Groups[1].Value
    $sha1 = [System.Security.Cryptography.SHA1]::Create()
    $acceptKey = [Convert]::ToBase64String($sha1.ComputeHash([System.Text.Encoding]::ASCII.GetBytes($key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')))
    $resp = "HTTP/1.1 101 Switching Protocols`r`nUpgrade: websocket`r`nConnection: Upgrade`r`nSec-WebSocket-Accept: $acceptKey`r`n`r`n"
    $rb = [System.Text.Encoding]::ASCII.GetBytes($resp); $s.Write($rb, 0, $rb.Length)
    Note 'upgrade=ok'
    $rng = New-Object System.Security.Cryptography.RNGCryptoServiceProvider
    $bytes = New-Object byte[] 32
    $rng.GetBytes($bytes); $salt = [Convert]::ToBase64String($bytes)
    $rng.GetBytes($bytes); $challenge = [Convert]::ToBase64String($bytes)
    Send-Text $s ('{"op":0,"d":{"obsStudioVersion":"30.2.2","obsWebSocketVersion":"5.5.2","rpcVersion":1,"authentication":{"challenge":"' + $challenge + '","salt":"' + $salt + '"}}}')
    $identify = Read-Text $s | ConvertFrom-Json
    $want = B64Sha256 ((B64Sha256 ($Password + $salt)) + $challenge)
    if ($identify.op -ne 1 -or $identify.d.authentication -ne $want) {
        Note 'auth=wrong'
        Send-Frame $s 8 ([byte[]](0x0F, 0xA9))  # close 4009
        return
    }
    Note 'auth=ok'
    Note ("subscriptions=" + $identify.d.eventSubscriptions)
    Send-Text $s '{"op":2,"d":{"negotiatedRpcVersion":1}}'
    $n = 0
    for ($i = 0; $i -lt 2; $i++) {
        $r = Read-Text $s | ConvertFrom-Json
        if ($r.op -ne 6) { continue }
        $n++
        $data = if ($r.d.requestType -eq 'GetRecordStatus') {
            '{"outputActive":true,"outputPaused":false,"outputTimecode":"00:00:05.000","outputDuration":5000,"outputBytes":1024}'
        } else {
            '{"outputActive":false,"outputReconnecting":false,"outputTimecode":"00:00:00.000","outputDuration":0,"outputCongestion":0,"outputBytes":0,"outputSkippedFrames":0,"outputTotalFrames":0}'
        }
        Send-Text $s ('{"op":7,"d":{"requestType":"' + $r.d.requestType + '","requestId":"' + $r.d.requestId + '","requestStatus":{"result":true,"code":100},"responseData":' + $data + '}}')
    }
    Note "requests=$n"
    Start-Sleep -Seconds 4
    Send-Text $s '{"op":5,"d":{"eventType":"RecordStateChanged","eventIntent":64,"eventData":{"outputActive":false,"outputState":"OBS_WEBSOCKET_OUTPUT_STOPPED","outputPath":"C:\\fake.mkv"}}}'
    Start-Sleep -Seconds 1
    Send-Frame $s 8 ([byte[]](0x03, 0xE8))  # close 1000
    Start-Sleep -Milliseconds 300
    $client.Close()
    Note 'closed=ok'
}
catch { Note "error=$($_.Exception.Message)" }
finally {
    $listener.Stop()
    [System.IO.File]::WriteAllLines($Result, $lines)
}

# Pairing a phone needs a yes on the PC, about 25 s, on loopback only. `--demo 24 --scenario pairing` turns
# the remote on at 1 s and answers the card at 9, 14 and 19 s; this script is the phone.
#   A  the right PIN waits for the card; Allow gives the page address with the token;
#   D  Deny refuses it and replaces the PIN, the token stays;
#   X  closing the card refuses it and keeps the PIN;
#   W  a wrong PIN and another Host name are refused at once, without a card.
# The PIN and the token are never printed. Pictures: target\shots\pairing_card.png. Exit 1 on a failed gate, 2
# when real user input invalidated the run.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
$keyFile = Join-Path $script:TestDataDir 'deck.key'
function Get-Key { return Get-Content $keyFile -Raw | ConvertFrom-Json }
# Sends a PIN as an iPhone would and leaves the answer to Receive-Pin.
function Send-Pin([int]$Port, [string]$Pin, [string]$HostName = "127.0.0.1:$Port") {
    $c = New-Object System.Net.Sockets.TcpClient
    $c.Connect('127.0.0.1', $Port)
    $c.ReceiveTimeout = 8000
    $b = [Text.Encoding]::ASCII.GetBytes("POST /pair HTTP/1.1`r`nHost: $HostName`r`nUser-Agent: Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X)`r`nContent-Type: text/plain`r`nContent-Length: $($Pin.Length)`r`n`r`n$Pin")
    $c.GetStream().Write($b, 0, $b.Length)
    return @{ C = $c; T = [Diagnostics.Stopwatch]::StartNew() }
}
function Receive-Pin($r) {
    try {
        $s = $r.C.GetStream(); $ms = New-Object IO.MemoryStream; $buf = New-Object byte[] 4096
        while (($n = $s.Read($buf, 0, $buf.Length)) -gt 0) { $ms.Write($buf, 0, $n) }
        $t = [Text.Encoding]::ASCII.GetString($ms.ToArray())
        $code = if ($t -match '^HTTP/1\.1 (\d{3})') { [int]$Matches[1] } else { 0 }
        return @{ Code = $code; Ms = $r.T.Elapsed.TotalMilliseconds; Text = $t }
    }
    catch { return @{ Code = -1; Ms = $r.T.Elapsed.TotalMilliseconds; Text = '' } }
    finally { $r.C.Close() }
}
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
try {
    Stop-Pilox
    $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '24', '--scenario', 'pairing'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 5
    $urlFile = Join-Path $script:TestDataDir 'deck-url.txt'
    if (-not (Test-Path $urlFile)) { throw 'the remote did not start (no deck-url.txt)' }
    $port = ([Uri](Get-Content $urlFile -Raw).Trim()).Port
    $k = Get-Key
    $bad = if ($k.pin -eq '000000') { '111111' } else { '000000' }
    $w1 = Receive-Pin (Send-Pin $port $bad)
    $w2 = Receive-Pin (Send-Pin $port $k.pin 'evil.example')
    Write-Host ("W  wrong PIN {0} after {1:N0} ms (want 401), another Host name {2} (want 400)" -f $w1.Code, $w1.Ms, $w2.Code)
    if ($w1.Code -ne 401 -or $w1.Ms -gt 1500 -or $w2.Code -ne 400) { Fail 'W a stranger' }

    & $at 6; $r = Send-Pin $port $k.pin
    & $at 8; Save-IslandShot 'pairing_card' 460 120
    $a = Receive-Pin $r
    $gave = $a.Text.Contains($k.token)
    Write-Host ("A  Allow: {0} after {1:N0} ms, with the page address {2} (want 200, True)" -f $a.Code, $a.Ms, $gave)
    if ($a.Code -ne 200 -or -not $gave) { Fail 'A Allow' }
    if ($a.Ms -lt 1500) { Fail 'A it did not wait for the answer' }

    & $at 11; $d = Receive-Pin (Send-Pin $port $k.pin)
    $k2 = Get-Key
    Write-Host ("D  Deny: {0} after {1:N0} ms (want 409), PIN replaced {2}, token kept {3}" -f $d.Code, $d.Ms, ($k2.pin -ne $k.pin), ($k2.token -eq $k.token))
    if ($d.Code -ne 409 -or $d.Text.Contains($k.token)) { Fail 'D Deny' }
    if ($k2.pin -eq $k.pin -or $k2.token -ne $k.token) { Fail 'D the key after Deny' }

    & $at 16; $x = Receive-Pin (Send-Pin $port $k2.pin)
    $k3 = Get-Key
    Write-Host ("X  closed: {0} after {1:N0} ms (want 409), PIN kept {2}" -f $x.Code, $x.Ms, ($k3.pin -eq $k2.pin))
    if ($x.Code -ne 409 -or $k3.pin -ne $k2.pin) { Fail 'X closing the card' }

    if (-not $p.WaitForExit(15000)) { Fail 'the demo did not exit' }
    $lines = @(Read-PiloxLogLines); $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($p.Id) ") { $start = $i } }
    $log = if ($start -ge 0) { @($lines[$start..($lines.Count - 1)]) } else { @() }
    $log | Where-Object { $_ -match 'deck: pairing' } | ForEach-Object { Write-Host "log: $_" }
    if (@($log | Where-Object { $_ -match 'deck: pairing asked' }).Count -ne 3) { Fail 'the card was not asked three times' }
    foreach ($s in $k.pin, $k2.pin, $k.token) { if (@($log | Where-Object { $_.Contains($s) }).Count) { Fail 'a PIN or the token is in the log' } }
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; exit 2 }
}
finally { Stop-Pilox; & $restore }
if ($fail) { exit 1 }
Write-Host 'pairing: PASS'
exit 0

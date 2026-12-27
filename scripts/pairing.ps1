# Pairing a phone needs a yes on the PC, about 25 s, on loopback only. `--demo 24 --scenario pairing` turns
# the remote on at 1 s and answers the card at 9, 14 and 19 s; this script is the phone.
#   A  the right PIN waits for the card; Allow gives the phone a key of its own, which opens the remote;
#   D  Deny refuses it, gives nothing and replaces the PIN; the paired phones stay;
#   X  closing the card refuses it and keeps the PIN;
#   W  a wrong PIN is refused at once, without a card.
# The PIN and the keys are never printed. Pictures: target\shots\pairing_card.png. Exit 1 on a failed gate, 2
# when real user input invalidated the run.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
. (Join-Path $PSScriptRoot 'sealed.ps1')
$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
$keyFile = Join-Path $script:TestDataDir 'deck.key'
function Get-Key { return Get-Content $keyFile -Raw | ConvertFrom-Json }
# Sends a PIN and leaves the answer to Receive-Pin.
function Send-Pin([int]$Port, [string]$Pin) {
    return @{ C = [PiloxSealed]::Begin($Port, '', ('{"open":"pair","pin":"' + $Pin + '"}'), 3000); T = [Diagnostics.Stopwatch]::StartNew() }
}
function Receive-Pin($r) {
    $code = $r.C.Answer(8000)
    $x = @{ Code = $code; Ms = $r.T.Elapsed.TotalMilliseconds; Text = $r.C.First }
    $r.C.Close()
    return $x
}
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }'
try {
    Stop-Pilox
    $p = Start-Pilox (@(Get-OffsetArgs) + @('--demo', '24', '--scenario', 'pairing'))
    $t0 = Get-Date
    $at = { param($sec) $w = $t0.AddSeconds($sec) - (Get-Date); if ($w.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$w.TotalMilliseconds) } }
    & $at 5
    $port = Get-RemotePort
    if (-not $port) { throw 'the remote did not start (no deck-url.txt)' }
    $k = Get-Key
    $bad = if ($k.pin -eq '000000') { '111111' } else { '000000' }
    $w1 = Receive-Pin (Send-Pin $port $bad)
    Write-Host ("W  wrong PIN {0} after {1:N0} ms (want 401)" -f $w1.Code, $w1.Ms)
    if ($w1.Code -ne 401 -or $w1.Ms -gt 1500) { Fail 'W a wrong PIN' }

    & $at 6; $r = Send-Pin $port $k.pin
    & $at 8; Save-IslandShot 'pairing_card' 460 120
    $a = Receive-Pin $r
    $new = if ($a.Code -eq 200) { $j = $a.Text | ConvertFrom-Json; "$($j.id) $($j.key)" } else { '' }
    $opens = if ($new) { Get-Refusal $port $new '{"open":"remote"}' } else { 0 }
    $name = @((Get-Key).phones)[-1].name
    Write-Host ("A  Allow: {0} after {1:N0} ms (want 200); its key opens the remote: {2} (want 200); listed as '{3}'" -f $a.Code, $a.Ms, $opens, $name)
    if ($a.Code -ne 200 -or $opens -ne 200 -or $name -ne 'A device') { Fail 'A Allow' }
    if ($a.Ms -lt 1500) { Fail 'A it did not wait for the answer' }

    & $at 11; $d = Receive-Pin (Send-Pin $port $k.pin)
    $k2 = Get-Key
    Write-Host ("D  Deny: {0} after {1:N0} ms (want 409), PIN replaced {2}, phones {3} (want 2)" -f $d.Code, $d.Ms, ($k2.pin -ne $k.pin), @($k2.phones).Count)
    if ($d.Code -ne 409 -or $d.Text -match 'key') { Fail 'D Deny' }
    if ($k2.pin -eq $k.pin -or @($k2.phones).Count -ne 2) { Fail 'D the PIN and the phones after Deny' }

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
    foreach ($s in $k.pin, $k2.pin, $new.Split(' ')[1]) { if (@($log | Where-Object { $_.Contains($s) }).Count) { Fail 'a PIN or a key is in the log' } }
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) { Write-Host 'INVALID: user input during the run'; exit 2 }
}
finally { Stop-Pilox; & $restore }
if ($fail) { exit 1 }
Write-Host 'pairing: PASS'
exit 0

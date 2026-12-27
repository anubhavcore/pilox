# The phone's page without a phone: pictures and measurements in target\phone, about 35 s; -Touch also tries
# pairing, taps, drags and swipes. A test instance on loopback; needs Chrome and Node. Look at the results:
# nothing here is a gate, and Chrome is not Safari. $env:PILOX_EXE as in look.ps1.
param([switch]$Touch)
. (Join-Path $PSScriptRoot 'native.ps1')
$out = Join-Path $script:Root 'target\phone'
# A fresh folder: Chrome's old profile would still name the last run's port.
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$t0 = Get-Date
$restore = Use-DefaultSettings '{ "mochi": false, "clocks": [], "theme": "liquid-glass", "monitor": "primary", "island_visibility": "always", "game_mode": "off" }'
$src = Start-MediaSource 70
try {
    [void](Start-Pilox (@('--demo', '68', '--scenario', 'deckshow') + (Get-TestMediaArgs)))
    $urlFile = Join-Path $script:TestDataDir 'deck-url.txt'
    for ($i = 0; $i -lt 80 -and -not (Test-Path $urlFile); $i++) { Start-Sleep -Milliseconds 150 }
    if (-not (Test-Path $urlFile)) { throw 'the remote did not start (no deck-url.txt)' }
    $wait = 7.5 - ((Get-Date) - $t0).TotalSeconds; if ($wait -gt 0) { Start-Sleep -Milliseconds ([int]($wait * 1000)) }
    $a = @((Join-Path $PSScriptRoot 'phone.mjs'), (Get-Content $urlFile -Raw).Trim(), $out)
    if ($Touch) { $a += (Join-Path $script:TestDataDir 'deck.key') }
    node @a
} finally { Stop-Pilox; Stop-MediaSource $src; & $restore }
Remove-Item -Recurse -Force (Join-Path $out 'chrome') -ErrorAction SilentlyContinue
Write-Host ("{0:n0} s, {1} pictures in target\phone" -f ((Get-Date) - $t0).TotalSeconds, @(Get-ChildItem $out -Filter *.png).Count)

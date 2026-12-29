# The phone's page without a phone: pictures and measurements in target\phone, about 35 s; -Touch also tries
# pairing, taps, drags and swipes. A test instance on loopback; needs Chrome and Node. Look at the results:
# the pictures are no gate, and Chrome is not Safari. $env:PILOX_EXE as in look.ps1.
# -Link instead sends a file each way, watches the live screen and listens, each on its own sealed connection, and
# compares what arrived; exit 1 when something did not. -Slow <n> makes the browser's processor n times slower.
# -Song plays the made-up song of readme_pictures.py (run that one first): for the README's picture.
param([switch]$Touch, [switch]$Link, [int]$Slow = 1, [switch]$Song)
. (Join-Path $PSScriptRoot 'native.ps1')
$out = Join-Path $script:Root 'target\phone'
# A fresh folder: Chrome's old profile would still name the last run's port.
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
$t0 = Get-Date
$restore = Use-DefaultSettings '{ "mochi": false, "clocks": [], "theme": "liquid-glass", "monitor": "primary", "island_visibility": "always", "game_mode": "off" }'
$media = Get-TestMediaArgs
if ($Song) {
    $m = Join-Path $script:Root 'target\readme'; $media = '--media-source', 'Pilox.Song'
    Remove-Item $script:MediaStopFile -ErrorAction SilentlyContinue
    $src = Start-Process powershell -WindowStyle Hidden -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'mediasource.ps1'), '-Seconds', '70', '-StopFile', $script:MediaStopFile, '-Title', '"Moonlit"', '-Artist', '"Evening Light"', '-Tone', "$m\song.wav", '-Art', "$m\song.png", '-StartAt', '76', '-AppId', 'Pilox.Song'
} else { $src = Start-MediaSource 70 }
try {
    [void](Start-Pilox (@('--demo', '68', '--scenario', $(if ($Link) { 'deckoffer' } else { 'deckshow' })) + $media))
    # After the start, which empties the test folder; it is offered 10 s in.
    if ($Link) {
        $offer = Join-Path $script:TestDataDir 'offer'
        New-Item -ItemType Directory -Force $offer | Out-Null
        $b = New-Object byte[] 12000000; (New-Object Random 5).NextBytes($b)
        [IO.File]::WriteAllBytes((Join-Path $offer 'from pc.bin'), $b)
        $env:PHONE_SLOW = "$Slow"
    }
    $urlFile = Join-Path $script:TestDataDir 'deck-url.txt'
    for ($i = 0; $i -lt 80 -and -not (Test-Path $urlFile); $i++) { Start-Sleep -Milliseconds 150 }
    if (-not (Test-Path $urlFile)) { throw 'the remote did not start (no deck-url.txt)' }
    $wait = $(if ($Link) { 3 } else { 7.5 }) - ((Get-Date) - $t0).TotalSeconds; if ($wait -gt 0) { Start-Sleep -Milliseconds ([int]($wait * 1000)) }
    $a = @((Join-Path $PSScriptRoot 'phone.mjs'), (Get-Content $urlFile -Raw).Trim(), $out, (Join-Path $script:TestDataDir 'deck.key'), $(if ($Link) { 'link' } elseif ($Touch) { 'touch' } else { 'look' }))
    node @a
    $code = $LASTEXITCODE
} finally { Stop-Pilox; Stop-MediaSource $src; & $restore }
Remove-Item -Recurse -Force (Join-Path $out 'chrome') -ErrorAction SilentlyContinue
Write-Host ("{0:n0} s, {1} pictures in target\phone" -f ((Get-Date) - $t0).TotalSeconds, @(Get-ChildItem $out -Filter *.png).Count)
if ($Link) { exit $code }

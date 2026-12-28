# Test media source for the Phase 3 gates (no input injection needed): writes a short tone WAV
# and a thumbnail under target\, plays the tone looped through Windows.Media.Playback.MediaPlayer
# at volume 0.02 with title, artist and thumbnail on its SMTC display properties, so a real
# GlobalSystemMediaTransportControls session exists. Plays for -Seconds, or until the file
# -StopFile appears, then stops and releases the player in a finally block. -RetitleAt changes
# the title after that many seconds (a track change, which raises the island's alert). -PauseAt
# pauses playback after that many seconds and keeps the paused session alive until the end.
# -Title, -Artist, -Tone (a .wav), -Art (a .png) and -StartAt (s): another song, with
# -Album, and -AppId: under another name than PowerShell's (store_shots.ps1).
param([int]$Seconds = 60, [string]$StopFile = '', [int]$RetitleAt = 0, [int]$PauseAt = 0, [string]$Title = 'Pilox Test Tone', [string]$Artist = 'Pilox Builder', [string]$Tone = '', [string]$Art = '', [int]$StartAt = 0, [string]$AppId = '', [string]$Album = 'Gates')
if ($AppId) {
    # The session's owner as Windows names it: with one that no program has, the cover carries no app's icon.
    Add-Type -Namespace Pilox -Name Id -MemberDefinition '[DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)] public static extern void SetCurrentProcessExplicitAppUserModelID(string id);'
    [Pilox.Id]::SetCurrentProcessExplicitAppUserModelID($AppId)
}

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dir = Join-Path $root 'target\media'
New-Item -ItemType Directory -Force $dir | Out-Null

# Tone: 4 s of alternating 220 / 880 / 3520 Hz segments, so the six bands move.
$wav = Join-Path $dir 'tone.wav'
if (-not (Test-Path $wav)) {
    $rate = 44100; $n = $rate * 4
    $ms = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter $ms
    $w.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $w.Write([int](36 + 2 * $n))
    $w.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $w.Write([int]16); $w.Write([int16]1); $w.Write([int16]1)
    $w.Write([int]$rate); $w.Write([int](2 * $rate)); $w.Write([int16]2); $w.Write([int16]16)
    $w.Write([Text.Encoding]::ASCII.GetBytes('data')); $w.Write([int](2 * $n))
    $freqs = @(220.0, 880.0, 3520.0, 440.0)
    for ($i = 0; $i -lt $n; $i++) {
        $f = $freqs[[int][math]::Floor($i / ($rate / 2)) % 4]
        $w.Write([int16](12000 * [math]::Sin(2 * [math]::PI * $f * $i / $rate)))
    }
    $w.Flush(); [IO.File]::WriteAllBytes($wav, $ms.ToArray()); $w.Dispose()
}

# Thumbnail: a 256 px two-colour gradient (the colour extraction should find the orange).
$png = Join-Path $dir 'thumb.png'
if (-not (Test-Path $png)) {
    Add-Type -AssemblyName System.Drawing
    $bmp = New-Object System.Drawing.Bitmap 256, 256
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $rect = New-Object System.Drawing.Rectangle 0, 0, 256, 256
    $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush $rect, ([System.Drawing.Color]::FromArgb(255, 245, 130, 30)), ([System.Drawing.Color]::FromArgb(255, 60, 20, 90)), 45.0
    $g.FillRectangle($brush, $rect)
    $g.Dispose(); $bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
}

Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Playback.MediaPlayer, Windows.Media, ContentType = WindowsRuntime]
$null = [Windows.Media.Playback.MediaPlaybackItem, Windows.Media, ContentType = WindowsRuntime]
$null = [Windows.Media.Core.MediaSource, Windows.Media, ContentType = WindowsRuntime]
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.RandomAccessStreamReference, Windows.Storage.Streams, ContentType = WindowsRuntime]
$asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
} | Select-Object -First 1
function Await($op, [type]$type) {
    $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
    [void]$task.Wait(-1)
    $task.Result
}

if ($Tone) { $wav = $Tone }
if ($Art) { $png = $Art }
$player = $null
try {
    $wavFile = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($wav)) ([Windows.Storage.StorageFile])
    $pngFile = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($png)) ([Windows.Storage.StorageFile])
    $item = New-Object Windows.Media.Playback.MediaPlaybackItem ([Windows.Media.Core.MediaSource]::CreateFromStorageFile($wavFile))
    $props = $item.GetDisplayProperties()
    $props.Type = [Windows.Media.MediaPlaybackType]::Music
    $props.MusicProperties.Title = $Title
    $props.MusicProperties.Artist = $Artist
    $props.MusicProperties.AlbumTitle = $Album
    $props.Thumbnail = [Windows.Storage.Streams.RandomAccessStreamReference]::CreateFromFile($pngFile)
    $item.ApplyDisplayProperties($props)

    $player = New-Object Windows.Media.Playback.MediaPlayer
    $player.IsLoopingEnabled = $true
    $player.Volume = 0.02
    $player.Source = $item
    $player.Play()
    if ($StartAt -gt 0) { Start-Sleep -Milliseconds 700; $player.PlaybackSession.Position = [TimeSpan]::FromSeconds($StartAt) }
    Write-Host "mediasource: playing (pid $PID) for $Seconds s"
    $begin = Get-Date
    $end = $begin.AddSeconds($Seconds)
    $retitled = $false
    $paused = $false
    while ((Get-Date) -lt $end) {
        if ($StopFile -and (Test-Path $StopFile)) { break }
        if ($RetitleAt -gt 0 -and -not $retitled -and ((Get-Date) - $begin).TotalSeconds -ge $RetitleAt) {
            $props.MusicProperties.Title = 'Pilox Test Tone 2'
            $item.ApplyDisplayProperties($props)
            $retitled = $true
        }
        if ($PauseAt -gt 0 -and -not $paused -and ((Get-Date) - $begin).TotalSeconds -ge $PauseAt) {
            $player.Pause()
            $paused = $true
            Write-Host 'mediasource: paused'
        }
        Start-Sleep -Milliseconds 200
    }
}
finally {
    if ($player) {
        $player.Pause()
        $player.Source = $null
        $player.Dispose()
    }
    Write-Host 'mediasource: stopped'
}

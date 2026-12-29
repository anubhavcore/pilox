# One picture of a Pilox screen for the README (scripts\readme_pictures.py calls it for each): a test instance over a
# picture of our own, drawn large (-Dpi), with its real glass. Nothing is drawn onto it afterwards.
#   -Back <png>      what lies behind, as large as the screen     -Out <png>   the screen as it was photographed
#   -PArgs <text>    more for pilox.exe                           -At <s>      when to press the button
#   -Settings <json> more settings                                -Hooks <json file>  [[s, agent, project, {hook input}], ...]
#   -Song            a made-up song plays (target\readme\song.wav and song.png)
# --film makes the glass look at the picture's window, so that captures may see Pilox. What the agents do comes from
# real hook runs (pilox.exe --hook) with made-up projects. $env:PILOX_EXE: another exe.
param([string]$Back, [string]$Out, [int]$Dpi = 336, [string]$PArgs = '', [double]$At = 5, [string]$Settings = '', [string]$Hooks = '', [switch]$Song)
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$form = New-Object System.Windows.Forms.Form
$form.FormBorderStyle = 'None'; $form.StartPosition = 'Manual'; $form.ShowInTaskbar = $false; $form.Bounds = $b
$img = [System.Drawing.Image]::FromFile($Back); $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp); $g.InterpolationMode = 'HighQualityBicubic'; $g.DrawImage($img, 0, 0, $b.Width, $b.Height); $g.Dispose(); $img.Dispose()
$form.BackgroundImage = $bmp
[PiloxScreen]::ShowTopmostNoActivate($form.Handle, $b.X, $b.Y, $b.Width, $b.Height)
$restore = Use-DefaultSettings ('{ ' + $Settings + ' "mochi": true, "clocks": [], "real_glass": true, "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false, "game_mode": "off" }')
$src = $null
try {
    Wait-Pumping 300
    $a = @('--film', $form.Handle.ToInt64(), '--dpi', $Dpi) + @($PArgs -split ' ' | Where-Object { $_ })
    if ($Song) {
        $m = Join-Path $script:Root 'target\readme'; Remove-Item $script:MediaStopFile -ErrorAction SilentlyContinue
        $src = Start-Process powershell -WindowStyle Hidden -PassThru -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $PSScriptRoot 'mediasource.ps1'), '-Seconds', '60', '-StopFile', $script:MediaStopFile, '-Title', '"Moonlit"', '-Artist', '"Evening Light"', '-Album', '"Winter Nights"', '-Tone', "$m\song.wav", '-Art', "$m\song.png", '-StartAt', '76', '-AppId', 'Pilox.Song'
        $a += '--media-source', 'Pilox.Song'
    }
    [void](Start-Pilox $a)
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    if ($Hooks) {
        foreach ($h in (Get-Content $Hooks -Raw -Encoding UTF8 | ConvertFrom-Json)) {
            $w = $h[0] * 1000 - $sw.ElapsedMilliseconds; if ($w -gt 0) { Wait-Pumping ([int]$w) }
            $psi = New-Object System.Diagnostics.ProcessStartInfo
            $psi.FileName = $script:Exe; $psi.Arguments = "--hook $($h[1]) $($script:TestFlag)"
            $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true; $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
            $p = [System.Diagnostics.Process]::Start($psi)
            $more = ($h[3] | ConvertTo-Json -Depth 8 -Compress).TrimStart('{')
            $p.StandardInput.Write('{"session_id":"' + $h[2] + '","cwd":"C:\\code\\' + $h[2] + '",' + $more); $p.StandardInput.Close()
        }
    }
    $w = $At * 1000 - $sw.ElapsedMilliseconds; if ($w -gt 0) { Wait-Pumping ([int]$w) }
    $s = [PiloxScreen]::Capture($b.X, $b.Y, $b.Width, $b.Height); Save-Png $s $Out; $s.Dispose()
}
finally { Stop-Pilox; if ($src) { Stop-MediaSource $src }; $form.Close(); & $restore }

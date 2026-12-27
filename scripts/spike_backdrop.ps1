# Host backdrop check (Phase 2 STEP 0b spike, kept as a regression test): is the desktop behind
# the island blurred by the host backdrop brush while another app is foreground? Puts a
# high-contrast pattern window behind the Expanded card, captures the card rect with BitBlt
# before and after starting pilox, and compares sharpness. Runs with Liquid Glass, whose
# tint-only material (no body layer since Phase 9.2a) lets the blurred backdrop show.
# Writes target\shots\spike_before.png and spike_after.png. settings.json is backed up and
# restored. Always stops pilox.

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()

$shots = Join-Path $script:Root 'target\shots'
$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings '{ "theme": "liquid-glass", "mode": "notch", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false }'
$form = $null
$code = 1
try {
    $p = Start-Pilox ($offsetArgs + @('--view', 'music'))
    Start-Sleep -Seconds 2
    $h = (Find-PiloxWindow 'PiloxProxy')
    $rc = New-Object PiloxNative+RECT
    [void][PiloxNative]::GetWindowRect($h, [ref]$rc)
    $scale = [PiloxNative]::GetDpiForWindow($h) / 96.0
    Stop-Pilox

    $w = [int][math]::Round(420 * $scale); $hh = [int][math]::Round(150 * $scale)
    $x = [int](($rc.Left + $rc.Right) / 2 - $w / 2); $y = $rc.Top
    Write-Host "card rect (physical): x=$x y=$y w=$w h=$hh scale=$scale"

    $form = New-PatternWindow ($x - 60) 0 ($w + 120) ($y + $hh + 60)
    Wait-Pumping 800
    $before = [PiloxScreen]::Capture($x, $y, $w, $hh)
    Save-Png $before (Join-Path $shots 'spike_before.png')

    $p = Start-Pilox ($offsetArgs + @('--view', 'music'))
    Wait-Pumping 2500
    $fg = [PiloxScreen]::GetForegroundWindow()
    $fgPid = 0; [void][PiloxNative]::GetWindowThreadProcessId($fg, [ref]$fgPid)
    $after = [PiloxScreen]::Capture($x, $y, $w, $hh)
    Save-Png $after (Join-Path $shots 'spike_after.png')

    # Measure inside the Music view, in a band that is clear of text, artwork, scrubber, rim and stroke
    # whether or not a media session is showing.
    $ix = [int](90 * $scale); $iy = [int](94 * $scale); $iw = $w - 2 * $ix; $ih = [int](10 * $scale)
    $sb = [PiloxScreen]::Stats($before, $ix, $iy, $iw, $ih)
    $sa = [PiloxScreen]::Stats($after, $ix, $iy, $iw, $ih)
    Write-Host ("foreground window pid={0} (pilox pid={1}, this script pid={2})" -f $fgPid, $p.Id, $PID)
    Write-Host ("before: mean luminance={0:N1} mean gradient={1:N2}" -f $sb[0], $sb[1])
    Write-Host ("after:  mean luminance={0:N1} mean gradient={1:N2}" -f $sa[0], $sa[1])
    $ratio = if ($sb[1] -gt 0) { $sa[1] / $sb[1] } else { 1 }
    Write-Host ("gradient ratio after/before = {0:N3}" -f $ratio)
    # Blurred: detail mostly gone but the pattern's average brightness still shows through.
    # Not blurred: gradient unchanged (transparent) or luminance near 0 (no backdrop).
    $blurred = ($ratio -lt 0.25) -and ($sa[0] -gt 0.4 * $sb[0])
    if ($fgPid -eq $p.Id) { Write-Host 'WARNING: pilox is the foreground window' }
    if ($blurred) { Write-Host 'backdrop: BLURRED (pass)'; $code = 0 } else { Write-Host 'backdrop: NOT BLURRED (fail)' }
}
finally {
    Stop-Pilox
    if ($form) { $form.Close(); $form.Dispose() }
    & $restore
}
exit $code

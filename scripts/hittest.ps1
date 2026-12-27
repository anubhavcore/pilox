# G4 (Phase 1) / hit region of Phase 2: the island takes input, the transparent box around it
# and the notch ears do not. Uses WindowFromPoint (no input is injected). For each mode it
# starts pilox with known settings and probes:
#   Compact: the pill centre (hit), 30 DIP below the pill (miss), inside a notch ear or the
#            cut-off floating corner (miss);
#   Expanded (--view music): the card centre (hit), 30 DIP below the card (miss);
#   Hidden: Ctrl+Alt+H is held by another app on this PC, so WM_HOTKEY id 2 is posted to the
#           proxy: the pill centre must then miss, and hit again after a second post.
# settings.json is backed up and restored. Always stops pilox.

. (Join-Path $PSScriptRoot 'native.ps1')

[PiloxNative]::PerMonitorAware()
$ok = $true
$offsetArgs = @(Get-OffsetArgs)
if ($offsetArgs.Count -gt 0) { Write-Host "another overlay is running: probing with $($offsetArgs -join ' ')" }

function Probe([string]$name, [int]$x, [int]$y, [bool]$want, $proc) {
    $pt = New-Object PiloxNative+POINT
    $pt.X = $x; $pt.Y = $y
    $w = [PiloxNative]::WindowFromPoint($pt)
    $owner = 0
    [void][PiloxNative]::GetWindowThreadProcessId($w, [ref]$owner)
    $isPilox = ($owner -eq $proc.Id)
    $verdict = if ($isPilox -eq $want) { 'ok' } else { $script:ok = $false; 'WRONG' }
    Write-Host ("  {0} at ({1},{2}): pid={3} pilox={4} expected={5} -> {6}" -f $name, $x, $y, $owner, $isPilox, $want, $verdict)
}

function Get-Geometry {
    $h = (Find-PiloxWindow 'PiloxProxy')
    $rc = New-Object PiloxNative+RECT
    [void][PiloxNative]::GetWindowRect($h, [ref]$rc)
    return @{ Hwnd = $h; Cx = [int](($rc.Left + $rc.Right) / 2); Top = $rc.Top; S = [PiloxNative]::GetDpiForWindow($h) / 96.0 }
}

$restore = Use-DefaultSettings
try {
    foreach ($mode in @('notch', 'floating')) {
        Set-TestSettings ('{ "theme": "liquid-glass", "mode": "' + $mode + '", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false }')
        $gap = if ($mode -eq 'notch') { 0 } else { 8 }

        Write-Host "$mode, compact:"
        $p = Start-Pilox $offsetArgs
        Start-Sleep -Seconds 3
        $g = Get-Geometry
        $s = $g.S
        $y = { param($dip) $g.Top + [int][math]::Round($dip * $s) }
        $x = { param($dip) $g.Cx + [int][math]::Round($dip * $s) }
        Probe 'pill centre' $g.Cx (& $y ($gap + 18)) $true $p
        Probe '30 DIP below the pill' $g.Cx (& $y ($gap + 36 + 30)) $false $p
        if ($mode -eq 'notch') {
            # Inside the left ear (drawn) but outside the body: not part of the hit region.
            Probe 'inside the left ear' (& $x (-100 - 4)) (& $y 1) $false $p
        }
        else {
            Probe 'cut-off top-left corner' (& $x (-100 + 1)) (& $y ($gap + 1)) $false $p
        }
        if ($mode -eq 'notch') {
            [void][PiloxNative]::PostMessageW($g.Hwnd, 0x0312, [IntPtr]2, [IntPtr]0)
            Start-Sleep -Milliseconds 500
            Probe 'pill centre while hidden' $g.Cx (& $y ($gap + 18)) $false $p
            [void][PiloxNative]::PostMessageW($g.Hwnd, 0x0312, [IntPtr]2, [IntPtr]0)
            Start-Sleep -Milliseconds 800
            Probe 'pill centre after show' $g.Cx (& $y ($gap + 18)) $true $p
            # System notifications (no system setting is changed; the messages are only
            # posted): display change, work-area change, power-setting change. The island must
            # re-anchor to the same place and keep answering.
            [void][PiloxNative]::PostMessageW($g.Hwnd, 0x007E, [IntPtr]32, [IntPtr]0)     # WM_DISPLAYCHANGE
            [void][PiloxNative]::PostMessageW($g.Hwnd, 0x001A, [IntPtr]0x2F, [IntPtr]0)   # WM_SETTINGCHANGE(SPI_SETWORKAREA)
            [void][PiloxNative]::PostMessageW($g.Hwnd, 0x0218, [IntPtr]0x8013, [IntPtr]0) # WM_POWERBROADCAST(PBT_POWERSETTINGCHANGE)
            Start-Sleep -Milliseconds 500
            if ($p.HasExited) { Write-Host '  pilox exited after system notifications -> WRONG'; $script:ok = $false }
            else { Probe 'pill centre after notifications' $g.Cx (& $y ($gap + 18)) $true $p }
        }
        Stop-Pilox

        Write-Host "$mode, expanded:"
        $p = Start-Pilox ($offsetArgs + @('--view', 'music'))
        Start-Sleep -Seconds 3
        $g = Get-Geometry
        Probe 'card centre' $g.Cx (& $y ($gap + 104)) $true $p
        Probe '30 DIP below the card' $g.Cx (& $y ($gap + 150 + 30)) $false $p
        Stop-Pilox
    }
}
finally {
    Stop-Pilox
    & $restore
}
if (-not $ok) { Write-Host 'hittest: FAIL'; exit 1 }
Write-Host 'hittest: PASS'
exit 0

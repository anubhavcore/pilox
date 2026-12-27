# G4 / G8: scripted screenshots of the island (BitBlt of the screen, CAPTUREBLT).
#   -Themes  every theme, Expanded (Settings), Notch mode, over a bright colourful, a dark
#            pattern and a pure white window -> target\shots\<theme-id>_bright.png,
#            <theme-id>_dark.png, <theme-id>_white.png; plus Liquid Glass's Music view (tab
#            strip) on white -> target\shots\liquid-glass_music_white.png and a 3x strip crop
#   -Views   Compact / Music / Settings in Notch and Floating mode (Liquid Glass) over a flat
#            grey window -> target\shots\<mode>_<view>.png, plus 3x crops of the left ear /
#            corner and of the tab strip -> target\shots\zoom_<mode>_<view>_*.png
# settings.json is backed up and restored (Use-DefaultSettings). Always stops pilox.
#   -Music   the Music view with the test media source playing (artwork, source-app badge,
#            transport, scrubber, volume row) -> target\shots\music_session.png plus 3x crops
#            of the artwork corner and the transport -> target\shots\zoom_music_*.png
#   -System  the Controls and Notifications views and the Settings grid (Notch, Liquid Glass)
#            -> target\shots\system_<view>.png
#   -Data    the Phase 5 views (test data folder): Clipboard with a few entries written by the
#            script (the owner's clipboard saved and restored), in the grid and the list layout
#            (data_clipboard.png, data_clipboard_list.png), Shelf after the demo drop, the
#            reminder alert and the Reminders view -> target\shots\data_<view>.png
#   -Game    the Widgets tab (calendar, reminder button, PC stats, date) and the game strip of
#            --demo --scenario game -> target\shots\widgets_tab.png, game_strip.png
#   -Remote  Settings > Remote with the remote on (loopback) and two files offered to the phone
#            (Send to phone, Phase 4B.2) -> target\shots\settings_remote.png
#            and a 3x crop of the code -> target\shots\zoom_settings_remote_qr.png; then
#            Step 9b's Launcher apps row and sub-view (--scenario launcher, eight entries):
#            settings_remote_launcher_row.png, settings_launcher.png (after a quick-add),
#            settings_launcher_scrolled.png
#   -Focus   Step 9d (--demo --scenario focus): the idle Focus tab (presets, stepper), the
#            running card, the pill countdown, the paused pill and the completion alert
#            -> target\shotsocus_*.png
param([switch]$Themes, [switch]$Views, [switch]$Music, [switch]$System, [switch]$Data, [switch]$Game, [switch]$Remote, [switch]$Focus)

. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'screen.ps1')
[PiloxNative]::PerMonitorAware()

$shots = Join-Path $script:Root 'target\shots'
New-Item -ItemType Directory -Force $shots | Out-Null
$offsetArgs = @(Get-OffsetArgs)
$themeIds = @('liquid-glass', 'clear', 'dark', 'black', 'graphite', 'acrylic', 'tide', 'dusk', 'ember', 'sakura')

function Write-Settings([string]$theme, [string]$mode, [string]$extra = '') {
    Set-TestSettings ('{ ' + $extra + '"theme": "' + $theme + '", "mode": "' + $mode + '", "monitor": "primary", "island_visibility": "always", "exclude_from_capture": false }')
}

function Get-WindowRect {
    $h = (Find-PiloxWindow 'PiloxProxy')
    $rc = New-Object PiloxNative+RECT
    [void][PiloxNative]::GetWindowRect($h, [ref]$rc)
    $screenW = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Width
    $right = [math]::Min($rc.Right, $screenW)
    $left = [math]::Max($rc.Left, 0)
    return @{ X = $left; Y = $rc.Top; W = $right - $left; H = $rc.Bottom - $rc.Top; Scale = [PiloxNative]::GetDpiForWindow($h) / 96.0; Left = $rc.Left; Right = $rc.Right }
}

function Save-Zoom($bmp, [int]$x, [int]$y, [int]$w, [int]$h, [int]$k, [string]$path) {
    $x = [math]::Max(0, [math]::Min($x, $bmp.Width - $w)); $y = [math]::Max(0, [math]::Min($y, $bmp.Height - $h))
    $out = New-Object System.Drawing.Bitmap ($w * $k), ($h * $k)
    $g = [System.Drawing.Graphics]::FromImage($out)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
    $g.DrawImage($bmp, (New-Object System.Drawing.Rectangle 0, 0, ($w * $k), ($h * $k)), (New-Object System.Drawing.Rectangle $x, $y, $w, $h), [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose()
    Save-Png $out $path
    $out.Dispose()
}

function Capture-Island([string[]]$extra, [string]$name, [string]$theme, [string]$mode, [string]$background, [scriptblock]$after = $null, [int]$settleMs = 0, [string]$settingsExtra = '') {
    Write-Settings $theme $mode $settingsExtra
    $p = Start-Pilox ($offsetArgs + $extra)
    Start-Sleep -Milliseconds 700
    $r = Get-WindowRect
    $form = New-PatternWindow $r.X 0 $r.W ($r.H) $background
    $null = Start-Pilox ($offsetArgs + $extra)   # restart so pilox is above the fresh window
    if ($after) { & $after }
    Wait-Pumping $(if ($settleMs -gt 0) { $settleMs } else { $script:SettleMs })
    $bmp = [PiloxScreen]::Capture($r.X, $r.Y, $r.W, $r.H)
    $path = Join-Path $shots "$name.png"
    Save-Png $bmp $path
    Write-Host "saved $path ($($r.W)x$($r.H) at $($r.X),$($r.Y))"
    Stop-Pilox
    $form.Close(); $form.Dispose()
    return @{ Bmp = $bmp; Rect = $r }
}

# Views that show system state wait for the listeners, which register after the start-up trim.
$script:SettleMs = if ($System) { 7500 } else { 2200 }
$restore = Use-DefaultSettings
try {
    if ($Remote) {
        # Step 9a: Settings > Remote with the remote on (loopback): --demo 24 --scenario remote
        # opens the page at 3 s. The window is lifted to the top band for its shot, over a flat
        # dark backdrop; also a 3x crop of the code (its modules must be crisp squares).
        Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class PiloxTop { [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f); public static void Topmost(IntPtr h) { SetWindowPos(h, new IntPtr(-1), 0, 0, 0, 0, 0x0013); } }' -ErrorAction SilentlyContinue
        Write-Settings 'liquid-glass' 'notch'
        $p = Start-Pilox ($offsetArgs + @('--demo', '24', '--scenario', 'remote'))
        # Send to phone's row with files offered (the scenario offers the folder at 2 s).
        $offerDir = Join-Path $script:TestDataDir 'offer'
        New-Item -ItemType Directory -Force $offerDir | Out-Null
        [System.IO.File]::WriteAllText((Join-Path $offerDir 'notes.txt'), 'Pilox shot')
        [System.IO.File]::WriteAllText((Join-Path $offerDir 'photo.jpg'), 'Pilox shot')
        $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
        $phones = @(@('iPhone', 0), @('iPhone 2', 4), @('Android', 40)) | ForEach-Object { @{ id = ('{0:x16}' -f ($_[1] + 1)); key = 'ab' * 32; name = $_[0]; paired = $now - 86400 * 50; seen = $now - 86400 * $_[1] } }
        [System.IO.File]::WriteAllText((Join-Path $script:TestDataDir 'deck.key'), (@{ pin = '482913'; phones = $phones; rev = 1 } | ConvertTo-Json -Depth 4))
        Start-Sleep -Milliseconds 6500
        $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id
        if ($sw -eq [IntPtr]::Zero) { Write-Host 'FAIL: no Settings window at 6.5 s' } else {
            $rc = New-Object PiloxNative+RECT
            [void][PiloxNative]::GetWindowRect($sw, [ref]$rc)
            $form = New-PatternWindow ($rc.Left - 24) ($rc.Top - 24) ($rc.Right - $rc.Left + 48) ($rc.Bottom - $rc.Top + 48) 'dark'
            [PiloxTop]::Topmost($sw)
            Wait-Pumping 1500
            $w = $rc.Right - $rc.Left; $h = $rc.Bottom - $rc.Top
            $bmp = [PiloxScreen]::Capture($rc.Left, $rc.Top, $w, $h)
            $path = Join-Path $shots 'settings_remote.png'
            Save-Png $bmp $path
            Write-Host "saved $path (${w}x$h)"
            $s = [PiloxNative]::GetDpiForWindow($sw) / 96.0
            Save-Zoom $bmp ([int](296 * $s)) ([int](140 * $s)) ([int](236 * $s)) ([int](236 * $s)) 3 (Join-Path $shots 'zoom_settings_remote_qr.png')
            $bmp.Dispose()
            # The list of paired phones, which the scenario opens at 11 s.
            $wait = ($p.StartTime.AddSeconds(13) - (Get-Date)).TotalMilliseconds
            if ($wait -gt 0) { Wait-Pumping ([int]$wait) }
            $bmp = [PiloxScreen]::Capture($rc.Left, $rc.Top, $w, $h)
            Save-Png $bmp (Join-Path $shots 'settings_phones.png')
            Write-Host 'saved settings_phones.png'
            $bmp.Dispose()
            $form.Close(); $form.Dispose()
        }
        Stop-Pilox
        $apps = (1..8 | ForEach-Object { '{ "name": "App ' + $_ + '", "target": "C:\\pilox-shot-never-run-' + $_ + '.exe" }' }) -join ', '
        Write-Settings 'liquid-glass' 'notch' ('"launcher": [ ' + $apps + ' ], ')
        $p = Start-Pilox ($offsetArgs + @('--demo', '24', '--scenario', 'launcher'))
        $t0 = Get-Date
        $sw = [IntPtr]::Zero
        foreach ($shot in @(@(3.9, 'settings_remote_launcher_row'), @(7.6, 'settings_launcher'), @(9.8, 'settings_launcher_scrolled'))) {
            $wait = $t0.AddSeconds($shot[0]) - (Get-Date)
            if ($wait.TotalMilliseconds -gt 0) { Start-Sleep -Milliseconds ([int]$wait.TotalMilliseconds) }
            if ($sw -eq [IntPtr]::Zero) { $sw = Find-PiloxWindow 'PiloxSettings' -TargetPid $p.Id }
            if ($sw -eq [IntPtr]::Zero) { Write-Host "FAIL: no Settings window for $($shot[1])"; continue }
            $rc = New-Object PiloxNative+RECT
            [void][PiloxNative]::GetWindowRect($sw, [ref]$rc)
            $form = New-PatternWindow ($rc.Left - 24) ($rc.Top - 24) ($rc.Right - $rc.Left + 48) ($rc.Bottom - $rc.Top + 48) 'dark'
            [PiloxTop]::Topmost($sw)
            Wait-Pumping 700
            $w = $rc.Right - $rc.Left; $h = $rc.Bottom - $rc.Top
            $bmp = [PiloxScreen]::Capture($rc.Left, $rc.Top, $w, $h)
            $path = Join-Path $shots ($shot[1] + '.png')
            Save-Png $bmp $path
            Write-Host "saved $path (${w}x$h)"
            $bmp.Dispose()
            $form.Close(); $form.Dispose()
        }
        Stop-Pilox
    }
    if ($Themes) {
        foreach ($t in $themeIds) {
            foreach ($bg in @('bright', 'dark', 'white')) {
                $c = Capture-Island @('--view', 'settings') "${t}_$bg" $t 'notch' $bg
                $c.Bmp.Dispose()
            }
        }
        $c = Capture-Island @('--view', 'music') 'liquid-glass_music_white' 'liquid-glass' 'notch' 'white'
        $cx = [int](($c.Rect.Left + $c.Rect.Right) / 2 - $c.Rect.X)
        $s = $c.Rect.Scale
        Save-Zoom $c.Bmp ([int]($cx - 160 * $s)) 0 ([int](320 * $s)) ([int](40 * $s)) 3 (Join-Path $shots 'zoom_liquid-glass_strip_white.png')
        $c.Bmp.Dispose()
    }
    if ($Views) {
        foreach ($mode in @('notch', 'floating')) {
            foreach ($view in @('compact', 'music', 'settings')) {
                $c = Capture-Island @('--view', $view) "${mode}_$view" 'liquid-glass' $mode 'grey'
                $s = $c.Rect.Scale
                # Body centre x inside the capture (the capture may be clipped on the right).
                $cx = [int](($c.Rect.Left + $c.Rect.Right) / 2 - $c.Rect.X)
                $halfW = if ($view -eq 'compact') { 100 * $s } else { 210 * $s }
                $top = if ($mode -eq 'notch') { 0 } else { [int](8 * $s) }
                $bodyH = switch ($view) { 'compact' { 36 * $s } 'music' { 150 * $s } default { 278 * $s } }
                Save-Zoom $c.Bmp ([int]($cx - $halfW - 24)) $top 70 60 4 (Join-Path $shots "zoom_${mode}_${view}_topleft.png")
                Save-Zoom $c.Bmp ([int]($cx - $halfW - 12)) ([int]($top + $bodyH - 70)) 90 82 4 (Join-Path $shots "zoom_${mode}_${view}_bottomleft.png")
                if ($view -ne 'compact') {
                    Save-Zoom $c.Bmp ([int]($cx - 70)) $top 140 60 4 (Join-Path $shots "zoom_${mode}_${view}_strip.png")
                }
                $c.Bmp.Dispose()
            }
        }
    }
    if ($System) {
        foreach ($view in @('controls', 'notifications', 'settings')) {
            # The listeners register about 5.5 s after start; wait for their values.
            $c = Capture-Island @('--view', $view) "system_$view" 'liquid-glass' 'notch' 'grey'
            $c.Bmp.Dispose()
        }
    }
    if ($Data) {
        Add-Type -AssemblyName System.Windows.Forms
        $saved = New-Object System.Windows.Forms.DataObject; $savedCount = 0
        try { $src = [System.Windows.Forms.Clipboard]::GetDataObject(); foreach ($f in $src.GetFormats($false)) { try { $d = $src.GetData($f, $false); if ($null -ne $d) { $saved.SetData($f, $false, $d); $savedCount++ } } catch {} } } catch {}
        $fill = {
            Start-Sleep -Milliseconds 6500
            $bmp = New-Object System.Drawing.Bitmap 615, 303
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            $brush = New-Object System.Drawing.Drawing2D.LinearGradientBrush (New-Object System.Drawing.Rectangle 0, 0, 615, 303), ([System.Drawing.Color]::FromArgb(255, 60, 170, 120)), ([System.Drawing.Color]::FromArgb(255, 30, 60, 140)), 30.0
            $g.FillRectangle($brush, 0, 0, 615, 303); $g.Dispose()
            foreach ($t in @("https://example.com/pilox", "Meeting notes`r`n- shelf drag-out check`r`n- reminder at 5pm`r`n- clipboard cap 500", "The quick brown fox jumps over the lazy dog, then naps in the warm afternoon sun.")) {
                [System.Windows.Forms.Clipboard]::SetDataObject($t, $true, 10, 100); Start-Sleep -Milliseconds 300
            }
            [System.Windows.Forms.Clipboard]::SetDataObject($bmp, $true, 10, 100); $bmp.Dispose(); Start-Sleep -Milliseconds 300
        }
        try {
            # Both layouts of the grid/list toggle (settings.json "clip_list").
            $c = Capture-Island @('--view', 'clipboard') 'data_clipboard' 'liquid-glass' 'notch' 'grey' $fill 2500
            $c.Bmp.Dispose()
            $c = Capture-Island @('--view', 'clipboard') 'data_clipboard_list' 'liquid-glass' 'notch' 'grey' $fill 2500 '"clip_list": true, '
            $c.Bmp.Dispose()
        }
        finally {
            # The clipboard may be held open by another app for a moment: retry the restore.
            for ($try = 0; $try -lt 10; $try++) {
                try { if ($savedCount -gt 0) { [System.Windows.Forms.Clipboard]::SetDataObject($saved, $true) } else { [System.Windows.Forms.Clipboard]::Clear() }; break }
                catch { Start-Sleep -Milliseconds 200 }
            }
            Write-Host "owner clipboard restored ($savedCount formats)"
        }
        $files = Join-Path $script:Root 'target\shelftest'
        New-Item -ItemType Directory -Force $files | Out-Null
        foreach ($n in 'Report.pdf.txt', 'notes.txt', 'Budget 2027.txt', 'readme.txt', 'photo list.txt', 'todo.txt', 'draft.txt') { [System.IO.File]::WriteAllText((Join-Path $files $n), 'pilox shot') }
        $c = Capture-Island @('--demo', '30', '--scenario', 'shelf', '--shelf-test', $files) 'data_shelf' 'liquid-glass' 'notch' 'grey' $null 10500
        $c.Bmp.Dispose()
        Remove-Item -Recurse -Force $files -ErrorAction SilentlyContinue
        $c = Capture-Island @('--demo', '30', '--scenario', 'reminders') 'data_reminder_alert' 'liquid-glass' 'notch' 'grey' $null 13600
        $c.Bmp.Dispose()
        $c = Capture-Island @('--demo', '30', '--scenario', 'reminders') 'data_reminders' 'liquid-glass' 'notch' 'grey' $null 17000
        $c.Bmp.Dispose()
    }
    if ($Focus) {
        foreach ($shot in @(@('focus_card_idle', 2600), @('focus_card_active', 6200), @('focus_pill', 9600), @('focus_pill_paused', 12000), @('focus_complete', 17200))) {
            $c = Capture-Island @('--demo', '30', '--scenario', 'focus') $shot[0] 'liquid-glass' 'notch' 'grey' $null $shot[1] '"game_mode": "off", '
            $c.Bmp.Dispose()
        }
    }
    if ($Game) {
        $c = Capture-Island @('--view', 'widgets') 'widgets_tab' 'liquid-glass' 'notch' 'grey' $null 4500
        $c.Bmp.Dispose()
        $c = Capture-Island @('--demo', '30', '--scenario', 'game') 'game_strip' 'liquid-glass' 'notch' 'grey' $null 11000
        $c.Bmp.Dispose()
    }
    if ($Music) {
        $source = Start-MediaSource 40
        try {
            Start-Sleep -Seconds 4
            $c = Capture-Island (@('--view', 'music') + (Get-TestMediaArgs)) 'music_session' 'liquid-glass' 'notch' 'grey'
            $s = $c.Rect.Scale
            $x0 = [int](($c.Rect.Left + $c.Rect.Right) / 2 - $c.Rect.X - 210 * $s)
            Save-Zoom $c.Bmp ([int]($x0 + 4 * $s)) ([int](30 * $s)) ([int](90 * $s)) ([int](84 * $s)) 3 (Join-Path $shots 'zoom_music_artwork.png')
            Save-Zoom $c.Bmp ([int]($x0 + 296 * $s)) ([int](50 * $s)) ([int](112 * $s)) ([int](40 * $s)) 3 (Join-Path $shots 'zoom_music_transport.png')
            Save-Zoom $c.Bmp ([int]($x0 + 140 * $s)) ([int](104 * $s)) ([int](140 * $s)) ([int](40 * $s)) 3 (Join-Path $shots 'zoom_music_volume.png')
            $c.Bmp.Dispose()
        }
        finally { Stop-MediaSource $source }
    }
}
finally {
    Stop-Pilox
    & $restore
}
exit 0

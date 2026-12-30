# Full phase gate: fmt, clippy (code and tests), tests, release build, idle and active budgets,
# hit test, host-backdrop blur, capture exclusion, theme-switching soak with frame stats (media
# playing), media gates (CPU with the waveform, Music view memory, recovery, threads, sockets),
# first open after the start-up trim, ten media start/stop cycles (handles, private bytes,
# threads; then the idle private budget at rest after them), a paused session resting (private bytes back near the baseline, 0 ms CPU), start-up
# with a session already present, and the Phase 4 system gates (HUD on a scripted volume change, mic mute with exact
# restore, tool overlays leaving nothing behind, the notification probe), and the desktop clock
# gate (edit, drag, restyle through the demo; hit test; off/on leak check), and the Phase 5
# data gates (clipboard inserts, cap, exclusion formats and memory; shelf drop through OLE;
# reminder timing; the database closed at idle, checked in the idle step), and the Phase 6 gates
# (no sampler at idle, the game strip's CPU, memory and pointer target, the ETW session gone
# after exit and after a crash, all eight widgets pinned and unpinned), and the Phase 7 gates
# (the web drawer's ten open/close cycles on a local page with the Cold-tier module and child
# process checks, OBS absent, the REC / LIVE pill and export watch, the client against a fake
# obs-websocket server; the WebView2 loader absent at idle, checked in the idle step), and the
# Phase 8 gates (the Deck on loopback with one phone client and the refused requests, the agent
# hook round trip and the pipe at idle, the dock's exact restore of the owner's taskbar
# state, approved by the owner on 2026-11-18, and the 10-minute full-feature soak), and the
# Phase 9.1 gate (the owner's hang path replayed, the reopened field, the network read).
# Exit 1 on the first failure; exit 2 (INCOMPLETE, neither pass nor fail) when a step was
# invalidated by user input in every attempt. Windows PowerShell 5.1 compatible.
# -From <start of a step's name>: skips the steps before it, to go on after a failure that was not
# the program's (the exe must be the one those steps passed with); the last line says so.
param([string]$From = '')

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
. (Join-Path $PSScriptRoot 'native.ps1')

$script:skipping = $From -ne ''
function Test-Skip([string]$name) {
    if ($script:skipping -and $name -like "$From*") { $script:skipping = $false }
    return $script:skipping
}

function Step([string]$name, [scriptblock]$body) {
    if (Test-Skip $name) { return }
    Write-Host "== $name"
    & $body
    if ($LASTEXITCODE -ne 0) {
        Write-Host "verify: FAIL at '$name' (exit $LASTEXITCODE)"
        Stop-Pilox
        exit 1
    }
}

function Invoke-Check([string]$file, [string[]]$scriptArgs = @()) {
    powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot $file) @scriptArgs
}

# A measurement during which the user moved the pointer onto the island, opened the tray menu or
# copied something is invalid (the script prints INVALID and exits 2). An invalid attempt is
# neither a pass nor a fail: it is repeated, up to three attempts; a step still invalid after
# that is recorded and run again (three more attempts) after the other steps. Only a valid
# attempt's exit code counts. Thresholds never change.
$script:deferred = @()
function Invoke-Attempts([string]$name, [string]$file, [string[]]$scriptArgs) {
    for ($attempt = 1; $attempt -le 3; $attempt++) {
        # Out-Host: the child's output must not become this function's return value.
        Invoke-Check $file $scriptArgs | Out-Host
        if ($LASTEXITCODE -ne 2) { return $true }
        Write-Host "'$name' attempt $attempt INVALID (user input): not counted; repeating"
        Start-Sleep -Seconds 10
    }
    return $false
}
function Measure-Step([string]$name, [string[]]$scriptArgs = @(), [string]$file = 'measure.ps1') {
    if (Test-Skip $name) { return }
    Write-Host "== $name"
    if (Invoke-Attempts $name $file $scriptArgs) {
        if ($LASTEXITCODE -ne 0) {
            Write-Host "verify: FAIL at '$name' (exit $LASTEXITCODE)"
            Stop-Pilox
            exit 1
        }
        return
    }
    Write-Host "'$name' invalid in three attempts: recorded, retried after the other steps"
    $script:deferred += , @($name, $file, $scriptArgs)
}

# A running instance would lock the exe and skew measurements.
Stop-Pilox

Step 'cargo fmt --check' { cargo fmt --check }
Step 'cargo clippy' { cargo clippy --release --all-targets -- -D warnings }
Step 'cargo test' { cargo test }
if (Get-Command node -ErrorAction SilentlyContinue) { Step 'seal (the phone page''s cryptography against the standards)' { node scripts\seal.mjs } } else { Write-Host 'seal.mjs skipped: no Node on this PC' }
Step 'cargo build --release' { cargo build --release }
Measure-Step 'measure (idle)'
Measure-Step 'measure (active, settings view)' @('-Scenario', 'settings')
Step 'hittest' { Invoke-Check 'hittest.ps1' }
Step 'backdrop blur' { Invoke-Check 'spike_backdrop.ps1' }
Measure-Step 'lens (real Liquid Glass: at rest, hidden, frames, cycles)' @() 'lens.ps1'
Measure-Step 'widget glass (Clear widgets: at rest, gone, rounds)' @() 'widgetglass.ps1'
Measure-Step 'pause (nothing runs behind a full-screen app, and it is back at once)' @() 'pause.ps1'
Step 'capture exclusion' { Invoke-Check 'capture.ps1' }
Measure-Step 'measure -Soak' @('-Soak')
Measure-Step 'measure -Media (Phase 3 G3-G6)' @('-Media')
Measure-Step 'measure -Reopen (first open after the start-up trim)' @('-Reopen')
Measure-Step 'measure -MediaCycles -DeviceMemory (ten media sessions, private at rest after them)' @('-MediaCycles', '-DeviceMemory')
Measure-Step 'measure -PausedRest (paused session gives its artwork back)' @('-PausedRest')
Measure-Step 'measure -StartWithMedia (session present at start-up)' @('-StartWithMedia')
Measure-Step 'system -Volume (Phase 4 G3)' @('-Volume') 'system.ps1'
Measure-Step 'system -Mic (Phase 4 G4)' @('-Mic') 'system.ps1'
Measure-Step 'system -Tools (Phase 4 G5)' @('-Tools') 'system.ps1'
Measure-Step 'system -Probe (Phase 4 G6)' @('-Probe') 'system.ps1'
Measure-Step 'system -Capture (Step 3a: Screenshot, Region)' @('-Capture') 'system.ps1'
Measure-Step 'system -Record (Step 3b: native recording, at rest after Stop)' @('-Record') 'system.ps1'
Measure-Step 'measure -Record (Step 3b: recording-only active budget 200 MB)' @('-Record')
Measure-Step 'widgets -Demo (desktop clock)' @('-Demo') 'widgets.ps1'
Measure-Step 'measure (active, clipboard view)' @('-Scenario', 'clipboard')
Measure-Step 'data -Clipboard (Phase 5 G2 G3 G5)' @('-Clipboard') 'data.ps1'
Measure-Step 'data -Shelf (Phase 5 G4)' @('-Shelf') 'data.ps1'
Measure-Step 'data -Reminder (Phase 5 G6)' @('-Reminder') 'data.ps1'
Measure-Step 'game (Phase 6 G2 G3 G4 G6)' @() 'game.ps1'
Measure-Step 'widgets -Pins (Phase 6 G5)' @('-Pins') 'widgets.ps1'
Measure-Step 'web (Phase 7 G2 G3 G4: ten drawer cycles)' @() 'web.ps1'
Measure-Step 'creator -Absent (Phase 7 G5: OBS absent)' @('-Absent') 'creator.ps1'
Measure-Step 'creator -Demo (REC / LIVE pill, export watch)' @('-Demo') 'creator.ps1'
Measure-Step 'creator -Fake (obs-websocket client, fake server)' @('-Fake') 'creator.ps1'
Measure-Step 'deck (Phase 8 G3 G4: loopback Deck, one client, refused requests)' @() 'deck.ps1'
Measure-Step 'pairing (the card that asks about a new phone)' @() 'pairing.ps1'
Measure-Step 'agents -Ask (permission card, false pipe server, long command)' @('-Ask') 'agents.ps1'
Measure-Step 'agents (Phase 8 G2 G5: pipe at idle, hook round trip)' @() 'agents.ps1'
Measure-Step 'taskbar (Phase 8 G6: the owner taskbar state restored exactly)' @() 'taskbar.ps1'
Measure-Step 'dockpanels (1.0.0 bugs: clock over windows, hidden icons with Start, panels that stayed)' @() 'dockpanels.ps1'
Step 'setup (install, update, remove, as a test instance)' { Invoke-Check 'setup.ps1' }
Measure-Step 'wallpaper (a video behind the icons, a picture and back)' @() 'wallpaper.ps1'
Measure-Step 'fix (Phase 9.1: the hang path, field reopen, network read, loopback Deck)' @() 'fix.ps1'
Measure-Step 'soak (Phase 8 G7: 10-minute full-feature soak)' @() 'soak.ps1'

# Steps that were invalid in all three attempts, run again now.
$unmeasured = @()
foreach ($d in $script:deferred) {
    $name = $d[0]
    Write-Host "== $name (retry of an invalid step)"
    if (Invoke-Attempts $name $d[1] $d[2]) {
        if ($LASTEXITCODE -ne 0) {
            Write-Host "verify: FAIL at '$name' (exit $LASTEXITCODE)"
            Stop-Pilox
            exit 1
        }
    } else { $unmeasured += $name }
}

Stop-Pilox
if ($unmeasured.Count -gt 0) {
    # Not a pass and not a fail: these gates were never measured without user input.
    Write-Host "verify: INCOMPLETE - invalid (user input) in every attempt: $($unmeasured -join '; ')"
    exit 2
}
if ($script:skipping) { Write-Host "verify: no step starts with '$From'"; exit 1 }
Write-Host $(if ($From) { "verify: PASS from '$From' on" } else { 'verify: PASS' })
exit 0

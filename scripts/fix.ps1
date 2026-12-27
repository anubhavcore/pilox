# Phase 9.1 gates. `--demo 26 --scenario fix` replays the owner's 12:34 hang path through the
# demo intents (no input is injected): since Step 5b the Settings window's Panels page, the
# weather field focused, then focused again while focused (twice within 50 ms), a refused entry; then the Controls and Notifications
# tabs, the Deck tab with the network read (reads only, no socket) and the Deck on loopback and
# off. Nothing here writes the owner's brightness, radios, Night light, Focus or power mode.
#   H1: T0 never stalls: the run exits on time, no "t0 stall" or "t0 slow handler" line, and the
#       field's refusal is logged (the reopened field still has its target).
#   H2: a re-focus of the focused field changes nothing (one focus, no second key owner, and
#       the island's text input never opens for a window field), and the network read logged
#       its decision (never an address).
#   H3: the Deck bound loopback in the scripted run (auto_lan=false) and stopped.
# Exit 1 on a failed gate, 2 when real user input invalidated the run.

. (Join-Path $PSScriptRoot 'native.ps1')

$fail = $false
function Fail([string]$msg) { Write-Host "FAIL: $msg"; $script:fail = $true }
function Get-PiloxLog($proc) {
    $lines = @(Read-PiloxLogLines)
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) { if ($lines[$i] -match "pilox start pid=$($proc.Id) ") { $start = $i } }
    if ($start -lt 0) { return @() }
    return $lines[$start..($lines.Count - 1)]
}

$offsetArgs = @(Get-OffsetArgs)
$restore = Use-DefaultSettings
try {
    Remove-TestData
    $p = Start-Pilox (@('--demo', '26', '--scenario', 'fix') + $offsetArgs)
    if (-not $p.WaitForExit(40000)) {
        Fail 'H1 Pilox did not exit within 40 s of a 26 s demo (T0 hung)'
        Stop-Pilox
    }
    $log = @(Get-PiloxLog $p)
    if (@($log | Where-Object { $_ -match $script:UserActivity }).Count -gt 0) {
        Write-Host 'INVALID: user input during the run'
        exit 2
    }
    $log | Where-Object { $_ -match 'text: field|settings: field|deck: |t0 |demo step 4' } | ForEach-Object { Write-Host "log: $_" }
    if (@($log | Where-Object { $_ -match 't0 stall|t0 slow handler|panic' }).Count -gt 0) { Fail 'H1 a T0 stall, slow handler or panic was logged' }
    if (-not ($log | Where-Object { $_ -match 'settings: field Place saved=false' })) { Fail 'H1 the reopened field lost its target (no refusal logged)' }
    if (-not ($log | Where-Object { $_ -match 'pilox exit code=0' })) { Fail 'H1 no clean exit line' }
    $opens = @($log | Where-Object { $_ -match 'text: field open' }).Count
    $focus = @($log | Where-Object { $_ -match 'settings: field Place focused' }).Count
    Write-Host "H2 window field focused=$focus island inputs opened=$opens"
    if ($focus -ne 1 -or $opens -ne 0) { Fail "H2 expected 1 focus and no island input, got $focus and $opens" }
    $probe = @($log | Where-Object { $_ -match 'deck: network probe' })
    if ($probe.Count -ne 1) { Fail 'H2 no network decision logged' }
    if (@($probe | Where-Object { $_ -match '\d+\.\d+\.\d+\.\d+' }).Count -gt 0) { Fail 'H2 an address was logged' }
    if (-not ($log | Where-Object { $_ -match 'deck: starting auto_lan=false' })) { Fail 'H3 the scripted Deck did not stay on loopback' }
    if (-not ($log | Where-Object { $_ -match 'deck: stopped' })) { Fail 'H3 the Deck did not stop' }
} finally {
    Stop-Pilox
    Remove-TestData
    & $restore
}
if ($fail) { exit 1 }
Write-Host 'fix: PASS'
exit 0

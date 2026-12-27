# The installer (src/platform/setup.rs), about 20 s, as a test instance: every name it uses ends in
# ".test", so the owner's own Pilox, its settings and its entry in Windows' list of apps are
# not touched, and neither are the agents' settings.
#   I1 a setup program (pilox.exe with its companions packed in) puts the files, the Start menu entry and the entry in the list of apps there.
#   I2 the installed Pilox runs, and installing again closes it, replaces it and keeps the settings.
#   I3 removing closes the running Pilox and leaves no file, no entry and no Start menu link, but
#      keeps a file that is not Pilox's and the settings.
# Exit 1 on a failed check.
. (Join-Path $PSScriptRoot 'native.ps1')
. (Join-Path $PSScriptRoot 'packing.ps1')
$fail = $false
function Fail([string]$m) { Write-Host "FAIL: $m"; $script:fail = $true }
$dir = Join-Path $env:LOCALAPPDATA 'Programs\Pilox.test'
$link = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Pilox.test.lnk'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Pilox.test'
$removal = Join-Path $env:TEMP 'Pilox.test-removal.exe'
$from = Join-Path $script:Root 'target\setup-from'
function Invoke-Setup([string]$exe, [string[]]$task = @()) {
    $p = Start-Process $exe -ArgumentList ($task + @('--quiet', $script:TestFlag)) -PassThru
    if (-not $p.WaitForExit(20000)) { Stop-Process -Id $p.Id -Force; Fail "$task did not end"; return -1 }
    return $p.ExitCode
}
function Get-Installed { return @(Get-Process pilox -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" }) }
if ((Test-Path $dir) -or (Test-Path $key)) { throw "a test installation is there already: look at $dir" }
$restore = Use-DefaultSettings
try {
    New-Item -ItemType Directory -Force $from | Out-Null
    [IO.File]::WriteAllText((Join-Path $from 'notices'), 'notices')
    # The setup program may have any name; the installed one is pilox.exe.
    $setup = Join-Path $from 'anything.exe'
    New-PiloxSetup $script:Exe (Join-Path (Split-Path -Parent $script:Exe) 'WebView2Loader.dll') (Join-Path $from 'notices') $setup
    $code = Invoke-Setup $setup
    if ($code -ne 0) { Fail "I1 the setup program ended with $code" }
    $there = @(Get-ChildItem $dir -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    Write-Host "I1 files: $($there -join ', '); Start menu $(Test-Path $link); listed $(Test-Path $key)"
    foreach ($f in 'pilox.exe', 'WebView2Loader.dll', 'THIRD-PARTY-NOTICES.txt') { if ($there -notcontains $f) { Fail "I1 $f is missing" } }
    if (@($there | Where-Object { $_ -like '*.new' }).Count) { Fail 'I1 a half-copied file is left' }
    if (-not (Test-Path $link)) { Fail 'I1 no Start menu entry' }
    else {
        $l = (New-Object -ComObject WScript.Shell).CreateShortcut($link)
        if ($l.TargetPath -ne (Join-Path $dir 'pilox.exe')) { Fail "I1 the Start menu entry starts '$($l.TargetPath)'" }
    }
    $e = Get-ItemProperty $key -ErrorAction SilentlyContinue
    if (-not $e) { Fail 'I1 not in the list of apps' }
    else {
        Write-Host "I1 listed as '$($e.DisplayName)' $($e.DisplayVersion), $($e.EstimatedSize) KB, removes with: $($e.UninstallString)"
        if ($e.UninstallString -notlike "`"$dir\pilox.exe`" --uninstall*") { Fail 'I1 the uninstall command' }
        if ($e.EstimatedSize -lt 1000) { Fail 'I1 the size' }
    }
    $p = Start-Process (Join-Path $dir 'pilox.exe') -ArgumentList $script:TestFlag -PassThru
    $script:StartedPids += $p.Id
    Start-Sleep -Seconds 3
    if (@(Get-Installed).Count -ne 1) { Fail 'I2 the installed Pilox does not run' }
    [IO.File]::WriteAllText((Join-Path $dir 'mine.txt'), 'not Pilox''s')
    $code = Invoke-Setup $setup
    Write-Host "I2 installed over the running one: exit $code, still running $(-not $p.HasExited)"
    if ($code -ne 0 -or -not $p.HasExited) { Fail 'I2 the update' }
    if (-not (Test-Path $script:SettingsPath)) { Fail 'I2 the settings are gone' }
    $p = Start-Process (Join-Path $dir 'pilox.exe') -ArgumentList $script:TestFlag -PassThru
    $script:StartedPids += $p.Id
    Start-Sleep -Seconds 3
    $code = Invoke-Setup (Join-Path $dir 'pilox.exe') '--uninstall'
    $t = Get-Date
    while ((Test-Path (Join-Path $dir 'pilox.exe')) -and ((Get-Date) - $t).TotalSeconds -lt 10) { Start-Sleep -Milliseconds 100 }
    Start-Sleep -Milliseconds 500
    $left = @(Get-ChildItem $dir -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    Write-Host "I3 removed: exit $code, running $(-not $p.HasExited), left in the folder: $($left -join ', '); Start menu $(Test-Path $link); listed $(Test-Path $key)"
    if ($code -ne 0 -or -not $p.HasExited) { Fail 'I3 --uninstall' }
    if (($left -join ',') -ne 'mine.txt') { Fail 'I3 files' }
    if ((Test-Path $link) -or (Test-Path $key)) { Fail 'I3 an entry is left' }
    if (-not (Test-Path $script:SettingsPath)) { Fail 'I3 a quiet removal took the settings' }
}
finally {
    foreach ($q in Get-Installed) { Stop-Process -Id $q.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item (Join-Path $dir 'mine.txt') -ErrorAction SilentlyContinue
    if ((Test-Path $dir) -and @(Get-ChildItem $dir).Count -eq 0) { Remove-Item $dir }
    Remove-Item $removal -ErrorAction SilentlyContinue
    Remove-Item $from -Recurse -ErrorAction SilentlyContinue
    & $restore
}
if ($fail) { Write-Host 'setup: FAIL'; exit 1 }
Write-Host 'setup: PASS'
exit 0

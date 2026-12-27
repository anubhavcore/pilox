# Copies the owner's real pilox.log (and pilox.1.log) into target\ownerlog\ for diagnosis.
#
# Why this script exists (Phase 9.1): the agents that build and verify Pilox run inside the
# Claude desktop app, an MSIX-packaged app. Its child processes see %AppData% through the
# package's file-system virtualisation: reads of %AppData%\Pilox go to
# %LocalAppData%\Packages\Claude_<id>\LocalCache\Roaming\Pilox once a file was written there,
# so pilox.log looked untouched while the owner's own Pilox (started from Explorer, outside the
# package) was writing the real file. A process that Explorer starts runs outside the package
# and sees the real folder, so the copy is made by a batch file Explorer opens.
#
# Reads only the two log files (which never hold private data, docs/RULES.md section 7); writes only
# target\ownerlog\ in this repository.
param([int]$WaitSeconds = 10)

$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'target\ownerlog'
New-Item -ItemType Directory -Force $out | Out-Null
Remove-Item (Join-Path $out 'pilox*.log'), (Join-Path $out 'done.txt') -ErrorAction SilentlyContinue
$bat = Join-Path $out 'copy.bat'
# Each line in parentheses: in PowerShell the comma binds tighter than +.
@(
    ('@copy /y "%APPDATA%\Pilox\pilox.log" "' + $out + '\pilox.log" > nul'),
    ('@if exist "%APPDATA%\Pilox\pilox.1.log" copy /y "%APPDATA%\Pilox\pilox.1.log" "' + $out + '\pilox.1.log" > nul'),
    ('@echo done > "' + $out + '\done.txt"')
) | Set-Content -Path $bat -Encoding ascii
Start-Process explorer.exe -ArgumentList $bat
$deadline = (Get-Date).AddSeconds($WaitSeconds)
while (-not (Test-Path (Join-Path $out 'done.txt')) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 200 }
Remove-Item $bat -ErrorAction SilentlyContinue
if (-not (Test-Path (Join-Path $out 'pilox.log'))) { Write-Host 'ownerlog: no copy made (Explorer did not run the batch file in time)'; exit 1 }
$log = Join-Path $out 'pilox.log'
Write-Host "ownerlog: copied to $out"
Get-Content $log | Select-String -Pattern 'pilox start' | Select-Object -Last 5 | ForEach-Object { Write-Host "  $_" }
exit 0

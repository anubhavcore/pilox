# Registers the Pilox sparse package so pilox.exe gets package identity (needed only by the
# notification mirror, ARCHITECTURE §9.12). MANUAL STEP FOR THE OWNER: nothing runs unless
# -IUnderstand is passed. This script never creates, imports or trusts a certificate; you supply
# a code-signing PFX whose subject equals the Publisher in AppxManifest.xml and whose root you
# have chosen to trust yourself. It needs the Windows SDK tools makeappx.exe and signtool.exe.
#
#   powershell -ExecutionPolicy Bypass -File packaging\register.ps1 -IUnderstand `
#       -Pfx C:\path\to\pilox-signing.pfx -SdkBin "C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64"
#
# Undo: Get-AppxPackage Pilox.Island | Remove-AppxPackage
#
# The exe must also carry the identity in its embedded manifest (app.manifest), added at the
# same time as registration:
#   <msix xmlns="urn:schemas-microsoft-com:msix.v1" publisher="CN=Pilox Local"
#         packageName="Pilox.Island" applicationId="Pilox" />
param([switch]$IUnderstand, [string]$Pfx = '', [string]$SdkBin = '')

$ErrorActionPreference = 'Stop'
if (-not $IUnderstand) {
    Write-Host 'Nothing done. Read the header of this script, then run it with -IUnderstand -Pfx <file> -SdkBin <dir>.'
    exit 1
}
if (-not (Test-Path $Pfx)) { throw "PFX not found: $Pfx" }
$makeappx = Join-Path $SdkBin 'makeappx.exe'
$signtool = Join-Path $SdkBin 'signtool.exe'
foreach ($t in $makeappx, $signtool) { if (-not (Test-Path $t)) { throw "missing $t" } }

$here = $PSScriptRoot
$root = Split-Path -Parent $here
$exeDir = Join-Path $root 'target\release'
$stage = Join-Path $root 'target\package'
$msix = Join-Path $root 'target\pilox-sparse.msix'
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $here 'AppxManifest.xml') $stage
# The manifest needs a logo; a plain generated one keeps binaries out of the repository.
Add-Type -AssemblyName System.Drawing
$bmp = New-Object System.Drawing.Bitmap 150, 150
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.Clear([System.Drawing.Color]::FromArgb(255, 245, 169, 192))
$g.Dispose(); $bmp.Save((Join-Path $stage 'logo.png'), [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()

& $makeappx pack /d $stage /p $msix /nv /o
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }
$pw = Read-Host -AsSecureString 'PFX password'
$plain = [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($pw))
& $signtool sign /fd SHA256 /f $Pfx /p $plain $msix
if ($LASTEXITCODE -ne 0) { throw 'signtool failed' }
Add-AppxPackage -Path $msix -ExternalLocation $exeDir
Write-Host "registered; external location $exeDir"

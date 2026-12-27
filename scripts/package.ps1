# Makes what people download: target\package\PiloxSetup.exe, one file that installs Pilox for
# the Windows user who starts it, without administrator rights (src/platform/setup.rs). The same
# files lie in target\package\files. Needs no tool beside cargo.
#   scripts\package.ps1                         unsigned: SmartScreen warns whoever downloads it
#   scripts\package.ps1 -Thumbprint <sha1>      signs with a certificate of the user's store
#   scripts\package.ps1 -Pfx <file>             signs with a .pfx file (asks for its password)
# -NoBuild packs the pilox.exe that is there. This script never makes, imports or trusts a certificate.
param([string]$Thumbprint = '', [string]$Pfx = '', [string]$Timestamp = 'http://timestamp.digicert.com', [switch]$NoBuild)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'packing.ps1')
$root = Split-Path -Parent $PSScriptRoot
$out = Join-Path $root 'target\package'
$files = Join-Path $out 'files'

if (-not $NoBuild) { Invoke-ReleaseBuild $root }
New-Item -ItemType Directory -Force $files | Out-Null
foreach ($f in 'pilox.exe', 'WebView2Loader.dll') { Copy-Item (Join-Path $root "target\release\$f") $files -Force }

# The licences of everything that ships ask for their text to go with it.
function Get-Notices {
    $sb = New-Object System.Text.StringBuilder
    $rule = '=' * 78
    $read = { param($f) (Get-Content (Join-Path $root $f) -Raw -Encoding UTF8).Trim() }
    [void]$sb.AppendLine("$(& $read 'NOTICE.md')`r`n`r`n$rule`r`nPilox: the GNU General Public License`r`n$rule`r`n$(& $read 'LICENSE')`r`n")
    [void]$sb.AppendLine("Pilox contains the software, the font and the icons below. Their authors' notices follow.`r`n")
    Push-Location $root
    # cargo warns on stderr, which Windows PowerShell would take for a failure.
    $ErrorActionPreference = 'Continue'
    try { $tree = & cargo tree -e normal --prefix none --format '{p}|{l}' 2>$null } finally { Pop-Location; $ErrorActionPreference = 'Stop' }
    $crates = $tree | ForEach-Object { $_ -replace ' \(\*\)$', '' } | Where-Object { $_ -notmatch '^pilox |\(proc-macro\)' } | Sort-Object -Unique
    if (@($crates).Count -lt 20) { throw 'cargo tree gave no crates' }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $src = Get-ChildItem (Join-Path $cargoHome 'registry\src') -Directory
    foreach ($c in $crates) {
        $what, $licence = $c -split '\|', 2
        $name, $version = $what -split ' v'
        $dir = $src | ForEach-Object { Join-Path $_.FullName "$name-$version" } | Where-Object { Test-Path $_ } | Select-Object -First 1
        $text = $null
        if ($dir) {
            $all = Get-ChildItem $dir -File | Where-Object { $_.Name -match '^(licen[sc]e|copying|unlicense)' }
            # MIT where there is a choice: it is the shortest.
            $pick = @($all | Where-Object { $_.Name -match 'mit' }) + @($all | Where-Object { $_.Name -notmatch 'apache' }) + @($all) | Select-Object -First 1
            if ($pick) { $text = Get-Content $pick.FullName -Raw -Encoding UTF8 }
        }
        if (-not $text) { $text = "No licence file came with it. Its author licenses it under: $licence." }
        [void]$sb.AppendLine("$rule`r`n$name $version ($licence)`r`n$rule`r`n$($text.Trim())`r`n")
    }
    [void]$sb.AppendLine("$rule`r`nThe Rust standard library (MIT OR Apache-2.0)`r`n$rule`r`nCopyright (c) The Rust Project Contributors. https://www.rust-lang.org`r`n")
    [void]$sb.AppendLine("$rule`r`nWebView2Loader.dll (Microsoft Edge WebView2 SDK)`r`n$rule`r`n$(& $read 'licenses\WebView2.txt')`r`n")
    [void]$sb.AppendLine("$rule`r`nMaterial Icons (Google, Apache-2.0), on the phone's page`r`n$rule`r`n$(& $read 'licenses\Apache-2.0.txt')`r`n")
    [void]$sb.AppendLine("$rule`r`nQuicksand (SIL Open Font License 1.1)`r`n$rule`r`n$(& $read 'assets\fonts\OFL.txt')")
    return $sb.ToString() -replace "(?<!`r)`n", "`r`n"
}
[IO.File]::WriteAllText((Join-Path $files 'THIRD-PARTY-NOTICES.txt'), (Get-Notices), (New-Object Text.UTF8Encoding $true))

$cert = $null
if ($Thumbprint) { $cert = Get-Item "Cert:\CurrentUser\My\$Thumbprint" }
elseif ($Pfx) { $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $Pfx, (Read-Host 'Password of the .pfx' -AsSecureString) }
function Add-Signature([string]$path) {
    if (-not $cert) { return }
    $r = Set-AuthenticodeSignature -FilePath $path -Certificate $cert -HashAlgorithm SHA256 -TimestampServer $Timestamp
    if ($r.Status -ne 'Valid') { throw "signing $(Split-Path -Leaf $path): $($r.StatusMessage)" }
}
Add-Signature (Join-Path $files 'pilox.exe')

$setup = Join-Path $out 'PiloxSetup.exe'
New-PiloxSetup (Join-Path $root 'target\release\pilox.exe') (Join-Path $files 'WebView2Loader.dll') (Join-Path $files 'THIRD-PARTY-NOTICES.txt') $setup
Add-Signature $setup

$v = (Get-Item $setup).VersionInfo
Write-Host ("{0} {1}, {2:N2} MB, {3}" -f $v.ProductName, $v.FileVersion, ((Get-Item $setup).Length / 1MB), $(if ($cert) { "signed by $($cert.Subject)" } else { 'NOT SIGNED: Windows SmartScreen will warn whoever downloads it' }))
Write-Host "SHA-256 $((Get-FileHash $setup -Algorithm SHA256).Hash)"
Write-Host $setup

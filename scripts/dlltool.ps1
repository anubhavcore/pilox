# Once per PC, before the first build: gives Rust the import library tool that the `windows` libraries need
# (without it: "error calling dlltool 'dlltool.exe': program not found"). It is a copy of LLVM's archiver,
# which comes with Rust's own llvm-tools component (rust-toolchain.toml asks for it) and acts as dlltool under
# that name. Nothing is downloaded from anywhere else. A dlltool.exe that is there already is left alone.
#   powershell -ExecutionPolicy Bypass -File scripts\dlltool.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$bin = Join-Path $cargoHome 'bin'
$tool = Join-Path $bin 'dlltool.exe'
if (Test-Path $tool) { Write-Host "there already: $tool"; exit 0 }
Push-Location $root
try {
    # In this folder rustc is the pinned toolchain's, which rustup installs at the first call.
    $about = & rustc -vV
    if ($LASTEXITCODE -ne 0) { throw 'rustc does not run: install Rust from https://rustup.rs first' }
    $target = 'x86_64-pc-windows-gnu'
    if ($about -notcontains "host: $target") { throw "Pilox is built with Rust's $target host: run 'rustup set default-host $target' first" }
    $sysroot = & rustc --print sysroot
}
finally { Pop-Location }
$ar = Join-Path $sysroot "lib\rustlib\$target\bin\llvm-ar.exe"
if (-not (Test-Path $ar)) { throw "missing $ar (run 'rustup component add llvm-tools' in this folder)" }
New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item $ar $tool
Write-Host "made $tool"

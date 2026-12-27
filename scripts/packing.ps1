# Makes a setup program out of pilox.exe by packing its companions into it (src/platform/setup.rs,
# `packed`): started from anywhere but its installed place, it installs itself. Dot-source this
# file (package.ps1, setup.ps1, store.ps1).
# The release build of what is given away. Panic messages carry source paths, so a user's log would name
# the person who built Pilox: their home folder is taken out of them.
function Invoke-ReleaseBuild([string]$Root) {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:PATH = "$(Join-Path $cargoHome 'bin');$env:PATH"
    # The last one that matches counts. TOML takes a path in single quotes as it is.
    $flags = "'--remap-path-prefix=$env:USERPROFILE=~','--remap-path-prefix=$(Join-Path $cargoHome 'registry\src')=crates'"
    Push-Location $Root
    try { & cargo build --release --locked --config "target.x86_64-pc-windows-gnu.rustflags=[$flags]"; if ($LASTEXITCODE -ne 0) { throw 'the build failed' } } finally { Pop-Location }
}
if (-not ('PiloxPack' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class PiloxPack {
    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)] static extern IntPtr BeginUpdateResource(string f, bool clear);
    [DllImport("kernel32", SetLastError = true)] static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] d, int n);
    [DllImport("kernel32", SetLastError = true)] static extern bool EndUpdateResource(IntPtr h, bool discard);
    public static void Add(string exe, int id, byte[] d, int id2, byte[] d2) {
        IntPtr h = BeginUpdateResource(exe, false);
        if (h == IntPtr.Zero) throw new Win32Exception();
        // Type 10: raw data.
        if (!UpdateResource(h, (IntPtr)10, (IntPtr)id, 0, d, d.Length) || !UpdateResource(h, (IntPtr)10, (IntPtr)id2, 0, d2, d2.Length)) throw new Win32Exception();
        if (!EndUpdateResource(h, false)) throw new Win32Exception();
    }
}
'@
}
function New-PiloxSetup([string]$Exe, [string]$Loader, [string]$Notices, [string]$Out) {
    Copy-Item $Exe $Out -Force
    [PiloxPack]::Add($Out, 201, [IO.File]::ReadAllBytes($Loader), 202, [IO.File]::ReadAllBytes($Notices))
}

# Makes the package for the Microsoft Store: target\store\Pilox_<version>_x64.msix. Needs no tool
# and no certificate: Windows' own packaging component (AppxPackaging.dll) writes it and checks the
# manifest, and the Store signs it after certification.
#   scripts\store.ps1 -Name 12345Pilox -Publisher 'CN=...' -PublisherName 'Your name'
# The three values are in Partner Center > the app > Product identity, and are kept in
# packaging\store\identity.json for the next time. Without them the package gets test values: it
# proves that everything fits, and the Store refuses it.
# -NoBuild packs the pilox.exe that is there. -Layout leaves the loose files in target\store\layout
# (for `Add-AppxPackage -Register` with developer mode on).
param([string]$Name = '', [string]$Publisher = '', [string]$PublisherName = '', [string]$Display = 'Pilox', [switch]$NoBuild, [switch]$Layout)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'packing.ps1')
$out = Join-Path $root 'target\store'
$dir = Join-Path $out 'layout'
$saved = Join-Path $root 'packaging\store\identity.json'
$test = $false
if ($Name -and $Publisher -and $PublisherName) {
    [IO.File]::WriteAllText($saved, (@{ name = $Name; publisher = $Publisher; publisherName = $PublisherName; display = $Display } | ConvertTo-Json))
}
elseif ($Name -or $Publisher -or $PublisherName) { throw 'give -Name, -Publisher and -PublisherName together' }
elseif (Test-Path $saved) { $i = Get-Content $saved -Raw | ConvertFrom-Json; $Name = $i.name; $Publisher = $i.publisher; $PublisherName = $i.publisherName; $Display = $i.display }
else { $test = $true; $Name = 'Pilox.Test'; $Publisher = 'CN=Pilox Test'; $PublisherName = 'Pilox (test)' }

if (-not $NoBuild) { Invoke-ReleaseBuild $root }
$exe = Join-Path $root 'target\release\pilox.exe'
$v = [version](Get-Item $exe).VersionInfo.FileVersion
# The Store keeps the fourth number for itself, and takes nothing below 1.
$version = "$($v.Major).$($v.Minor).$([math]::Max(0, $v.Build)).0"
if ($v.Major -lt 1) { throw "the Store needs version 1.0.0 or later, pilox.exe is $v" }

if (Test-Path $dir) { Remove-Item $dir -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $dir 'Assets') | Out-Null
Copy-Item $exe, (Join-Path $root 'target\release\WebView2Loader.dll') $dir
$notices = Join-Path $root 'target\package\files\THIRD-PARTY-NOTICES.txt'
if (-not (Test-Path $notices)) { throw 'run scripts\package.ps1 first: it writes the licence notices' }
Copy-Item $notices $dir
Copy-Item (Join-Path $root 'packaging\store\Assets\*.png') (Join-Path $dir 'Assets')
$xml = [IO.File]::ReadAllText((Join-Path $root 'packaging\store\AppxManifest.xml'))
$esc = { param($s) [Security.SecurityElement]::Escape($s) }
foreach ($p in @(@('@NAME@', $Name), @('@PUBLISHER@', $Publisher), @('@PUBLISHER_NAME@', $PublisherName), @('@DISPLAY@', $Display), @('@VERSION@', $version))) { $xml = $xml.Replace($p[0], (& $esc $p[1])) }
[IO.File]::WriteAllText((Join-Path $dir 'AppxManifest.xml'), $xml)

Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class PiloxStore {
    [StructLayout(LayoutKind.Sequential)] struct Settings { [MarshalAs(UnmanagedType.Bool)] public bool forceZip32; [MarshalAs(UnmanagedType.IUnknown)] public object hash; }
    [ComImport, Guid("beb94909-e451-438b-b5a7-d79e767b75d8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IFactory {
        [return: MarshalAs(UnmanagedType.Interface)] IWriter CreatePackageWriter(IStream to, ref Settings s);
        [return: MarshalAs(UnmanagedType.Interface)] IReader CreatePackageReader(IStream from);
    }
    [ComImport, Guid("9099e33b-246f-41e4-881a-008eb613f858"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IWriter {
        void AddPayloadFile([MarshalAs(UnmanagedType.LPWStr)] string name, [MarshalAs(UnmanagedType.LPWStr)] string type, int compression, IStream data);
        void Close(IStream manifest);
    }
    [ComImport, Guid("b5c49650-99bc-481c-9a34-3d53a4106708"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IReader { }
    [DllImport("shlwapi", CharSet = CharSet.Unicode, PreserveSig = false)] static extern void SHCreateStreamOnFileEx(string file, uint mode, uint attributes, bool create, IStream template, out IStream s);
    [DllImport("urlmon", CharSet = CharSet.Unicode, PreserveSig = false)] static extern void CreateUri(string uri, uint flags, IntPtr reserved, [MarshalAs(UnmanagedType.IUnknown)] out object u);
    static IStream Open(string f, bool write) { IStream s; SHCreateStreamOnFileEx(f, write ? 0x1011u : 0x20u, 0x80, write, null, out s); return s; }
    static IFactory Factory() { return (IFactory)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("5842a140-ff9f-4166-8f5c-62f5b7b0c781"))); }
    static string TypeOf(string f) {
        switch (Path.GetExtension(f).ToLowerInvariant()) {
            case ".exe": case ".dll": return "application/x-msdownload";
            case ".png": return "image/png";
            case ".txt": return "text/plain";
            default: return "application/octet-stream";
        }
    }
    public static int Pack(string dir, string to) {
        Settings s = new Settings(); CreateUri("http://www.w3.org/2001/04/xmlenc#sha256", 1, IntPtr.Zero, out s.hash);
        IStream o = Open(to, true); IWriter w = Factory().CreatePackageWriter(o, ref s); int n = 0;
        foreach (string f in Directory.GetFiles(dir, "*", SearchOption.AllDirectories)) {
            string name = f.Substring(dir.Length).TrimStart('\\');
            if (name == "AppxManifest.xml") continue;
            IStream d = Open(f, false); w.AddPayloadFile(name, TypeOf(f), name.EndsWith(".png") ? 0 : 1, d); Marshal.ReleaseComObject(d); n++;
        }
        IStream m = Open(Path.Combine(dir, "AppxManifest.xml"), false); w.Close(m);
        Marshal.ReleaseComObject(m); Marshal.ReleaseComObject(w); Marshal.ReleaseComObject(o);
        // Read back: Windows checks the block map and the manifest once more.
        IStream i = Open(to, false); IReader r = Factory().CreatePackageReader(i); Marshal.ReleaseComObject(r); Marshal.ReleaseComObject(i);
        return n;
    }
}
'@
$msix = Join-Path $out ("Pilox_{0}_x64.msix" -f $version)
Remove-Item $msix -ErrorAction SilentlyContinue
$n = [PiloxStore]::Pack($dir, $msix)
if (-not $Layout) { Remove-Item $dir -Recurse -Force }
Write-Host ("{0}: {1} files, {2:N2} MB, version {3}" -f (Split-Path -Leaf $msix), $n, ((Get-Item $msix).Length / 1MB), $version)
Write-Host $(if ($test) { 'TEST VALUES: give -Name, -Publisher and -PublisherName from Partner Center for the real one' } else { "for $Name, $Publisher" })
Write-Host $msix

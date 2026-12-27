# Compiles assets\shaders\lens.hlsl into the .cso files the exe embeds, with the shader compiler
# Windows ships (d3dcompiler_47.dll). Run it after editing the .hlsl; the .cso files are
# committed, so a normal build needs no shader compiler. Exit 1 on an error.
$dir = Join-Path (Split-Path -Parent $PSScriptRoot) 'assets\shaders'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PiloxShader {
    [DllImport("d3dcompiler_47.dll", CharSet = CharSet.Ansi)]
    static extern int D3DCompile(byte[] src, IntPtr len, string name, IntPtr defs, IntPtr inc, string entry, string target, uint f1, uint f2, out ID3DBlob code, out ID3DBlob err);
    [ComImport, Guid("8BA5FB08-5195-40e2-AC58-0D989C3A0102"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface ID3DBlob { [PreserveSig] IntPtr GetBufferPointer(); [PreserveSig] IntPtr GetBufferSize(); }
    static byte[] Bytes(ID3DBlob b) { var a = new byte[(int)b.GetBufferSize()]; Marshal.Copy(b.GetBufferPointer(), a, 0, a.Length); return a; }
    public static byte[] Compile(byte[] src, string name, string entry, string target) {
        ID3DBlob code, err;
        // OPTIMIZATION_LEVEL3 | PACK_MATRIX_ROW_MAJOR | ENABLE_STRICTNESS
        int hr = D3DCompile(src, (IntPtr)src.Length, name, IntPtr.Zero, IntPtr.Zero, entry, target, (1u << 15) | (1u << 3) | (1u << 11), 0, out code, out err);
        if (hr < 0) throw new Exception(err != null ? System.Text.Encoding.ASCII.GetString(Bytes(err)) : hr.ToString("X"));
        return Bytes(code);
    }
}
'@
$src = [IO.File]::ReadAllBytes((Join-Path $dir 'lens.hlsl'))
try {
    foreach ($s in @(@('vs', 'vs_4_0'), @('blur', 'ps_4_0'), @('diff', 'ps_4_0'), @('glass', 'ps_4_0'))) {
        $code = [PiloxShader]::Compile($src, 'lens.hlsl', $s[0], $s[1])
        [IO.File]::WriteAllBytes((Join-Path $dir "lens_$($s[0]).cso"), $code)
        Write-Host "lens_$($s[0]).cso $($code.Length) bytes"
    }
} catch { Write-Host "FAIL: $($_.Exception.InnerException.Message)"; exit 1 }

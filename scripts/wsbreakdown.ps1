# Diagnostic (not a gate): breaks pilox.exe's working set down by owner, using QueryWorkingSet
# (every resident page) and GetMappedFileName (which image or mapped file a page belongs to).
# Usage: powershell -ExecutionPolicy Bypass -File scripts\wsbreakdown.ps1 [-Top 25] [-PiloxArgs ...]
param([int]$Top = 25, [string[]]$PiloxArgs = @(), [int]$Wait = 10, [string]$Exe = '')

. (Join-Path $PSScriptRoot 'native.ps1')
if ($Exe) { $script:Exe = $Exe }

if (-not ('PiloxWs' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PiloxWs {
    [DllImport("psapi.dll", SetLastError = true)] static extern bool QueryWorkingSet(IntPtr h, IntPtr pv, int cb);
    [DllImport("psapi.dll", CharSet = CharSet.Unicode)] static extern int GetMappedFileNameW(IntPtr h, IntPtr addr, StringBuilder name, int size);
    [StructLayout(LayoutKind.Sequential)] public struct MBI { public IntPtr BaseAddress, AllocationBase; public uint AllocationProtect; public IntPtr RegionSize; public uint State, Protect, Type; }
    [DllImport("kernel32.dll")] static extern IntPtr VirtualQueryEx(IntPtr h, IntPtr addr, out MBI mbi, IntPtr len);
    // Resident private pages grouped by allocation base: (base, reserved size, resident bytes).
    public static List<long[]> PrivateRegions(IntPtr h) {
        int cb = 1 << 24;
        IntPtr buf = Marshal.AllocHGlobal(cb);
        var byBase = new Dictionary<long, long[]>();
        try {
            if (!QueryWorkingSet(h, buf, cb)) throw new Exception("QueryWorkingSet failed");
            long n = Marshal.ReadInt64(buf);
            for (long i = 0; i < n; i++) {
                long va = Marshal.ReadInt64(buf, 8 + (int)(i * 8)) & ~0xFFFL;
                MBI m; VirtualQueryEx(h, new IntPtr(va), out m, new IntPtr(Marshal.SizeOf(typeof(MBI))));
                if (m.Type != 0x20000) continue; // MEM_PRIVATE
                long b = m.AllocationBase.ToInt64();
                long[] v;
                if (!byBase.TryGetValue(b, out v)) { v = new long[3]; v[0] = b; byBase[b] = v; }
                v[2] += 4096;
            }
            foreach (var v in byBase.Values) {
                long addr = v[0]; long total = 0; MBI m;
                while (VirtualQueryEx(h, new IntPtr(addr), out m, new IntPtr(Marshal.SizeOf(typeof(MBI)))) != IntPtr.Zero && m.AllocationBase.ToInt64() == v[0]) { total += m.RegionSize.ToInt64(); addr += m.RegionSize.ToInt64(); }
                v[1] = total;
            }
        } finally { Marshal.FreeHGlobal(buf); }
        return new List<long[]>(byBase.Values);
    }
    public static Dictionary<string, long[]> Breakdown(IntPtr h) {
        int cb = 1 << 24;
        IntPtr buf = Marshal.AllocHGlobal(cb);
        var result = new Dictionary<string, long[]>();
        try {
            if (!QueryWorkingSet(h, buf, cb)) throw new Exception("QueryWorkingSet failed " + Marshal.GetLastWin32Error());
            long n = Marshal.ReadInt64(buf);
            var sb = new StringBuilder(1024);
            string lastName = null; long lastRegion = -1;
            for (long i = 0; i < n; i++) {
                long e = Marshal.ReadInt64(buf, 8 + (int)(i * 8));
                long va = e & ~0xFFFL;
                bool shared = ((e >> 8) & 1) == 1;
                long region = va >> 16;
                string name;
                if (region == lastRegion) { name = lastName; }
                else {
                    sb.Clear();
                    int len = GetMappedFileNameW(h, new IntPtr(va), sb, sb.Capacity);
                    name = len > 0 ? System.IO.Path.GetFileName(sb.ToString()) : "(private)";
                    lastName = name; lastRegion = region;
                }
                long[] v;
                if (!result.TryGetValue(name, out v)) { v = new long[2]; result[name] = v; }
                v[0] += 4096; if (shared) v[1] += 4096;
            }
        } finally { Marshal.FreeHGlobal(buf); }
        return result;
    }
}
'@
}

try {
    $p = Start-Pilox $PiloxArgs
    Start-Sleep -Seconds $Wait
    $s = Get-PiloxSample $p
    Write-Host ("working set {0} MB, private {1} MB, threads {2}" -f $s.WorkingSetMB, $s.PrivateMB, $s.Threads)
    $b = [PiloxWs]::Breakdown($p.Handle)
    $total = 0
    foreach ($k in $b.Keys) { $total += $b[$k][0] }
    Write-Host ("pages counted: {0:N2} MB" -f ($total / 1MB))
    $b.GetEnumerator() | Sort-Object { $_.Value[0] } -Descending | Select-Object -First $Top | ForEach-Object {
        "{0,-40} {1,8:N0} KB  (shareable {2:N0} KB)" -f $_.Key, ($_.Value[0] / 1KB), ($_.Value[1] / 1KB)
    }
    Write-Host "largest private allocations (resident):"
    [PiloxWs]::PrivateRegions($p.Handle) | Sort-Object { $_[2] } -Descending | Select-Object -First 12 | ForEach-Object {
        "  0x{0:X12} reserved {1,10:N0} KB resident {2,8:N0} KB" -f $_[0], ($_[1] / 1KB), ($_[2] / 1KB)
    }
}
finally { Stop-Pilox }

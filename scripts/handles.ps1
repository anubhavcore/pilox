# Diagnostic: handle counts of a process by object type (Event, Thread, ALPC Port, ...), from
# NtQuerySystemInformation(SystemExtendedHandleInformation) and the type table of
# NtQueryObject(ObjectTypesInformation). Dot-source and call Get-HandleTypes <pid>, or run with
# -ProcessId to print the table. Read-only; Windows PowerShell 5.1 compatible.
param([int]$ProcessId = 0)

if (-not ('PiloxHandles' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class PiloxHandles {
    [DllImport("ntdll.dll")] static extern int NtQuerySystemInformation(int cls, IntPtr buf, int len, out int ret);
    [DllImport("ntdll.dll")] static extern int NtQueryObject(IntPtr h, int cls, IntPtr buf, int len, out int ret);
    static IntPtr Query(Func<IntPtr, int, int> call) {
        int len = 1 << 20;
        while (true) {
            IntPtr buf = Marshal.AllocHGlobal(len);
            int st = call(buf, len);
            if (st == 0) return buf;
            Marshal.FreeHGlobal(buf);
            if ((uint)st != 0xC0000004 || len > (1 << 28)) return IntPtr.Zero;
            len *= 2;
        }
    }
    static Dictionary<int, string> Types() {
        var map = new Dictionary<int, string>();
        int r;
        IntPtr buf = Query((b, l) => NtQueryObject(IntPtr.Zero, 3, b, l, out r));
        if (buf == IntPtr.Zero) return map;
        int n = Marshal.ReadInt32(buf);
        IntPtr p = buf + IntPtr.Size;
        for (int i = 0; i < n; i++) {
            // OBJECT_TYPE_INFORMATION: UNICODE_STRING TypeName first; TypeIndex is a byte at
            // offset 0x5A on x64; entries are padded to pointer size after the name buffer.
            short nameLen = Marshal.ReadInt16(p);
            short nameMax = Marshal.ReadInt16(p + 2);
            IntPtr namePtr = Marshal.ReadIntPtr(p + 8);
            string name = Marshal.PtrToStringUni(namePtr, nameLen / 2);
            int index = Marshal.ReadByte(p + 0x5A);
            map[index] = name;
            int size = 0x68 + ((nameMax + IntPtr.Size - 1) & ~(IntPtr.Size - 1));
            p = p + size;
        }
        Marshal.FreeHGlobal(buf);
        return map;
    }
    [DllImport("kernel32.dll")] static extern IntPtr OpenProcess(int access, bool inherit, int pid);
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")] static extern bool DuplicateHandle(IntPtr sp, IntPtr sh, IntPtr tp, out IntPtr th, int access, bool inherit, int opts);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernel32.dll")] static extern int GetThreadId(IntPtr h);
    [DllImport("kernel32.dll")] static extern int GetProcessIdOfThread(IntPtr h);
    [DllImport("kernel32.dll")] static extern bool GetExitCodeThread(IntPtr h, out int code);
    // For each Thread handle the process holds: "owner-pid of the thread / live or exited".
    public static Dictionary<string, int> ThreadTargets(int pid) {
        var types = Types();
        int threadType = -1;
        foreach (var kv in types) if (kv.Value == "Thread") threadType = kv.Key;
        var res = new Dictionary<string, int>();
        IntPtr proc = OpenProcess(0x0040, false, pid);
        if (proc == IntPtr.Zero) return res;
        int r;
        IntPtr buf = Query((b, l) => NtQuerySystemInformation(64, b, l, out r));
        long n = Marshal.ReadInt64(buf);
        for (long i = 0; i < n; i++) {
            IntPtr e = buf + 16 + (int)(i * 40);
            if (Marshal.ReadInt64(e + 8) != pid) continue;
            if ((Marshal.ReadInt16(e + 30) & 0xFFFF) != threadType) continue;
            IntPtr h = Marshal.ReadIntPtr(e + 16);
            IntPtr d;
            if (!DuplicateHandle(proc, h, GetCurrentProcess(), out d, 0x1000 | 0x0800, false, 0)) { Inc(res, "dup-failed"); continue; }
            int owner = GetProcessIdOfThread(d);
            int code; GetExitCodeThread(d, out code);
            string key = (owner == pid ? "own" : "pid" + owner) + (code == 259 ? " live" : " exited");
            Inc(res, key);
            CloseHandle(d);
        }
        Marshal.FreeHGlobal(buf);
        CloseHandle(proc);
        return res;
    }
    static void Inc(Dictionary<string, int> d, string k) { int c; d.TryGetValue(k, out c); d[k] = c + 1; }
    public static Dictionary<string, int> Count(int pid) {
        var types = Types();
        var counts = new Dictionary<string, int>();
        int r;
        IntPtr buf = Query((b, l) => NtQuerySystemInformation(64, b, l, out r));
        if (buf == IntPtr.Zero) return counts;
        long n = Marshal.ReadInt64(buf);
        // SYSTEM_HANDLE_TABLE_ENTRY_INFO_EX is 40 bytes on x64; header is 16 bytes.
        for (long i = 0; i < n; i++) {
            IntPtr e = buf + 16 + (int)(i * 40);
            long owner = Marshal.ReadInt64(e + 8);
            if (owner != pid) continue;
            int t = Marshal.ReadInt16(e + 30) & 0xFFFF;
            string name;
            if (!types.TryGetValue(t, out name)) name = "type" + t;
            int c;
            counts.TryGetValue(name, out c);
            counts[name] = c + 1;
        }
        Marshal.FreeHGlobal(buf);
        return counts;
    }
}
'@
}

function Get-HandleTypes([int]$TargetPid) { return [PiloxHandles]::Count($TargetPid) }

if ($ProcessId -gt 0) {
    $c = Get-HandleTypes $ProcessId
    $c.GetEnumerator() | Sort-Object Key | ForEach-Object { '{0,-22} {1}' -f $_.Key, $_.Value }
}

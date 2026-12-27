# Core Audio helpers for the Phase 4 gates (dot-source). Read and set the default render
# endpoint's volume / mute and every active capture endpoint's mute through
# IMMDeviceEnumerator + IAudioEndpointVolume. The gates always restore the exact prior values.
# Windows PowerShell 5.1 compatible.

if (-not ('PiloxCoreAudio' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumeratorCo {}

[Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
    [PreserveSig] int EnumAudioEndpoints(int flow, int mask, out IMMDeviceCollection devices);
    [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice device);
}
[Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceCollection {
    [PreserveSig] int GetCount(out uint count);
    [PreserveSig] int Item(uint index, out IMMDevice device);
}
[Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
    [PreserveSig] int Activate(ref Guid iid, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o);
    [PreserveSig] int OpenPropertyStore(int access, out IntPtr store);
    [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
}
[Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
    [PreserveSig] int RegisterControlChangeNotify(IntPtr p);
    [PreserveSig] int UnregisterControlChangeNotify(IntPtr p);
    [PreserveSig] int GetChannelCount(out uint n);
    [PreserveSig] int SetMasterVolumeLevel(float db, ref Guid ctx);
    [PreserveSig] int SetMasterVolumeLevelScalar(float v, ref Guid ctx);
    [PreserveSig] int GetMasterVolumeLevel(out float db);
    [PreserveSig] int GetMasterVolumeLevelScalar(out float v);
    [PreserveSig] int SetChannelVolumeLevel(uint c, float db, ref Guid ctx);
    [PreserveSig] int SetChannelVolumeLevelScalar(uint c, float v, ref Guid ctx);
    [PreserveSig] int GetChannelVolumeLevel(uint c, out float db);
    [PreserveSig] int GetChannelVolumeLevelScalar(uint c, out float v);
    [PreserveSig] int SetMute([MarshalAs(UnmanagedType.Bool)] bool mute, ref Guid ctx);
    [PreserveSig] int GetMute([MarshalAs(UnmanagedType.Bool)] out bool mute);
}

public static class PiloxCoreAudio {
    static Guid IID_Volume = new Guid("5CDF2C82-841E-4546-9722-0CF74078229A");
    static IMMDeviceEnumerator En() { return (IMMDeviceEnumerator)new MMDeviceEnumeratorCo(); }
    static IAudioEndpointVolume Vol(IMMDevice d) {
        object o; Marshal.ThrowExceptionForHR(d.Activate(ref IID_Volume, 23, IntPtr.Zero, out o));
        return (IAudioEndpointVolume)o;
    }
    static IAudioEndpointVolume Render() {
        IMMDevice d; Marshal.ThrowExceptionForHR(En().GetDefaultAudioEndpoint(0, 0, out d));
        return Vol(d);
    }
    public static float GetRenderScalar() { float v; Marshal.ThrowExceptionForHR(Render().GetMasterVolumeLevelScalar(out v)); return v; }
    public static bool GetRenderMute() { bool m; Marshal.ThrowExceptionForHR(Render().GetMute(out m)); return m; }
    public static void SetRenderScalar(float v) { Guid g = Guid.Empty; Marshal.ThrowExceptionForHR(Render().SetMasterVolumeLevelScalar(v, ref g)); }
    public static void SetRenderMute(bool m) { Guid g = Guid.Empty; Marshal.ThrowExceptionForHR(Render().SetMute(m, ref g)); }
    // "id|0" or "id|1" per active capture endpoint.
    public static string[] GetCaptureMutes() {
        var list = new List<string>();
        IMMDeviceCollection c; Marshal.ThrowExceptionForHR(En().EnumAudioEndpoints(1, 1, out c));
        uint n; c.GetCount(out n);
        for (uint i = 0; i < n; i++) {
            IMMDevice d; c.Item(i, out d);
            string id; d.GetId(out id);
            bool m; Vol(d).GetMute(out m);
            list.Add(id + "|" + (m ? "1" : "0"));
        }
        return list.ToArray();
    }
    public static void SetCaptureMute(string id, bool mute) {
        IMMDeviceCollection c; Marshal.ThrowExceptionForHR(En().EnumAudioEndpoints(1, 1, out c));
        uint n; c.GetCount(out n);
        for (uint i = 0; i < n; i++) {
            IMMDevice d; c.Item(i, out d);
            string did; d.GetId(out did);
            if (did == id) { Guid g = Guid.Empty; Marshal.ThrowExceptionForHR(Vol(d).SetMute(mute, ref g)); }
        }
    }
}
'@
}

function Get-CaptureMutes {
    $h = [ordered]@{}
    foreach ($e in [PiloxCoreAudio]::GetCaptureMutes()) { $p = $e.Split('|'); $h[$p[0]] = ($p[1] -eq '1') }
    return $h
}

function Restore-CaptureMutes($saved) {
    foreach ($k in $saved.Keys) { [PiloxCoreAudio]::SetCaptureMute($k, [bool]$saved[$k]) }
}

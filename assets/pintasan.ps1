# Membuat pintasan "nanobot GPUI" di Desktop dan Start Menu.
# AppUserModelID-nya sama dengan milik aplikasi, supaya jendela, pin taskbar,
# dan notifikasi dianggap satu aplikasi oleh Windows.
$ErrorActionPreference = 'Stop'
$exe = Join-Path (Split-Path $PSScriptRoot) 'target\release\nanobot-gpui.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw "Belum ada $exe. Jalankan cargo build --release dulu." }
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
[ComImport, Guid("00021401-0000-0000-C000-000000000046")] class ShellLink {}
[ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IShellLinkW {
    void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder f, int n, IntPtr d, uint g);
    void GetIDList(out IntPtr p); void SetIDList(IntPtr p);
    void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n);
    void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n);
    void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n);
    void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string s);
    void GetHotkey(out short k); void SetHotkey(short k);
    void GetShowCmd(out int c); void SetShowCmd(int c);
    void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder s, int n, out int i);
    void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string s, int i);
    void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string s, uint r);
    void Resolve(IntPtr h, uint f);
    void SetPath([MarshalAs(UnmanagedType.LPWStr)] string s);
}
[StructLayout(LayoutKind.Sequential, Pack = 4)] struct PropertyKey { public Guid Id; public int Pid; }
[StructLayout(LayoutKind.Explicit, Size = 24)] struct PropVariant { [FieldOffset(0)] public ushort Type; [FieldOffset(8)] public IntPtr Text; }
[ComImport, Guid("886d8eeb-8cf2-4446-8d02-cdba1dbdcf99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IPropertyStore {
    void GetCount(out uint n); void GetAt(uint i, out PropertyKey k);
    void GetValue(ref PropertyKey k, out PropVariant v); void SetValue(ref PropertyKey k, ref PropVariant v); void Commit();
}
public static class Pintasan {
    public static void Buat(string berkas, string exe, string folder, string ket, string id) {
        var l = (IShellLinkW)new ShellLink();
        l.SetPath(exe); l.SetWorkingDirectory(folder); l.SetDescription(ket); l.SetIconLocation(exe, 0);
        var k = new PropertyKey { Id = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), Pid = 5 };
        var v = new PropVariant { Type = 31, Text = Marshal.StringToCoTaskMemUni(id) };
        var s = (IPropertyStore)l; s.SetValue(ref k, ref v); s.Commit(); Marshal.FreeCoTaskMem(v.Text);
        ((IPersistFile)l).Save(berkas, true);
    }
}
'@
foreach ($tempat in 'Desktop', 'Programs') {
    $berkas = Join-Path ([Environment]::GetFolderPath($tempat)) 'nanobot GPUI.lnk'
    [Pintasan]::Buat($berkas, $exe, (Split-Path $exe), 'nanobot di desktop', 'nanobot.gpui')
    "Dibuat: $berkas"
}

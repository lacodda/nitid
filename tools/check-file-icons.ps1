# Ask Windows what it draws for a file of each type nitid registers.
#
#   powershell -File tools/check-file-icons.ps1
#
# For a machine nitid is installed on: CI and the rehearsal of a release run it
# there. The tests hold what is written to the registry and what is inside the
# program; whether the two come together is Windows' to say, and this is the
# shell saying it.
#
# A file is drawn by whatever opens it, and that is a person's choice on a real
# machine. So it is asked about extensions of its own making, each given one of
# nitid's types, which changes nothing about any real file; they are taken away
# at the end.
$ErrorActionPreference = "Stop"

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Runtime.InteropServices;

public static class ShellIcon {
    [ComImport, Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellItemImageFactory { [PreserveSig] int GetImage(Size size, int flags, out IntPtr bitmap); }

    [ComImport, Guid("973810ae-9599-4b88-9e4d-6ee98c9552da"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IEnumAssocHandlers { [PreserveSig] int Next(uint count, [MarshalAs(UnmanagedType.Interface)] out object handler, out uint fetched); }

    [ComImport, Guid("71e806fb-8dee-46fc-bf8c-7748a8a1ae13"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IObjectWithProgID {
        [PreserveSig] int SetProgID([MarshalAs(UnmanagedType.LPWStr)] string progid);
        [PreserveSig] int GetProgID([MarshalAs(UnmanagedType.LPWStr)] out string progid);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Bitmap32 { public int Type, Width, Height, WidthBytes; public short Planes, Bits; public IntPtr Data; }

    [DllImport("gdi32.dll")] static extern int GetObject(IntPtr handle, int size, out Bitmap32 bitmap);
    [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr handle);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern int SHCreateItemFromParsingName(string path, IntPtr context, ref Guid interfaceId,
        [MarshalAs(UnmanagedType.Interface)] out IShellItemImageFactory factory);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    static extern int SHAssocEnumHandlers(string extension, int filter, out IEnumAssocHandlers handlers);

    const int IconOnly = 0x4;

    // What the shell draws for the file, pixel by pixel.
    public static byte[] Of(string path, int side) {
        Guid id = new Guid("bcc18b79-ba16-442f-80c4-8a59c30c463b");
        IShellItemImageFactory factory;
        Marshal.ThrowExceptionForHR(SHCreateItemFromParsingName(path, IntPtr.Zero, ref id, out factory));
        IntPtr handle;
        Marshal.ThrowExceptionForHR(factory.GetImage(new Size(side, side), IconOnly, out handle));
        try {
            Bitmap32 bitmap;
            GetObject(handle, Marshal.SizeOf(typeof(Bitmap32)), out bitmap);
            byte[] pixels = new byte[bitmap.WidthBytes * bitmap.Height];
            Marshal.Copy(bitmap.Data, pixels, 0, pixels.Length);
            return pixels;
        } finally {
            DeleteObject(handle);
        }
    }

    // How far two drawings are apart, in levels out of 255, on the average.
    //
    // Not whether they are the same: the first time Windows draws an icon it
    // comes out a hair different from every time after, when it has it cached.
    // That is a hundredth of a level. The two formats most alike are one apart.
    public static double Apart(byte[] one, byte[] other) {
        if (one.Length != other.Length) return 255;
        long sum = 0;
        for (int i = 0; i < one.Length; i++) sum += Math.Abs(one[i] - other[i]);
        return (double)sum / one.Length;
    }

    // The types on the extension's "Open with" list, in its order.
    public static string[] Offered(string extension) {
        IEnumAssocHandlers handlers;
        Marshal.ThrowExceptionForHR(SHAssocEnumHandlers(extension, 0, out handlers));
        List<string> types = new List<string>();
        object handler;
        uint fetched;
        while (handlers.Next(1, out handler, out fetched) == 0 && fetched == 1) {
            IObjectWithProgID named = handler as IObjectWithProgID;
            string progid;
            if (named != null && named.GetProgID(out progid) == 0 && progid != null) types.Add(progid);
        }
        return types.ToArray();
    }
}
'@

$classes = "HKCU:\Software\Classes"
$source = Get-Content -Raw (Join-Path $PSScriptRoot "..\src\install\file_icons.rs")
$names = [regex]::Matches($source, '\("([a-z]+)", \d+\)') | ForEach-Object { $_.Groups[1].Value }
if (-not $names) { throw "src/install/file_icons.rs names no icons" }

function Set-Class($key, $value) {
    New-Item -Force "$classes\$key" | Out-Null
    Set-ItemProperty -LiteralPath "$classes\$key" -Name "(default)" -Value $value
}

$dir = Join-Path ([IO.Path]::GetTempPath()) "nitid-icons-$([guid]::NewGuid())"
New-Item -ItemType Directory $dir | Out-Null
$made = @()
$wrong = @()
try {
    foreach ($name in $names) {
        # One file goes by nitid's type, and one by a type whose icon is the
        # picture itself. Windows has to draw the same for both.
        Copy-Item (Join-Path $PSScriptRoot "..\assets\file-icons\$name.ico") $dir
        Set-Class ".nitidcheck$name" "lacodda.nitid.$name"
        Set-Class ".nitidmeant$name" "nitid.check.$name"
        Set-Class "nitid.check.$name\DefaultIcon" "$dir\$name.ico"
        $made += ".nitidcheck$name", ".nitidmeant$name", "nitid.check.$name"
        Set-Content "$dir\a.nitidcheck$name" "a file"
        Set-Content "$dir\a.nitidmeant$name" "a file"
    }
    $seen = @{}
    foreach ($name in $names) {
        foreach ($side in 16, 32, 48, 256) {
            $drawn = [ShellIcon]::Of("$dir\a.nitidcheck$name", $side)
            $apart = [ShellIcon]::Apart($drawn, [ShellIcon]::Of("$dir\a.nitidmeant$name", $side))
            if ($apart -gt 0.25) { $wrong += "$name at $side is $([Math]::Round($apart, 2)) levels from its picture" }
        }
        # Two that are alike: Windows drawing one icon for everything would
        # pass everything above, were it to do so for both files.
        foreach ($other in $seen.Keys) {
            if ([ShellIcon]::Apart($drawn, $seen[$other]) -lt 0.5) { $wrong += "$name is drawn as $other is" }
        }
        $seen[$name] = $drawn
    }

    # Somebody who chose nitid when every format was one type can choose it
    # again: Windows offers both, rather than taking them for one program.
    if (Test-Path "$classes\lacodda.nitid.image") {
        Set-Class ".nitidcheckboth" "lacodda.nitid.image"
        $made += ".nitidcheckboth"
        New-Item -Force "$classes\.nitidcheckboth\OpenWithProgids" | Out-Null
        Set-ItemProperty -LiteralPath "$classes\.nitidcheckboth\OpenWithProgids" -Name "lacodda.nitid.png" -Value ""
        $offered = [ShellIcon]::Offered(".nitidcheckboth")
        foreach ($progid in "lacodda.nitid.image", "lacodda.nitid.png") {
            if ($offered -notcontains $progid) { $wrong += "$progid is not offered beside the other, only $($offered -join ', ')" }
        }
        Write-Host "Chosen before the formats had icons, nitid is offered as: $(($offered -like 'lacodda.nitid.*') -join ', ')"
    }
} finally {
    foreach ($key in $made) { Remove-Item -LiteralPath "$classes\$key" -Recurse -Force -ErrorAction SilentlyContinue }
    # What Windows noted about the extensions while it was asked.
    Get-ChildItem "HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts" -ErrorAction SilentlyContinue |
        Where-Object { $_.PSChildName -match '^\.nitid(check|meant)' } | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
}
if ($wrong) { throw "Windows draws the wrong thing: $($wrong -join '; ')" }
Write-Host "Windows draws $($names.Count) formats, each with its own icon."

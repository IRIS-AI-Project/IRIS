param([Parameter(Mandatory)][string]$Stub)

$ErrorActionPreference = "Stop"

# Makensis hands !packhdr the temporary PE header before appending the archive
# and computing its CRC. IDD_VERIFY is the optional pre-wizard progress UI.
Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class NsisVerifyDialog
{
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr BeginUpdateResource(string file, bool deleteExisting);

    [DllImport("kernel32.dll", EntryPoint = "UpdateResourceW", SetLastError = true)]
    static extern bool UpdateResource(IntPtr update, IntPtr type, IntPtr name, ushort language, IntPtr data, uint size);

    [DllImport("kernel32.dll", EntryPoint = "EndUpdateResourceW", SetLastError = true)]
    static extern bool EndUpdateResource(IntPtr update, bool discard);

    public static void Remove(string file)
    {
        var update = BeginUpdateResource(file, false);
        if (update == IntPtr.Zero)
            throw new Win32Exception();

        const int dialogResourceType = 5;
        const int nsisVerifyDialog = 111;
        const ushort nsisResourceLanguage = 1033;
        if (!UpdateResource(update, (IntPtr)dialogResourceType, (IntPtr)nsisVerifyDialog,
                nsisResourceLanguage, IntPtr.Zero, 0))
        {
            var error = new Win32Exception();
            EndUpdateResource(update, true);
            throw error;
        }

        if (!EndUpdateResource(update, false))
            throw new Win32Exception();
    }
}
'@

[NsisVerifyDialog]::Remove($Stub)

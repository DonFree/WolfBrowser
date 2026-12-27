$ErrorActionPreference = "SilentlyContinue"

Remove-ItemProperty -Path "HKCU:\Software\RegisteredApplications" -Name "WolfB"
Remove-Item -Path "HKCU:\Software\Clients\StartMenuInternet\WolfB" -Recurse -Force
Remove-Item -Path "HKCU:\Software\Classes\WolfBURL" -Recurse -Force

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class WolfBShellNotifyUnreg {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@
[WolfBShellNotifyUnreg]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)

Write-Host "WolfB のブラウザ登録（HKCU）を解除しました。"

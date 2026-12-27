param(
    [switch]$OpenSettings
)

$ErrorActionPreference = "Stop"
$exe = Join-Path $PSScriptRoot "WolfB.exe"
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    $exe = Join-Path (Split-Path -Parent $PSScriptRoot) "target\release\WolfB.exe"
}
if (-not (Test-Path $exe)) {
    throw "WolfB.exe が見つかりません: $exe (先に cargo build --release を実行してください)"
}

$progId = "WolfBURL"
$appName = "WolfB"
$appDesc = "高速・軽量なオリジナルブラウザ WolfB"
$icon = "$exe,0"
$openCmd = "`"$exe`" `"%1`""

# 1. ProgID (HKCU\Software\Classes\WolfBURL)
$progBase = "HKCU:\Software\Classes\$progId"
New-Item -Path $progBase -Force | Out-Null
Set-ItemProperty -Path $progBase -Name "(Default)" -Value "WolfB HTML Document"
Set-ItemProperty -Path $progBase -Name "URL Protocol" -Value ""

New-Item -Path "$progBase\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "$progBase\DefaultIcon" -Name "(Default)" -Value $icon

New-Item -Path "$progBase\Application" -Force | Out-Null
Set-ItemProperty -Path "$progBase\Application" -Name "ApplicationName" -Value $appName
Set-ItemProperty -Path "$progBase\Application" -Name "ApplicationDescription" -Value $appDesc
Set-ItemProperty -Path "$progBase\Application" -Name "ApplicationIcon" -Value $icon

New-Item -Path "$progBase\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "$progBase\shell\open\command" -Name "(Default)" -Value $openCmd

# 2. StartMenuInternet クライアント登録 (HKCU\Software\Clients\StartMenuInternet\WolfB)
$clientBase = "HKCU:\Software\Clients\StartMenuInternet\WolfB"
New-Item -Path $clientBase -Force | Out-Null
Set-ItemProperty -Path $clientBase -Name "(Default)" -Value $appName

New-Item -Path "$clientBase\DefaultIcon" -Force | Out-Null
Set-ItemProperty -Path "$clientBase\DefaultIcon" -Name "(Default)" -Value $icon

New-Item -Path "$clientBase\shell\open\command" -Force | Out-Null
Set-ItemProperty -Path "$clientBase\shell\open\command" -Name "(Default)" -Value "`"$exe`""

$capBase = "$clientBase\Capabilities"
New-Item -Path $capBase -Force | Out-Null
Set-ItemProperty -Path $capBase -Name "ApplicationName" -Value $appName
Set-ItemProperty -Path $capBase -Name "ApplicationDescription" -Value $appDesc
Set-ItemProperty -Path $capBase -Name "ApplicationIcon" -Value $icon

New-Item -Path "$capBase\URLAssociations" -Force | Out-Null
Set-ItemProperty -Path "$capBase\URLAssociations" -Name "http" -Value $progId
Set-ItemProperty -Path "$capBase\URLAssociations" -Name "https" -Value $progId

New-Item -Path "$capBase\FileAssociations" -Force | Out-Null
foreach ($ext in @(".htm", ".html", ".shtml", ".xhtml", ".webp", ".svg")) {
    Set-ItemProperty -Path "$capBase\FileAssociations" -Name $ext -Value $progId
}

# 3. RegisteredApplications へ登録
$regApps = "HKCU:\Software\RegisteredApplications"
# This key is shared with every other registered app. -Force replaces its values.
if (-not (Test-Path -LiteralPath $regApps)) {
    New-Item -Path $regApps | Out-Null
}
Set-ItemProperty -Path $regApps -Name "WolfB" -Value "Software\Clients\StartMenuInternet\WolfB\Capabilities"

# 4. Windows シェルへ関連付け更新を即時通知
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class WolfBShellNotify {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@
[WolfBShellNotify]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)

Write-Host "WolfB を Windows のブラウザとして登録しました ($exe)"
Write-Host "Windows 設定「既定のアプリ」から WolfB を選択して「既定に設定」を押してください。"

if ($OpenSettings) {
    Start-Process "ms-settings:defaultapps"
}

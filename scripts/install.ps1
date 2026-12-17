$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$srcExe = Join-Path $repoRoot 'target\release\hayabusa-browser.exe'
$srcIco = Join-Path $repoRoot 'assets\hayabusa.ico'

if (-not (Test-Path $srcExe)) {
    Write-Error "Release binary not found at $srcExe. Run 'cargo build --release' first."
    exit 1
}

$procs = Get-Process -Name 'hayabusa-browser' -ErrorAction SilentlyContinue
if ($procs) {
    Write-Error "hayabusa-browser is currently running (PID: $($procs.Id -join ', ')). Please close it before installing."
    exit 1
}

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\HayabusaBrowser'
New-Item -ItemType Directory -Force -Path $installDir | Out-Null

$exePath = Join-Path $installDir 'hayabusa-browser.exe'
$icoPath = Join-Path $installDir 'hayabusa.ico'
Copy-Item -Path $srcExe -Destination $exePath -Force
if (Test-Path $srcIco) {
    Copy-Item -Path $srcIco -Destination $icoPath -Force
}

$uninstallScript = Join-Path $PSScriptRoot 'uninstall.ps1'
if (Test-Path $uninstallScript) {
    Copy-Item -Path $uninstallScript -Destination (Join-Path $installDir 'uninstall.ps1') -Force
}

# Create Start Menu and Desktop shortcuts
$wsh = New-Object -ComObject WScript.Shell
$startMenuLnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Hayabusa Browser.lnk'
$desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Hayabusa Browser.lnk'

foreach ($lnkPath in @($startMenuLnk, $desktopLnk)) {
    $sc = $wsh.CreateShortcut($lnkPath)
    $sc.TargetPath = $exePath
    $sc.WorkingDirectory = $installDir
    $sc.Description = 'Hayabusa Browser — Ultra-lightweight Web Browser'
    if (Test-Path $icoPath) {
        $sc.IconLocation = "$icoPath,0"
    } else {
        $sc.IconLocation = "$exePath,0"
    }
    $sc.Save()
}

# Register as a Windows Browser App (HKCU, no admin required)
$progId = 'HayabusaBrowserHTML'
$progKey = "HKCU:\Software\Classes\$progId"
New-Item -Path "$progKey\DefaultIcon" -Force | Out-Null
Set-Item -Path $progKey -Value 'Hayabusa Browser Document'
Set-Item -Path "$progKey\DefaultIcon" -Value "`"$exePath`",0"
New-Item -Path "$progKey\shell\open\command" -Force | Out-Null
Set-Item -Path "$progKey\shell\open\command" -Value "`"$exePath`" `"%1`""

$clientKey = 'HKCU:\Software\Clients\StartMenuInternet\HayabusaBrowser'
New-Item -Path "$clientKey\Capabilities\URLAssociations" -Force | Out-Null
New-Item -Path "$clientKey\Capabilities\FileAssociations" -Force | Out-Null
New-Item -Path "$clientKey\DefaultIcon" -Force | Out-Null
New-Item -Path "$clientKey\shell\open\command" -Force | Out-Null

Set-Item -Path $clientKey -Value 'Hayabusa Browser'
Set-Item -Path "$clientKey\DefaultIcon" -Value "`"$exePath`",0"
Set-Item -Path "$clientKey\shell\open\command" -Value "`"$exePath`""

Set-ItemProperty -Path "$clientKey\Capabilities" -Name 'ApplicationName' -Value 'Hayabusa Browser'
Set-ItemProperty -Path "$clientKey\Capabilities" -Name 'ApplicationDescription' -Value 'Ultra-lightweight Rust + WebView2 Web Browser'
Set-ItemProperty -Path "$clientKey\Capabilities" -Name 'ApplicationIcon' -Value "`"$exePath`",0"

Set-ItemProperty -Path "$clientKey\Capabilities\URLAssociations" -Name 'http' -Value $progId
Set-ItemProperty -Path "$clientKey\Capabilities\URLAssociations" -Name 'https' -Value $progId
Set-ItemProperty -Path "$clientKey\Capabilities\FileAssociations" -Name '.htm' -Value $progId
Set-ItemProperty -Path "$clientKey\Capabilities\FileAssociations" -Name '.html' -Value $progId

New-Item -Path 'HKCU:\Software\RegisteredApplications' -Force | Out-Null
Set-ItemProperty -Path 'HKCU:\Software\RegisteredApplications' -Name 'Hayabusa Browser' -Value 'Software\Clients\StartMenuInternet\HayabusaBrowser\Capabilities'

# Register in Windows Installed Apps (Add/Remove Programs)
$uninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\HayabusaBrowser'
New-Item -Path $uninstKey -Force | Out-Null
Set-ItemProperty -Path $uninstKey -Name 'DisplayName' -Value 'Hayabusa Browser'
Set-ItemProperty -Path $uninstKey -Name 'DisplayIcon' -Value "`"$exePath`",0"
Set-ItemProperty -Path $uninstKey -Name 'DisplayVersion' -Value '0.1.0'
Set-ItemProperty -Path $uninstKey -Name 'Publisher' -Value 'Hayabusa Browser'
Set-ItemProperty -Path $uninstKey -Name 'InstallLocation' -Value $installDir
Set-ItemProperty -Path $uninstKey -Name 'NoModify' -Value 1 -Type DWord
Set-ItemProperty -Path $uninstKey -Name 'NoRepair' -Value 1 -Type DWord
$uninstPs = Join-Path $installDir 'uninstall.ps1'
Set-ItemProperty -Path $uninstKey -Name 'UninstallString' -Value "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$uninstPs`""

Write-Output "INSTALLED_EXE=$exePath"
Write-Output "START_MENU_LNK=$startMenuLnk"
Write-Output "DESKTOP_LNK=$desktopLnk"

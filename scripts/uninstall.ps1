$ErrorActionPreference = 'SilentlyContinue'

$procs = Get-Process -Name 'hayabusa-browser'
if ($procs) {
    Write-Error 'hayabusa-browser is currently running. Please close it before uninstalling.'
    exit 1
}

Remove-Item (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Hayabusa Browser.lnk') -Force
Remove-Item (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Hayabusa Browser.lnk') -Force

Remove-Item 'HKCU:\Software\Classes\HayabusaBrowserHTML' -Recurse -Force
Remove-Item 'HKCU:\Software\Clients\StartMenuInternet\HayabusaBrowser' -Recurse -Force
Remove-ItemProperty -Path 'HKCU:\Software\RegisteredApplications' -Name 'Hayabusa Browser'
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\HayabusaBrowser' -Recurse -Force

Remove-Item (Join-Path $env:LOCALAPPDATA 'Programs\HayabusaBrowser') -Recurse -Force
Remove-Item (Join-Path $env:LOCALAPPDATA 'HayabusaBrowser') -Recurse -Force

Write-Output 'Hayabusa Browser and all user data/caches have been completely removed.'

# Removes Rusty Taskbar and brings back the Windows taskbar.
# Also run by Settings > Apps > Rusty Taskbar > Uninstall.
#   .\uninstall.ps1                  keep your settings (%APPDATA%\rusty-windows)
#   .\uninstall.ps1 -RemoveSettings  delete them too
param([switch]$RemoveSettings)
$dest = Join-Path $env:LOCALAPPDATA 'Programs\RustyTaskbar'
$exe = Join-Path $dest 'rusty-taskbar.exe'
if (Test-Path $exe) {
    & $exe --quit
    Start-Sleep -Milliseconds 800
    & $exe --restore
}
Get-Process rusty-taskbar -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name RustyTaskbar -ErrorAction SilentlyContinue
Remove-Item (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Rusty Taskbar.lnk') -ErrorAction SilentlyContinue
Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustyTaskbar' -Recurse -ErrorAction SilentlyContinue
Remove-Item 'HKCU:\Software\RustyWindows' -Recurse -ErrorAction SilentlyContinue
if ($RemoveSettings) { Remove-Item (Join-Path $env:APPDATA 'rusty-windows') -Recurse -Force -ErrorAction SilentlyContinue }
# Last: this script may be running from the folder it removes.
Set-Location $env:TEMP
Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
Write-Host 'Rusty Taskbar removed. Your Windows taskbar is back.'

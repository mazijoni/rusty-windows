# Installs or updates Rusty Taskbar for the current user. No administrator rights needed.
#
#   irm https://raw.githubusercontent.com/mazijoni/rusty-windows/main/install.ps1 | iex
#
# From a clone of the repository:
#   .\install.ps1                  download the latest release and install it
#   .\install.ps1 -FromSource      build this checkout instead (needs Rust)
#   .\install.ps1 -NoAutostart     don't start with Windows
param([switch]$FromSource, [switch]$NoAutostart)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # Invoke-WebRequest is much faster without the progress bar

$repo = 'mazijoni/rusty-windows'
$dest = Join-Path $env:LOCALAPPDATA 'Programs\RustyTaskbar'
$exe = Join-Path $dest 'rusty-taskbar.exe'
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("rusty-taskbar-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null

try {
    if ($FromSource) {
        if (-not $PSScriptRoot) { throw '-FromSource needs a clone of the repository: run .\install.ps1 -FromSource there.' }
        Push-Location $PSScriptRoot
        try {
            cargo build --release
            if ($LASTEXITCODE -ne 0) { throw 'build failed' }
            $targetDir = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
        } finally { Pop-Location }
        Copy-Item (Join-Path $targetDir 'release\rusty-taskbar.exe') (Join-Path $tmp 'rusty-taskbar.exe')
        Copy-Item (Join-Path $PSScriptRoot 'uninstall.ps1') (Join-Path $tmp 'uninstall.ps1')
    } else {
        Write-Host 'Downloading the latest Rusty Taskbar release...'
        $base = "https://github.com/$repo/releases/latest/download"
        foreach ($name in 'rusty-taskbar.exe', 'uninstall.ps1', 'SHA256SUMS') {
            Invoke-WebRequest "$base/$name" -OutFile (Join-Path $tmp $name) -UseBasicParsing
        }
        # Check the download against the release's checksums.
        $sums = Get-Content (Join-Path $tmp 'SHA256SUMS')
        foreach ($name in 'rusty-taskbar.exe', 'uninstall.ps1') {
            $line = $sums | Where-Object { $_ -match "\s\*?$([regex]::Escape($name))$" } | Select-Object -First 1
            if (-not $line) { throw "No checksum listed for $name" }
            $want = ($line -split '\s+')[0].ToLower()
            $got = (Get-FileHash (Join-Path $tmp $name) -Algorithm SHA256).Hash.ToLower()
            if ($want -ne $got) { throw "Checksum mismatch for $name; not installing." }
        }
    }

    # Stop the running copy so its file can be replaced (it restores the Windows taskbar as it exits).
    if (Test-Path $exe) { & $exe --quit; Start-Sleep -Milliseconds 800 }
    Get-Process rusty-taskbar -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

    New-Item -ItemType Directory -Force $dest | Out-Null
    Copy-Item (Join-Path $tmp 'rusty-taskbar.exe') $exe -Force
    Copy-Item (Join-Path $tmp 'uninstall.ps1') (Join-Path $dest 'uninstall.ps1') -Force

    # Start menu shortcut.
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut((Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Rusty Taskbar.lnk'))
    $lnk.TargetPath = $exe
    $lnk.Description = 'Rusty Taskbar'
    $lnk.Save()

    # Start with Windows (also a switch in Rusty settings).
    $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    if ($NoAutostart) { Remove-ItemProperty $run -Name RustyTaskbar -ErrorAction SilentlyContinue }
    else { Set-ItemProperty $run -Name RustyTaskbar -Value "`"$exe`"" }

    # List it in Settings > Apps > Installed apps, so it can be uninstalled from there.
    $version = (& $exe --version 2>$null | Out-String).Trim() -replace '^rusty-taskbar\s*', ''
    if (-not $version) { $version = (Get-Item $exe).VersionInfo.ProductVersion }
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustyTaskbar'
    New-Item -Force $key | Out-Null
    $uninstall = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$dest\uninstall.ps1`""
    $values = @{
        DisplayName     = 'Rusty Taskbar'
        DisplayVersion  = $version
        Publisher       = 'mazijoni'
        DisplayIcon     = $exe
        InstallLocation = $dest
        UninstallString = $uninstall
        QuietUninstallString = $uninstall
        URLInfoAbout    = "https://github.com/$repo"
    }
    foreach ($k in $values.Keys) { Set-ItemProperty $key -Name $k -Value $values[$k] }
    Set-ItemProperty $key -Name NoModify -Value 1 -Type DWord
    Set-ItemProperty $key -Name NoRepair -Value 1 -Type DWord
    Set-ItemProperty $key -Name EstimatedSize -Value ([int]((Get-Item $exe).Length / 1KB)) -Type DWord

    Start-Process $exe
    Write-Host "Rusty Taskbar $version is installed and running."
    Write-Host 'Settings: click ^ on the dock, then the Rusty icon. Uninstall from Settings > Apps.'
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

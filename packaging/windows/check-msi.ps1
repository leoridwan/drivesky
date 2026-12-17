<#
.SYNOPSIS
    End-to-end silent install / verify / uninstall verification for DriveSky MSI (for CI runners).
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$MsiPath
)

$ErrorActionPreference = "Stop"
$InstallLog = Join-Path $env:TEMP "drivesky-msi-install.log"
$UninstallLog = Join-Path $env:TEMP "drivesky-msi-uninstall.log"

Write-Host "Installing $MsiPath silently..."
$proc = Start-Process msiexec.exe -ArgumentList "/i `"$MsiPath`" /qn /norestart /l*v `"$InstallLog`"" -Wait -PassThru
if ($proc.ExitCode -notin @(0, 3010, 1641)) {
    throw "MSI install failed with exit code $($proc.ExitCode)"
}

$InstalledExe = "C:\Program Files\DriveSky\bin\drivesky.exe"
if (-not (Test-Path $InstalledExe)) { throw "Installed binary missing: $InstalledExe" }

$VersionOut = & $InstalledExe --version
Write-Host "Installed binary version: $VersionOut"

$StartMenuLnk = "C:\ProgramData\Microsoft\Windows\Start Menu\Programs\DriveSky.lnk"
if (-not (Test-Path $StartMenuLnk)) { throw "Start menu shortcut missing: $StartMenuLnk" }

Write-Host "Uninstalling $MsiPath silently..."
$uproc = Start-Process msiexec.exe -ArgumentList "/x `"$MsiPath`" /qn /norestart /l*v `"$UninstallLog`"" -Wait -PassThru
if ($uproc.ExitCode -notin @(0, 3010, 1641)) {
    throw "MSI uninstall failed with exit code $($uproc.ExitCode)"
}

if (Test-Path $InstalledExe) { throw "Installed binary remained after uninstall!" }
Write-Host "MSI install/verify/uninstall cycle PASSED!"

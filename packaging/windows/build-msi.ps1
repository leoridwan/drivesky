<#
.SYNOPSIS
    Builds the DriveSky Windows x64 MSI installer using WiX Toolset v5.
.DESCRIPTION
    Compiles a reproducible, path-remapped native Rust release binary (zero Python/Node runtime),
    stages LICENSE/NOTICE/README, generates an ASCII RTF license file, and produces DriveSky-<version>-x64.msi.
#>
param(
    [string]$Version = "0.1.0",
    [string]$Target = "x86_64-pc-windows-msvc"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..\..").Path
$OutDir = Join-Path $RepoRoot "dist\windows"
$StageDir = Join-Path $OutDir "stage"
$BinDir = Join-Path $StageDir "bin"
$WixToolDir = Join-Path $OutDir ".wix"

New-Item -ItemType Directory -Force -Path $BinDir, $WixToolDir | Out-Null

# Reproducible build without leaking local user paths
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$env:RUSTFLAGS = "--remap-path-prefix=$RepoRoot=drivesky --remap-path-prefix=$CargoHome=cargo"

Write-Host "Building DriveSky release binary for $Target..."
Push-Location $RepoRoot
try {
    cargo build --release --bin drivesky --target $Target
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}

$ExePath = Join-Path $RepoRoot "target\$Target\release\drivesky.exe"
if (-not (Test-Path $ExePath)) {
    throw "Expected binary not found at $ExePath"
}

Copy-Item $ExePath (Join-Path $BinDir "drivesky.exe") -Force
Copy-Item (Join-Path $RepoRoot "LICENSE") (Join-Path $StageDir "LICENSE.txt") -Force
Copy-Item (Join-Path $RepoRoot "NOTICE.md") (Join-Path $StageDir "NOTICE.md") -Force
Copy-Item (Join-Path $RepoRoot "README.md") (Join-Path $StageDir "README.md") -Force

# Convert LICENSE to ASCII RTF for WixUI_Minimal
$LicenseText = Get-Content (Join-Path $RepoRoot "LICENSE") -Raw
$Escaped = $LicenseText.Replace("\", "\\").Replace("{", "\{").Replace("}", "\}").Replace("`r`n", "`n").Replace("`n", "\par`r`n")
$Rtf = "{\rtf1\ansi\deff0{\fonttbl{\f0 Tahoma;}}\f0\fs16 " + $Escaped + "}"
$LicenseRtf = Join-Path $OutDir "LICENSE.rtf"
[System.IO.File]::WriteAllText($LicenseRtf, $Rtf, [System.Text.Encoding]::ASCII)

# Always use pinned WiX v5.0.2 locally so it matches WixToolset.UI.wixext/5.0.2
$LocalWix = Join-Path $WixToolDir "wix.exe"
if (-not (Test-Path $LocalWix)) {
    Write-Host "Installing pinned WiX Toolset 5.0.2 locally..."
    dotnet tool install --tool-path $WixToolDir wix --version 5.0.2
    if ($LASTEXITCODE -ne 0) { throw "dotnet tool install wix failed with exit code $LASTEXITCODE" }
}
$WixExe = $LocalWix

$prevPref = $ErrorActionPreference
$ErrorActionPreference = "Continue"
& $WixExe extension add -g WixToolset.UI.wixext/5.0.2 | Out-Null
$ErrorActionPreference = $prevPref

$MsiPath = Join-Path $OutDir "DriveSky-$Version-x64.msi"
Write-Host "Building MSI: $MsiPath"
& $WixExe build (Join-Path $PSScriptRoot "DriveSky.wxs") `
    -arch x64 `
    -ext WixToolset.UI.wixext/5.0.2 `
    -d "Version=$Version" `
    -d "StageDir=$StageDir" `
    -d "LicenseRtf=$LicenseRtf" `
    -o $MsiPath

if ($LASTEXITCODE -ne 0) { throw "wix build failed with exit code $LASTEXITCODE" }

$Hash = (Get-FileHash $MsiPath -Algorithm SHA256).Hash
"$Hash  DriveSky-$Version-x64.msi" | Out-File -Encoding ascii (Join-Path $OutDir "SHA256SUMS.txt")
Write-Host "Successfully built $MsiPath (SHA256: $Hash)"

<#
.SYNOPSIS
    Builds the DriveSky Windows portable single-binary ZIP package (no installer or admin rights needed).
#>
param(
    [string]$Version = "0.1.0",
    [string]$Target = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path "$PSScriptRoot\..\..").Path
$OutDir = Join-Path $RepoRoot "dist\portable"
$BundleDir = Join-Path $OutDir "DriveSky-$Version-windows-portable"

if (Test-Path $BundleDir) { Remove-Item -Recurse -Force $BundleDir }
New-Item -ItemType Directory -Force -Path $BundleDir | Out-Null

$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$env:RUSTFLAGS = "--remap-path-prefix=$RepoRoot=drivesky --remap-path-prefix=$CargoHome=cargo"

Push-Location $RepoRoot
try {
    if ($Target) {
        cargo build --release --bin drivesky --target $Target
        $ExePath = Join-Path $RepoRoot "target\$Target\release\drivesky.exe"
    } else {
        cargo build --release --bin drivesky
        $ExePath = Join-Path $RepoRoot "target\release\drivesky.exe"
    }
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
    Pop-Location
}

Copy-Item $ExePath (Join-Path $BundleDir "drivesky.exe") -Force
Copy-Item (Join-Path $RepoRoot "LICENSE") (Join-Path $BundleDir "LICENSE.txt") -Force
Copy-Item (Join-Path $RepoRoot "NOTICE.md") (Join-Path $BundleDir "NOTICE.md") -Force
Copy-Item (Join-Path $RepoRoot "README.md") (Join-Path $BundleDir "README.md") -Force

$ZipPath = Join-Path $OutDir "DriveSky-$Version-windows-x64-portable.zip"
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path "$BundleDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal

$SizeMB = [math]::Round((Get-Item (Join-Path $BundleDir "drivesky.exe")).Length / 1MB, 2)
$Hash = (Get-FileHash $ZipPath -Algorithm SHA256).Hash
"$Hash  DriveSky-$Version-windows-x64-portable.zip" | Out-File -Encoding ascii (Join-Path $OutDir "SHA256SUMS.txt")
Write-Host "Portable executable: $SizeMB MB -> $ZipPath (SHA256: $Hash)"

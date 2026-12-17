$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Push-Location (Join-Path $repoRoot 'installer')
    cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Pop-Location

    $distDir = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null

    $setupBuilt = Join-Path $repoRoot 'installer\target\release\hayabusa-setup.exe'
    $setupDist = Join-Path $distDir 'HayabusaBrowser-Setup.exe'
    Copy-Item -Path $setupBuilt -Destination $setupDist -Force

    $len = (Get-Item $setupDist).Length
    $mb = [math]::Round($len / 1MB, 2)
    Write-Output "SETUP_EXE=$setupDist"
    Write-Output "SETUP_SIZE_BYTES=$len SETUP_SIZE_MB=$mb"
} finally {
    Pop-Location
}

<#
.SYNOPSIS
    Build, verify, and package CamBridge Windows x64 Release artifacts locally.
.DESCRIPTION
    Runs cargo fmt, clippy, unit tests, builds the optimized release binary,
    stages distribution files (cambridge.exe, LICENSE, THIRD_PARTY_NOTICES.md, README.md),
    creates a portable ZIP archive under dist/, and prints its SHA256 hash.
#>
[CmdletBinding()]
param(
    [switch]$SkipChecks,
    [string]$OutDir = "dist"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    if (-not $SkipChecks) {
        Write-Host "==> Checking formatting..." -ForegroundColor Cyan
        cargo fmt --check

        Write-Host "==> Running clippy (-D warnings)..." -ForegroundColor Cyan
        cargo clippy --all-targets --locked -- -D warnings

        Write-Host "==> Running workspace tests..." -ForegroundColor Cyan
        cargo test --locked
    }

    Write-Host "==> Building release binary..." -ForegroundColor Cyan
    cargo build --release --locked -p cambridge-app --bin cambridge

    $candidates = @(
        "target\x86_64-pc-windows-gnullvm\release\cambridge.exe",
        "target\x86_64-pc-windows-msvc\release\cambridge.exe",
        "target\release\cambridge.exe"
    )
    $exePath = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $exePath) {
        throw "Could not locate built cambridge.exe under target/"
    }

    $cargoToml = Get-Content "Cargo.toml" -Raw
    $version = if ($cargoToml -match 'version\s*=\s*"([^"]+)"') { $Matches[1] } else { "0.1.0" }

    $stageDir = Join-Path $OutDir "cambridge-$version-win64"
    $zipPath = Join-Path $OutDir "cambridge-$version-win64.zip"

    if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
    if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

    Copy-Item $exePath (Join-Path $stageDir "cambridge.exe")
    Copy-Item "LICENSE" (Join-Path $stageDir "LICENSE")
    Copy-Item "THIRD_PARTY_NOTICES.md" (Join-Path $stageDir "THIRD_PARTY_NOTICES.md")
    Copy-Item "README.md" (Join-Path $stageDir "README.md")

    Compress-Archive -Path "$stageDir\*" -DestinationPath $zipPath -CompressionLevel Optimal
    $hash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $exeSizeMB = [Math]::Round((Get-Item $exePath).Length / 1MB, 2)

    Write-Host ""
    Write-Host "Build & packaging succeeded!" -ForegroundColor Green
    Write-Host "  Version : $version"
    Write-Host "  Binary  : $exePath ($exeSizeMB MB)"
    Write-Host "  Archive : $zipPath"
    Write-Host "  SHA256  : $hash"
}
finally {
    Pop-Location
}

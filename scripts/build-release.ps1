<#
.SYNOPSIS
    Build, verify, and package CamBridge Windows x64 Release artifacts locally or in CI.
.DESCRIPTION
    Automatically uses MSVC when link.exe is available (standard Windows / GitHub Actions),
    or falls back cleanly to self-contained x86_64-pc-windows-gnullvm using rustup's bundled
    ld.lld.exe when no MSVC linker is installed.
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
    # Portable toolchain detection: prefer MSVC if link.exe exists, otherwise configure gnullvm dynamically.
    $hasMsvc = [bool](Get-Command link.exe -ErrorAction SilentlyContinue)
    $targetTriple = $null
    if (-not $hasMsvc) {
        $sysroot = (rustc --print sysroot).Trim()
        $lld = Join-Path $sysroot "lib\rustlib\x86_64-pc-windows-gnu\bin\gcc-ld\ld.lld.exe"
        if (Test-Path $lld) {
            $targetTriple = "x86_64-pc-windows-gnullvm"
            $env:CARGO_BUILD_TARGET = $targetTriple
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER = $lld
            $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_RUSTFLAGS = "-C linker-flavor=ld -C link-self-contained=yes"
            Write-Host "==> MSVC linker not found; using self-contained target $targetTriple with bundled ld.lld" -ForegroundColor Yellow
        }
    }

    if (-not $SkipChecks) {
        Write-Host "==> Checking formatting..." -ForegroundColor Cyan
        cargo fmt --check
        if ($LASTEXITCODE -ne 0) { throw "cargo fmt --check failed" }

        Write-Host "==> Running clippy (-D warnings)..." -ForegroundColor Cyan
        cargo clippy --all-targets --locked -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw "cargo clippy failed" }

        Write-Host "==> Running workspace tests..." -ForegroundColor Cyan
        cargo test --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
    }

    Write-Host "==> Building release binary..." -ForegroundColor Cyan
    cargo build --release --locked -p cambridge-app --bin cambridge
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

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
    $version = if ($cargoToml -match 'version\s*=\s*"([^"]+)"') { $Matches[1] } else { "0.3.0" }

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

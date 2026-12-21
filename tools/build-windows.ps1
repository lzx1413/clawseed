<#
.SYNOPSIS
Build the Windows x64 ACP-enabled ClawSeed binary and print its metadata.

.PARAMETER SkipTests
Skip the Windows-specific unit tests.

.EXAMPLE
./tools/build-windows.ps1
#>
param(
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

if (-not $SkipTests) {
    cargo test --locked -p clawseed-config --lib
    cargo test --locked -p clawseed-tools --lib platform::windows
}

cargo build --release --locked --no-default-features --features acp,rag-pdf

$exe = Join-Path $repoRoot "target\release\clawseed.exe"
if (-not (Test-Path $exe)) {
    throw "Expected Windows binary not found: $exe"
}
$version = & $exe --version
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host ""
Write-Host "Artifact: $exe"
Write-Host "Version : $version"
Write-Host "SHA256  : $hash"

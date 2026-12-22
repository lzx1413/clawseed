<#
.SYNOPSIS
Build and optionally package the Windows x64 ACP-enabled ClawSeed binary.

.PARAMETER SkipTests
Skip the Windows-specific unit tests.

.PARAMETER Package
Create a clean release folder and zip under dist/ with README, sample config,
and SHA256SUMS.txt.

.PARAMETER Version
Optional release version override (for example from a git tag v0.7.6). Used
for artifact/Setup filenames; defaults to the binary's --version output.

.EXAMPLE
./tools/build-windows.ps1

.EXAMPLE
./tools/build-windows.ps1 -SkipTests -Package
#>
param(
    [switch]$SkipTests,
    [switch]$Package,
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $repoRoot

if (-not $SkipTests) {
    cargo test --locked -p clawseed-config --lib
    cargo test --locked -p clawseed-tools --lib platform::windows
    cargo test --locked -p clawseed-tools --lib windows_job
    cargo test --locked -p clawseed-acp
}

cargo build --release --locked --no-default-features --features acp,rag-pdf

$exeCandidates = @(
    (Join-Path $repoRoot "target\release\clawseed.exe"),
    (Join-Path $repoRoot "target\x86_64-pc-windows-gnu\release\clawseed.exe")
)
$exe = $exeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $exe) {
    throw "Expected Windows binary not found: $($exeCandidates -join ', ')"
}
$exeVersion = (& $exe --version | Out-String).Trim()
$version = if ($Version.Trim()) {
    $Version.Trim() -replace '^[vV]', ''
} else {
    ($exeVersion -replace '^clawseed\s+', '').Trim()
}
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host ""
Write-Host "Artifact: $exe"
Write-Host "Version : $exeVersion"
Write-Host "PackageV: $version"
Write-Host "SHA256  : $hash"

if ($Package) {
    $packageAssets = Join-Path $repoRoot "packaging\windows"
    if (-not (Test-Path $packageAssets)) {
        throw "Packaging assets not found: $packageAssets"
    }
    $versionMatch = [regex]::Match($version, '\d+\.\d+\.\d+(?:[-+][A-Za-z0-9.-]+)?')
    $versionTag = if ($versionMatch.Success) { $versionMatch.Value } else { "dev" }
    $distRoot = Join-Path $repoRoot "dist"
    $packageName = "clawseed-windows-x64-acp"
    $packageDir = Join-Path $distRoot $packageName
    if (Test-Path $packageDir) {
        Remove-Item -Recurse -Force $packageDir
    }
    New-Item -ItemType Directory -Force -Path $packageDir | Out-Null
    Copy-Item $exe (Join-Path $packageDir "clawseed.exe")
    Copy-Item (Join-Path $packageAssets "README-Windows.txt") (Join-Path $packageDir "README-Windows.txt")
    Copy-Item (Join-Path $packageAssets "clawseed.toml.example") (Join-Path $packageDir "clawseed.toml.example")
    $checksumLines = @("clawseed.exe", "README-Windows.txt", "clawseed.toml.example") | ForEach-Object {
        $filePath = Join-Path $packageDir $_
        $fileHash = (Get-FileHash $filePath -Algorithm SHA256).Hash.ToLowerInvariant()
        "$fileHash  $_"
    }
    Set-Content -Path (Join-Path $packageDir "SHA256SUMS.txt") -Value $checksumLines -Encoding ASCII
    $zipPath = Join-Path $distRoot "$packageName-$versionTag.zip"
    if (Test-Path $zipPath) {
        Remove-Item -Force $zipPath
    }
    Compress-Archive -Path $packageDir -DestinationPath $zipPath -Force
    $zipHash = (Get-FileHash $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host ""
    Write-Host "Package: $zipPath"
    Write-Host "ZipSHA : $zipHash"

    $makensis = $null
    $makensisCommand = Get-Command makensis -ErrorAction SilentlyContinue
    if ($makensisCommand) {
        $makensis = $makensisCommand.Source
    } else {
        foreach ($candidate in @(
            "C:\Program Files (x86)\NSIS\makensis.exe",
            "C:\Program Files\NSIS\makensis.exe"
        )) {
            if (Test-Path $candidate) { $makensis = $candidate; break }
        }
    }
    if ($makensis) {
        $versionParts = @($versionTag -split '[^0-9]+' | Where-Object { $_ -ne '' })
        while ($versionParts.Count -lt 4) { $versionParts += "0" }
        $version4 = ($versionParts[0..3] -join ".")
        $setupPath = Join-Path $distRoot "ClawSeed-Setup-$versionTag-x64.exe"
        Push-Location (Join-Path $repoRoot "packaging\windows")
        try {
            & $makensis "/DVERSION=$versionTag" "/DVERSION4=$version4" "/DBINARY=$(Join-Path $packageDir 'clawseed.exe')" "/DOUTFILE=$setupPath" "clawseed.nsi" | Out-Host
            if ($LASTEXITCODE -ne 0) { throw "NSIS build failed with exit code $LASTEXITCODE" }
        } finally {
            Pop-Location
        }
        $setupHash = (Get-FileHash $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
        Write-Host "Setup  : $setupPath"
        Write-Host "SetupSHA: $setupHash"
    } else {
        Write-Warning "makensis (NSIS 3.x) not found; skipped building Setup EXE"
    }
}

<#
.SYNOPSIS
    Builds the Windows Inno Setup installer (.exe) for Brainstorm.

.EXAMPLE
    .\scripts\package-windows-installer.ps1
    .\scripts\package-windows-installer.ps1 -Version 0.1.0 -SkipBundle
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$Msys2Root = "C:\msys64",
    [string]$BundleDir = "dist\windows",
    [string]$OutDir = "dist",
    [switch]$SkipBundle
)

$ErrorActionPreference = "Stop"

$RepoDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

if ($Version -eq "") {
    $CargoToml = Get-Content (Join-Path $RepoDir "Cargo.toml")
    foreach ($line in $CargoToml) {
        if ($line -match '^version\s*=\s*"([^"]+)"') {
            $Version = $Matches[1]
            break
        }
    }
}
$Version = $Version.TrimStart('v')
if ($Version -eq "") {
    $Version = "0.1.0"
}

$ResolvedBundleDir = if ([System.IO.Path]::IsPathRooted($BundleDir)) {
    $BundleDir
} else {
    Join-Path $RepoDir $BundleDir
}

$ResolvedOutDir = if ([System.IO.Path]::IsPathRooted($OutDir)) {
    $OutDir
} else {
    Join-Path $RepoDir $OutDir
}

if (-not $SkipBundle) {
    & (Join-Path $PSScriptRoot "package-windows.ps1") -Msys2Root $Msys2Root -OutDir $ResolvedBundleDir
}

if (-not (Test-Path (Join-Path $ResolvedBundleDir "brainstorm.exe"))) {
    throw "Bundled brainstorm.exe not found in '$ResolvedBundleDir'. Run package-windows.ps1 first."
}

$IsccCandidates = @(
    (Get-Command "ISCC.exe" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
    "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
    "C:\Program Files\Inno Setup 6\ISCC.exe"
)
$Iscc = $IsccCandidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $Iscc) {
    throw "Inno Setup 6 (ISCC.exe) not found. Install Inno Setup 6 or add ISCC.exe to PATH."
}

if (-not (Test-Path $ResolvedOutDir)) {
    New-Item -ItemType Directory -Path $ResolvedOutDir -Force | Out-Null
}

$OutBase = "Brainstorm-$Version-windows-x64-setup"
$IssFile = Join-Path $PSScriptRoot "brainstorm.iss"

Write-Host "==> Compiling Windows installer via Inno Setup ($Iscc)..."
& $Iscc `
    "/DMyAppVersion=$Version" `
    "/DBundleDir=$ResolvedBundleDir" `
    "/DOutDir=$ResolvedOutDir" `
    "/DOutBaseFilename=$OutBase" `
    $IssFile

if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
}

Write-Host "==> Windows installer ready at: $(Join-Path $ResolvedOutDir "$OutBase.exe")"

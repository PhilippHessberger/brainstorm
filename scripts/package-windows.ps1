<#
.SYNOPSIS
    Packages Brainstorm for Windows as a portable bundle (GTK4 + Poppler DLLs & runtime data)
    and optionally registers the .brainstorm file association for the current user.

.EXAMPLE
    .\scripts\package-windows.ps1
    .\scripts\package-windows.ps1 -RegisterFileAssoc
    .\scripts\package-windows.ps1 -SkipBuild -OutDir dist\windows
#>
[CmdletBinding()]
param(
    [string]$Msys2Root = "C:\msys64",
    [string]$OutDir = "dist\windows",
    [string]$ZipPath = "",
    [switch]$SkipBuild,
    [switch]$RegisterFileAssoc
)

$ErrorActionPreference = "Stop"

$RepoDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$UcrtRoot = Join-Path $Msys2Root "ucrt64"
$UcrtBin = Join-Path $UcrtRoot "bin"
$BashExe = Join-Path $Msys2Root "usr\bin\bash.exe"

if (-not (Test-Path $UcrtBin)) {
    throw "MSYS2 UCRT64 bin directory not found at '$UcrtBin'. Install MSYS2 and mingw-w64-ucrt-x86_64-{rust,gtk4,poppler,adwaita-icon-theme}."
}

$env:PATH = "$UcrtBin;$env:PATH"

if (-not $SkipBuild) {
    Write-Host "==> Building Brainstorm (release)..."
    Push-Location $RepoDir
    try {
        & cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

$ReleaseExe = Join-Path $RepoDir "target\release\brainstorm-ui.exe"
if (-not (Test-Path $ReleaseExe)) {
    throw "Release binary not found at '$ReleaseExe'. Run without -SkipBuild first."
}

$TargetDir = if ([System.IO.Path]::IsPathRooted($OutDir)) {
    $OutDir
} else {
    Join-Path $RepoDir $OutDir
}

Write-Host "==> Preparing bundle directory '$TargetDir'..."
if (Test-Path $TargetDir) {
    Remove-Item -Recurse -Force $TargetDir
}
New-Item -ItemType Directory -Path $TargetDir | Out-Null

$BundleExe = Join-Path $TargetDir "brainstorm.exe"
Copy-Item $ReleaseExe $BundleExe

# Copy Poppler CLI tools next to brainstorm.exe so PDF import works out of the box
$ExtraBins = @("pdftoppm.exe", "pdfinfo.exe", "gdbus.exe", "gspawn-win64-helper.exe", "gspawn-win64-helper-console.exe")
foreach ($bin in $ExtraBins) {
    $src = Join-Path $UcrtBin $bin
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $TargetDir $bin)
    }
}

# Copy GDK-Pixbuf loaders (SVG, PNG, JPEG, etc.)
$PixbufRel = "lib\gdk-pixbuf-2.0\2.10.0"
$PixbufSrc = Join-Path $UcrtRoot $PixbufRel
$PixbufDst = Join-Path $TargetDir $PixbufRel
if (Test-Path $PixbufSrc) {
    Write-Host "==> Copying GDK-Pixbuf loaders..."
    New-Item -ItemType Directory -Path $PixbufDst -Force | Out-Null
    Copy-Item (Join-Path $PixbufSrc "loaders.cache") $PixbufDst -ErrorAction SilentlyContinue
    $LoadersSrc = Join-Path $PixbufSrc "loaders"
    if (Test-Path $LoadersSrc) {
        Copy-Item -Recurse $LoadersSrc (Join-Path $PixbufDst "loaders")
    }
}

# Copy GSettings schemas
$SchemasRel = "share\glib-2.0\schemas"
$SchemasSrc = Join-Path $UcrtRoot $SchemasRel
$SchemasDst = Join-Path $TargetDir $SchemasRel
if (Test-Path (Join-Path $SchemasSrc "gschemas.compiled")) {
    Write-Host "==> Copying GLib schemas..."
    New-Item -ItemType Directory -Path $SchemasDst -Force | Out-Null
    Copy-Item (Join-Path $SchemasSrc "gschemas.compiled") $SchemasDst
}

# Copy icon themes (Adwaita + hicolor) for GTK4 toolbar icons
foreach ($theme in @("Adwaita", "hicolor")) {
    $IconSrc = Join-Path $UcrtRoot "share\icons\$theme"
    $IconDst = Join-Path $TargetDir "share\icons\$theme"
    if (Test-Path $IconSrc) {
        Write-Host "==> Copying icon theme '$theme'..."
        New-Item -ItemType Directory -Path (Split-Path $IconDst -Parent) -Force | Out-Null
        Copy-Item -Recurse $IconSrc $IconDst
    }
}

# Copy Poppler data (CMaps / encodings) if present
$PopplerDataSrc = Join-Path $UcrtRoot "share\poppler"
if (Test-Path $PopplerDataSrc) {
    Write-Host "==> Copying Poppler data..."
    Copy-Item -Recurse $PopplerDataSrc (Join-Path $TargetDir "share\poppler")
}

# Collect all transitive UCRT64 DLL dependencies via ldd
Write-Host "==> Collecting required UCRT64 DLLs..."
$BinariesToScan = New-Object System.Collections.Generic.List[string]
$BinariesToScan.Add($BundleExe)
foreach ($bin in $ExtraBins) {
    $p = Join-Path $TargetDir $bin
    if (Test-Path $p) {
        $BinariesToScan.Add($p)
    }
}
$LoadersDst = Join-Path $PixbufDst "loaders"
if (Test-Path $LoadersDst) {
    Get-ChildItem -Path $LoadersDst -Filter "*.dll" | ForEach-Object {
        $BinariesToScan.Add($_.FullName)
    }
}

function ConvertTo-MsysPath([string]$WinPath) {
    $p = $WinPath -replace '\\', '/'
    if ($p -match '^([A-Za-z]):(.*)$') {
        return "/" + $Matches[1].ToLower() + $Matches[2]
    }
    return $p
}

$UcrtBinUnix = ConvertTo-MsysPath $UcrtBin
$DllSet = New-Object System.Collections.Generic.HashSet[string] ([System.StringComparer]::OrdinalIgnoreCase)

$QuotedArgs = ($BinariesToScan | ForEach-Object { "'" + (ConvertTo-MsysPath $_) + "'" }) -join " "
$lddOut = & $BashExe -lc "PATH='$UcrtBinUnix':`$PATH ldd $QuotedArgs" 2>$null
foreach ($line in $lddOut) {
    if ($line -match '=>\s+(/ucrt64/bin/[^\s]+\.dll)\s+') {
        $dllName = Split-Path $Matches[1] -Leaf
        [void]$DllSet.Add($dllName)
    }
}

foreach ($dll in ($DllSet | Sort-Object)) {
    $srcDll = Join-Path $UcrtBin $dll
    if (Test-Path $srcDll) {
        Copy-Item $srcDll (Join-Path $TargetDir $dll)
    }
}

Write-Host "==> Bundled $($DllSet.Count) DLLs into '$TargetDir'."

if ($RegisterFileAssoc) {
    Write-Host "==> Registering .brainstorm file association (HKCU)..."
    $ExtKey = "HKCU:\Software\Classes\.brainstorm"
    $ProgIdKey = "HKCU:\Software\Classes\Brainstorm.Document"
    $CmdKey = Join-Path $ProgIdKey "shell\open\command"

    New-Item -Path $ExtKey -Force | Out-Null
    Set-ItemProperty -Path $ExtKey -Name "(Default)" -Value "Brainstorm.Document"

    New-Item -Path $ProgIdKey -Force | Out-Null
    Set-ItemProperty -Path $ProgIdKey -Name "(Default)" -Value "Brainstorm Canvas"

    New-Item -Path $CmdKey -Force | Out-Null
    Set-ItemProperty -Path $CmdKey -Name "(Default)" -Value "`"$BundleExe`" `"%1`""

    # Notify Windows Explorer of the updated file association
    Add-Type -Namespace Win32 -Name Shell -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("shell32.dll")]
public static extern void SHChangeNotify(int wEventId, uint uFlags, System.IntPtr dwItem1, System.IntPtr dwItem2);
"@ -ErrorAction SilentlyContinue
    [Win32.Shell]::SHChangeNotify(0x08000000, 0x0000, [System.IntPtr]::Zero, [System.IntPtr]::Zero)

    Write-Host "==> Registered .brainstorm -> '$BundleExe'"
}

if ($ZipPath -ne "") {
    $ResolvedZip = if ([System.IO.Path]::IsPathRooted($ZipPath)) {
        $ZipPath
    } else {
        Join-Path $RepoDir $ZipPath
    }
    $ZipParent = Split-Path $ResolvedZip -Parent
    if ($ZipParent -and -not (Test-Path $ZipParent)) {
        New-Item -ItemType Directory -Path $ZipParent -Force | Out-Null
    }
    if (Test-Path $ResolvedZip) {
        Remove-Item -Force $ResolvedZip
    }
    Write-Host "==> Creating portable ZIP archive: $ResolvedZip"
    Compress-Archive -Path (Join-Path $TargetDir "*") -DestinationPath $ResolvedZip -CompressionLevel Optimal
    Write-Host "==> Portable ZIP ready at: $ResolvedZip"
}

Write-Host "==> Done! Portable bundle ready at: $TargetDir"

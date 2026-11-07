<#
.SYNOPSIS
  Builds the release exe and packages it: a versioned zip (+ .sha256) and, when WiX is installed, an MSI.

.DESCRIPTION
  Output goes to dist/:
    gl-v<version>-windows-x86_64.zip          gl-v<version>-windows-x86_64/{gl.exe, LICENSE, README.md}
    gl-v<version>-windows-x86_64.zip.sha256   "<hash>  <file>" (the in-app updater verifies against this)
    gl-v<version>-windows-x86_64.msi (+ .sha256)   only with -Installer and the `wix` tool on PATH

  The version is read from [workspace.package] in Cargo.toml. Pass -Tag v0.2.0 (CI does) to fail
  when the tag and the Cargo version disagree.

.EXAMPLE
  .\scripts\package.ps1                 # build + zip
  .\scripts\package.ps1 -Installer      # also build the MSI if wix is available
  .\scripts\package.ps1 -SkipBuild      # reuse target\release\gl-app.exe
#>
[CmdletBinding()]
param(
    [string]$Tag,
    [switch]$SkipBuild,
    [switch]$Installer
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$toml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($toml -notmatch '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') { throw 'Cannot read the workspace version from Cargo.toml' }
$version = $Matches[1]
if ($Tag -and ($Tag.TrimStart('v') -ne $version)) { throw "Tag $Tag does not match Cargo version $version. Bump [workspace.package] version first." }

if (-not $SkipBuild) {
    # SQLCipher (default feature) needs Strawberry Perl + NASM on PATH.
    $perl = Get-Command perl -ErrorAction SilentlyContinue
    if (-not (Get-Command nasm -ErrorAction SilentlyContinue) -or -not $perl -or ($perl.Source -notmatch 'Strawberry')) {
        . (Join-Path $PSScriptRoot 'build-env.ps1')
    }
    cargo build --release -p gl-app
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
}
$exe = Join-Path $root 'target\release\gl-app.exe'
if (-not (Test-Path $exe)) { throw "Missing $exe" }

$dist = Join-Path $root 'dist'
$name = "gl-v$version-windows-x86_64"
$stage = Join-Path $dist $name
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item $exe (Join-Path $stage 'gl.exe')
Copy-Item (Join-Path $root 'LICENSE'), (Join-Path $root 'README.md') $stage

function Write-Sha256([string]$file) {
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLower()
    [System.IO.File]::WriteAllText("$file.sha256", "$hash  $(Split-Path -Leaf $file)`n", [System.Text.Encoding]::ASCII)
    Write-Host "sha256 $hash  $(Split-Path -Leaf $file)"
}

# Zip with forward-slash entry names (Windows PowerShell 5.1's Compress-Archive writes backslashes).
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = Join-Path $dist "$name.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }
$fs = [System.IO.File]::Open($zip, 'Create')
try {
    $arc = New-Object System.IO.Compression.ZipArchive($fs, [System.IO.Compression.ZipArchiveMode]::Create)
    foreach ($f in Get-ChildItem $stage -File) {
        [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($arc, $f.FullName, "$name/$($f.Name)", [System.IO.Compression.CompressionLevel]::Optimal)
    }
    $arc.Dispose()
} finally { $fs.Dispose() }
Write-Sha256 $zip
Write-Host "zip:  $zip"

if ($Installer) {
    $wix = Get-Command wix -ErrorAction SilentlyContinue
    if (-not $wix) {
        Write-Warning 'wix not found, skipping the MSI. Install it with: dotnet tool install --global wix'
    } else {
        # MSI versions are numeric x.y.z; a pre-release suffix is dropped.
        $msiVersion = ($version -split '[-+]')[0]
        $msi = Join-Path $dist "$name.msi"
        & wix build (Join-Path $root 'packaging\windows\gl.wxs') -arch x64 -o $msi `
            -d "Version=$msiVersion" -d "SourceDir=$stage" -d "IconFile=$(Join-Path $root 'assets\icon.ico')"
        if ($LASTEXITCODE -ne 0) { throw 'wix build failed' }
        Write-Sha256 $msi
        Write-Host "msi:  $msi"
    }
}

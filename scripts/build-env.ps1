<#
.SYNOPSIS
  Prepares the shell for building gl with SQLCipher (vendored OpenSSL) on Windows.

.DESCRIPTION
  OpenSSL's build needs a native Perl (Strawberry) and NASM ahead of Git/MSYS perl on PATH.
  Dot-source it so the PATH change sticks in the current session:

      . .\scripts\build-env.ps1
      cargo build --release -p gl-app

  Override locations with $env:STRAWBERRY_ROOT / $env:NASM_DIR. The first OpenSSL build takes ~7 minutes.
  Contributors who do not want encryption can skip all of this: cargo build --no-default-features -p gl-app
#>
$strawberry = if ($env:STRAWBERRY_ROOT) { $env:STRAWBERRY_ROOT } else { 'C:\Strawberry' }
$nasmDir = if ($env:NASM_DIR) { $env:NASM_DIR } else { Join-Path $strawberry 'c\bin' }
$dirs = @((Join-Path $strawberry 'perl\bin'), $nasmDir)

$missing = @()
if (-not (Test-Path (Join-Path $dirs[0] 'perl.exe'))) {
    $missing += "Strawberry Perl not found at $($dirs[0])`n    install:  winget install StrawberryPerl.StrawberryPerl   (or: choco install strawberryperl)"
}
if (-not (Test-Path (Join-Path $nasmDir 'nasm.exe'))) {
    $missing += "NASM not found at $nasmDir`n    install:  winget install NASM.NASM   (or: choco install nasm; then set `$env:NASM_DIR)"
}
if ($missing.Count -gt 0) {
    Write-Warning "SQLCipher build prerequisites are missing:"
    $missing | ForEach-Object { Write-Warning "  $_" }
    Write-Warning "Or opt out of encryption: cargo build --no-default-features -p gl-app"
    return
}

$env:PATH = ($dirs -join ';') + ';' + $env:PATH
Write-Host "gl build env: perl = $((Get-Command perl).Source)"
Write-Host "gl build env: nasm = $((Get-Command nasm).Source)"

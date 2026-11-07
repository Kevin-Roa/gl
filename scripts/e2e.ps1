<#
.SYNOPSIS
  End-to-end check of the real app on Windows.

.DESCRIPTION
  1. Runs the hermetic backend test (tests/e2e.rs): empty data dir -> PIN profile -> wrong PIN
     rejected -> fixture Steam + folder libraries -> sync/merge -> real fake-game launch -> playtime.
  2. Builds gl-app (release), seeds a data dir with two profiles and a synced fixture library
     (examples/seed.rs, uses the OS keychain and cleans up after itself), then starts the real
     window and saves screenshots of the profile picker and the library into -Out.

  Usage:  . .\scripts\build-env.ps1; .\scripts\e2e.ps1 [-Out <dir>] [-SkipGui]
#>
param(
    [string]$Out = (Join-Path $env:TEMP 'gl-e2e'),
    [switch]$SkipGui
)
$ErrorActionPreference = 'Continue'  # cargo writes progress to stderr; failures are checked via $LASTEXITCODE
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host '== backend end-to-end test'
cargo test -p gl-backend --test e2e -- --nocapture
if ($LASTEXITCODE -ne 0) { throw 'backend e2e failed' }
if ($SkipGui) { return }

Write-Host '== release build'
cargo build --release -p gl-app
if ($LASTEXITCODE -ne 0) { throw 'build failed' }

Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class GlWin {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[void][GlWin]::SetProcessDPIAware()

function Save-Window([System.Diagnostics.Process]$p, [string]$path) {
    $h = $p.MainWindowHandle
    $r = New-Object GlWin+RECT
    [void][GlWin]::GetWindowRect($h, [ref]$r)
    $w = $r.R - $r.L; $ht = $r.B - $r.T
    $bmp = New-Object System.Drawing.Bitmap $w, $ht
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($r.L, $r.T, 0, 0, (New-Object System.Drawing.Size $w, $ht))
    $g.Dispose(); $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    Write-Host "saved $path (${w}x${ht})"
}

function Run-Window([string[]]$appArgs, [string]$png, [int]$settleSec) {
    $p = Start-Process -FilePath "$root\target\release\gl-app.exe" -ArgumentList $appArgs -PassThru
    try {
        $deadline = (Get-Date).AddSeconds(30)
        while ($p.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 250; $p.Refresh() }
        if ($p.MainWindowHandle -eq 0) { throw 'window did not appear' }
        [void][GlWin]::SetForegroundWindow($p.MainWindowHandle)
        Start-Sleep -Seconds $settleSec
        Save-Window $p $png
    } finally {
        if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
    }
}

if (Test-Path $Out) { Remove-Item -Recurse -Force $Out }
New-Item -ItemType Directory -Force "$Out\data", "$Out\fixtures" | Out-Null
$env:GL_DATA_DIR = "$Out\data"
try {
    Write-Host '== seed'
    cargo run --release -p gl-backend --example seed -- "$Out\data" "$Out\fixtures"
    if ($LASTEXITCODE -ne 0) { throw 'seed failed' }
    Run-Window @('--page', 'picker') "$Out\picker.png" 4
    Run-Window @('--page', 'library') "$Out\library.png" 6
} finally {
    Get-Process gl-app -ErrorAction SilentlyContinue | Stop-Process -Force
    cargo run --release -p gl-backend --example seed -- "$Out\data" "$Out\fixtures" --clean
}
Write-Host "screenshots in $Out"

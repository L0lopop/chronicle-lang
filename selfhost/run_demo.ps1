# run_demo.ps1 — runs the self-hosted Chronicle interpreter on demo.chron.
# Prefers the native Rust build (dist\chronicle.exe). Paths derive from this
# script so it works from any current directory.

$ErrorActionPreference = 'Stop'
$selfDir     = $PSScriptRoot
$projectRoot = Split-Path -Parent $selfDir
Set-Location $projectRoot

$host_       = Join-Path $projectRoot 'dist\chronicle.exe'
$interpreter = Join-Path $selfDir 'chronicle.chron'
$target      = Join-Path $selfDir 'demo.chron'

if (Test-Path -LiteralPath $host_) {
    & $host_ $interpreter $target
    exit $LASTEXITCODE
}

Write-Host "dist\chronicle.exe not found. Build it with scripts\build.bat first." -ForegroundColor Yellow
exit 1

# build_native.ps1 -- compile a generated Chronicle Rust file to a native exe.
#
# Usage:
#   powershell -File compiler\build_native.ps1 <name>
#
# It compiles build\native\<name>.rs into build\native\<name>.exe with the
# MSVC toolchain.  This machine has a partial Visual Studio install whose
# desktop lib\x64 is missing, so the OneCore lib directory is added as well.
# All paths are derived from this script's location; no project path is
# hard-coded.

param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Name
)

$ErrorActionPreference = 'Stop'

# Project root is the parent of the compiler\ directory that holds this script.
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$NativeDir = Join-Path $Root 'build\native'
New-Item -ItemType Directory -Force -Path $NativeDir | Out-Null

$Source = Join-Path $NativeDir ($Name + '.rs')
$Output = Join-Path $NativeDir ($Name + '.exe')

if (-not (Test-Path $Source)) {
    Write-Error "Generated source not found: $Source"
    exit 2
}

# Locate the newest installed MSVC toolset and Windows SDK.
$MsvcRoot = 'C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC'
$KitRoot  = 'C:\Program Files (x86)\Windows Kits\10\Lib'

$Msvc = (Get-ChildItem $MsvcRoot -Directory |
        Sort-Object Name -Descending | Select-Object -First 1).FullName
$Kit  = (Get-ChildItem $KitRoot -Directory |
        Sort-Object Name -Descending | Select-Object -First 1).FullName

# desktop lib\x64 may be absent on this install; onecore\x64 provides the
# same import libraries needed for a console binary.
$env:LIB = "$Msvc\lib\x64;$Msvc\lib\onecore\x64;$Kit\ucrt\x64;$Kit\um\x64;$env:LIB"

Write-Host "build_native: rustc -O $Source -o $Output"
& rustc -O $Source -o $Output
$Code = $LASTEXITCODE
if ($Code -ne 0) {
    Write-Host "build_native: rustc failed with exit code $Code"
    exit $Code
}

Write-Host "build_native: OK -> $Output"
exit 0

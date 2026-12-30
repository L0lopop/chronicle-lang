<#
.SYNOPSIS
    Builds the Chronicle interpreter (Rust) and stages chronicle.exe into dist\.

.DESCRIPTION
    Robust build entry point for this machine's partial Visual Studio install.
    The normal VC\Tools\MSVC\<ver>\lib\x64 CRT directory can be missing while
    lib\onecore\x64 and the Windows 10 SDK libraries are present. This script
    discovers the newest MSVC toolset and newest Windows SDK (no hard-coded
    toolset version), prepends %USERPROFILE%\.cargo\bin to PATH, and builds the
    LIB environment variable in the order the linker expects:

        <msvc>\lib\x64            (only when it exists)
        <msvc>\lib\onecore\x64
        <sdk>\ucrt\x64
        <sdk>\um\x64
        <existing LIB entries>

    It then runs cargo (release by default, debug with -Debug), and on success
    copies target\<profile>\chronicle.exe to dist\chronicle.exe.

.PARAMETER Debug
    Build the debug/dev profile instead of the default release profile.

.NOTES
    Any additional arguments after -Debug are forwarded to cargo build.

.EXAMPLE
    .\build.ps1
    .\build.ps1 -Debug
    .\build.ps1 --verbose
#>
# NOTE: this top-level block deliberately has NO [CmdletBinding()] and NO
# [Parameter()] attributes. Either one makes PowerShell treat the script as an
# advanced command and inject the common -Debug parameter, which collides with
# our own -Debug profile switch ("parameter 'Debug' defined multiple times").
# Extra arguments are forwarded to cargo via the automatic $args variable.
param(
    [switch]$Debug
)

# This script is intentionally compatible with Windows PowerShell 5.1.

$ScriptRoot  = $PSScriptRoot
$ProjectRoot = Split-Path -Parent $ScriptRoot

function Write-BuildInfo    { param([string]$Message) Write-Host "[build] $Message" -ForegroundColor Cyan }
function Write-BuildOk      { param([string]$Message) Write-Host "[build] $Message" -ForegroundColor Green }
function Write-BuildWarning { param([string]$Message) Write-Host "[build] WARNING: $Message" -ForegroundColor Yellow }
function Write-BuildError   { param([string]$Message) Write-Host "[build] ERROR: $Message" -ForegroundColor Red }

<#
    Discovers the newest MSVC toolset and Windows 10 SDK, prepends the cargo
    bin directory to PATH and rebuilds $env:LIB. Returns a small info object.
    This function is deliberately self-contained so its discovery logic can be
    dot-sourced/tested without invoking cargo.
#>
function Resolve-ChronicleToolchain {
    [CmdletBinding()]
    param()

    # --- Make sure cargo / rustc proxies are reachable ---------------------
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    $alreadyOnPath = $false
    foreach ($entry in @($env:PATH -split ';')) {
        if ($entry -and ($entry.TrimEnd('\') -ieq $cargoBin.TrimEnd('\'))) {
            $alreadyOnPath = $true
            break
        }
    }
    if (-not $alreadyOnPath) {
        $env:PATH = "$cargoBin;$env:PATH"
    }

    # --- Discover the newest MSVC toolset (wildcards, never hard-coded) ----
    $msvcGlobs = @(
        'C:\Program Files\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*',
        'C:\Program Files (x86)\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*'
    )

    $msvcCandidates = New-Object System.Collections.Generic.List[object]
    foreach ($glob in $msvcGlobs) {
        foreach ($dir in @(Get-ChildItem -Path $glob -Directory -ErrorAction SilentlyContinue)) {
            $version = $null
            if ([version]::TryParse($dir.Name, [ref]$version)) {
                $msvcCandidates.Add([pscustomobject]@{ Directory = $dir; Version = $version }) | Out-Null
            }
        }
    }

    $msvcPick = $msvcCandidates | Sort-Object -Property Version -Descending | Select-Object -First 1
    if (-not $msvcPick) {
        throw "No MSVC toolset directory was found under 'C:\Program Files*\Microsoft Visual Studio\*\*\VC\Tools\MSVC\*'."
    }
    $msvcRoot = $msvcPick.Directory.FullName

    # --- Discover the newest Windows 10 SDK lib version --------------------
    $sdkLibRoot = 'C:\Program Files (x86)\Windows Kits\10\Lib'
    $sdkCandidates = New-Object System.Collections.Generic.List[object]
    foreach ($dir in @(Get-ChildItem -Path (Join-Path $sdkLibRoot '*') -Directory -ErrorAction SilentlyContinue)) {
        $version = $null
        if ([version]::TryParse($dir.Name, [ref]$version)) {
            $sdkCandidates.Add([pscustomobject]@{ Directory = $dir; Version = $version }) | Out-Null
        }
    }

    $sdkPick = $sdkCandidates | Sort-Object -Property Version -Descending | Select-Object -First 1
    if (-not $sdkPick) {
        throw "No Windows SDK library version directory was found under '$sdkLibRoot'."
    }
    $sdkRoot = $sdkPick.Directory.FullName

    # --- Assemble LIB in the required order --------------------------------
    $libEntries = New-Object System.Collections.Generic.List[string]

    $msvcLibX64 = Join-Path $msvcRoot 'lib\x64'
    if (Test-Path -LiteralPath $msvcLibX64) {
        $libEntries.Add($msvcLibX64) | Out-Null
    }

    $oneCoreX64 = Join-Path $msvcRoot 'lib\onecore\x64'
    if (Test-Path -LiteralPath $oneCoreX64) {
        $libEntries.Add($oneCoreX64) | Out-Null
    }

    $ucrtX64 = Join-Path $sdkRoot 'ucrt\x64'
    if (Test-Path -LiteralPath $ucrtX64) {
        $libEntries.Add($ucrtX64) | Out-Null
    }

    $umX64 = Join-Path $sdkRoot 'um\x64'
    if (Test-Path -LiteralPath $umX64) {
        $libEntries.Add($umX64) | Out-Null
    }

    # Preserve any pre-existing LIB entries (de-duplicated, order kept).
    if ($env:LIB) {
        foreach ($existing in @($env:LIB -split ';')) {
            if ($existing -and -not $libEntries.Contains($existing)) {
                $libEntries.Add($existing) | Out-Null
            }
        }
    }
    $env:LIB = ($libEntries -join ';')

    return [pscustomobject]@{
        CargoBin   = $cargoBin
        MsvcRoot   = $msvcRoot
        SdkRoot    = $sdkRoot
        MsvcLibX64 = $msvcLibX64
        OneCoreX64 = $oneCoreX64
        UcrtX64    = $ucrtX64
        UmX64      = $umX64
        Lib        = $env:LIB
    }
}

# --------------------------------- main ------------------------------------

try {
    $toolchain = Resolve-ChronicleToolchain
} catch {
    Write-BuildError $_.Exception.Message
    exit 1
}

Write-BuildInfo "Project root : $ProjectRoot"
Write-BuildInfo "MSVC toolset : $($toolchain.MsvcRoot)"
Write-BuildInfo "Windows SDK  : $($toolchain.SdkRoot)"

if (-not (Test-Path -LiteralPath $toolchain.MsvcLibX64)) {
    Write-BuildWarning "MSVC lib\x64 is missing (partial Visual Studio install); using lib\onecore\x64."
}
foreach ($required in @($toolchain.OneCoreX64, $toolchain.UcrtX64, $toolchain.UmX64)) {
    if (-not (Test-Path -LiteralPath $required)) {
        Write-BuildWarning "Expected library directory is missing: $required"
    }
}

Write-BuildInfo "LIB          : $($toolchain.Lib)"

# Prefer the cargo.exe in the discovered cargo bin; fall back to PATH lookup.
$cargoExe = Join-Path $toolchain.CargoBin 'cargo.exe'
if (-not (Test-Path -LiteralPath $cargoExe)) {
    $cargoOnPath = Get-Command cargo.exe -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cargoOnPath) {
        $cargoExe = $cargoOnPath.Source
    } else {
        Write-BuildError "cargo.exe was not found in '$($toolchain.CargoBin)' or on PATH."
        exit 1
    }
}

# Cargo has no "--debug" flag: a plain "cargo build" uses the dev/debug profile
# and emits target\debug\chronicle.exe. Release is the default for this script.
$profileName = if ($Debug) { 'debug' } else { 'release' }
$cargoArguments = @('build')
if (-not $Debug) {
    $cargoArguments += '--release'
}
$forwardArgs = @($args | Where-Object { -not [string]::IsNullOrWhiteSpace([string]$_) })
if ($forwardArgs.Count -gt 0) {
    $cargoArguments += $forwardArgs
}

Write-BuildInfo "Profile      : $profileName"
Write-BuildInfo "Running      : cargo $($cargoArguments -join ' ')"
Write-Host ''

$cargoExitCode = 0
Push-Location -LiteralPath $ProjectRoot
try {
    & $cargoExe @cargoArguments
    $cargoExitCode = $LASTEXITCODE
} catch {
    Write-BuildError "Failed to start cargo: $($_.Exception.Message)"
    $cargoExitCode = 1
} finally {
    Pop-Location
}

if ($cargoExitCode -ne 0) {
    Write-Host ''
    Write-BuildError "cargo build failed with exit code $cargoExitCode."
    exit $cargoExitCode
}

# ----------------------------- stage artifact ------------------------------

$builtExe = Join-Path $ProjectRoot ("target\{0}\chronicle.exe" -f $profileName)
if (-not (Test-Path -LiteralPath $builtExe)) {
    Write-BuildError "Build succeeded but the expected binary was not found: $builtExe"
    exit 1
}

$distDir = Join-Path $ProjectRoot 'dist'
$distExe = Join-Path $distDir 'chronicle.exe'
try {
    if (-not (Test-Path -LiteralPath $distDir)) {
        New-Item -ItemType Directory -Path $distDir -Force -ErrorAction Stop | Out-Null
    }
    Copy-Item -LiteralPath $builtExe -Destination $distExe -Force -ErrorAction Stop
} catch {
    Write-BuildError "Could not stage chronicle.exe into dist\: $($_.Exception.Message)"
    exit 1
}

Write-Host ''
Write-BuildOk "Build succeeded ($profileName)."
Write-BuildOk "Copied $builtExe"
Write-BuildOk "     -> $distExe"
Write-Host ''
Write-Host 'Chronicle is ready: dist\chronicle.exe' -ForegroundColor Green

exit $cargoExitCode

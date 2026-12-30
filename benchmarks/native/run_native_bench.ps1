# ===========================================================================
# run_native_bench.ps1 - Chronicle native benchmark harness.
#
# Runs every b_*.chron in this directory with the tree-walking interpreter
# at <project-root>\dist\chronicle.exe, measures wall-clock time with
# Measure-Command, captures the exit code and the last output line, and
# prints a clean comparison table.
#
# For each benchmark it also looks for a compiler-produced native executable
# under <project-root>\build\native. The compiler may name the output after
# the source stem (b_fib.exe) or after the short name with the b_ prefix
# removed (fib.exe); both are checked. When a native executable is present
# it is timed the same way and a speedup (interpreter ms / native ms) is
# recorded. When it is absent the script prints:
#     native: pending (compiler not built)
# and still reports the interpreter timings. Missing native executables are
# never treated as a failure.
#
# Native executable calling convention:
#   A per-benchmark native exe is normally a standalone compiled program and
#   is launched with no arguments. If that launch exits non-zero or does not
#   print the same "BENCH OK ..." marker as the interpreter, the harness
#   retries once with the .chron source path as the first argument (for a
#   pipeline whose exe still expects the source file). The successful launch
#   is the one that gets timed and reported.
#
# This script is ASCII-only and targets Windows PowerShell 5.1. It never
# invokes cargo or the compiler.
# ===========================================================================

[CmdletBinding()]
param(
    # Override the directory searched for compiler-produced *.exe files.
    # Intended for testing; the default is <project-root>\build\native.
    [string]$NativeDir = ''
)

# Stable, locale-independent numeric output (dot decimal separator) and make
# any non-ASCII paths/program output round-trip as UTF-8 through captures.
try {
    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [Console]::OutputEncoding = $Utf8NoBom
    $OutputEncoding = $Utf8NoBom
}
catch { }
try {
    [System.Threading.Thread]::CurrentThread.CurrentCulture = [System.Globalization.CultureInfo]::InvariantCulture
}
catch { }

# This script lives in <project-root>\benchmarks\native, so the project root
# is two levels up: $PSScriptRoot\..\..  (native -> benchmarks -> root).
$ScriptDir = $PSScriptRoot
if ([string]::IsNullOrEmpty($ScriptDir)) {
    $ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
}
$ProjectRoot = [System.IO.Path]::GetFullPath((Join-Path $ScriptDir (Join-Path '..' '..')))

$ExePath = Join-Path (Join-Path $ProjectRoot 'dist') 'chronicle.exe'
if ([string]::IsNullOrEmpty($NativeDir)) {
    $NativeDir = Join-Path (Join-Path $ProjectRoot 'build') 'native'
}
# Resolve a caller-supplied relative directory against the launch directory
# before the harness pushes its working location to the project root.
try { $NativeDir = [System.IO.Path]::GetFullPath($NativeDir) } catch { }

$Files = @(Get-ChildItem -Path $ScriptDir -Filter 'b_*.chron' -File | Sort-Object Name)

# ---------------------------------------------------------------------------
# Small helpers (kept simple for PowerShell 5.1 compatibility).
# ---------------------------------------------------------------------------

function Get-LastNonEmptyLine {
    param([string]$Text)
    if ($null -eq $Text) { return '' }
    $all = $Text -split "`n"
    for ($i = $all.Count - 1; $i -ge 0; $i--) {
        $line = $all[$i].Trim()
        if ($line.Length -gt 0) { return $line }
    }
    return ''
}

function ConvertTo-NormalizedOutput {
    param([string]$Text)
    if ($null -eq $Text) { return '' }
    $lines = $Text -split "`n" | ForEach-Object { $_.Trim() }
    return (($lines -join "`n").Trim())
}

function Test-NativeResult {
    param([int]$ExitCode, [string]$Output, [string]$Marker)
    if ($ExitCode -ne 0) { return $false }
    if ([string]::IsNullOrEmpty($Marker)) { return $false }
    if ([string]::IsNullOrEmpty($Output)) { return $false }
    return $Output.Contains($Marker)
}

function Find-NativeExe {
    param([System.IO.FileInfo]$File, [string]$Directory)

    $stem = $File.BaseName                 # e.g. b_fib
    $short = $stem
    if ($short.Length -gt 2 -and $short.Substring(0, 2) -eq 'b_') {
        $short = $short.Substring(2)       # e.g. fib
    }

    # Prefer the EXACT source stem (b_fib.exe) so a same-named compiler
    # selftest (fib.exe) cannot shadow it; then fall back to the prefix-free
    # short name. De-duplicate the list.
    $names = @(
        ($stem + '.exe'),
        ('b_' + $short + '.exe'),
        ($short + '.exe')
    )
    $seen = @{}
    foreach ($name in $names) {
        if ($seen.ContainsKey($name)) { continue }
        $seen[$name] = $true
        $candidate = Join-Path $Directory $name
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    return $null
}

# ---------------------------------------------------------------------------
# Header / environment report.
# ---------------------------------------------------------------------------

Write-Host '======================================================================'
Write-Host ' Chronicle native benchmark harness (tree-walker vs native compiler)'
Write-Host '======================================================================'
Write-Host ("Script dir   : {0}" -f $ScriptDir)
Write-Host ("Project root : {0}" -f $ProjectRoot)
Write-Host ("Interpreter  : {0} [present={1}]" -f $ExePath, (Test-Path -LiteralPath $ExePath))
Write-Host ("Native dir   : {0} [present={1}]" -f $NativeDir, (Test-Path -LiteralPath $NativeDir))
Write-Host ("Benchmarks   : {0} b_*.chron file(s)" -f $Files.Count)
Write-Host ''

if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) {
    Write-Error ("Interpreter not found: {0}" -f $ExePath)
    exit 1
}
if ($Files.Count -eq 0) {
    Write-Warning ("No b_*.chron files found in {0}" -f $ScriptDir)
    exit 1
}

$Invariant = [System.Globalization.CultureInfo]::InvariantCulture
$Rows = @()
$InterpFailures = 0
$NativeOkCount = 0
$NativePendingCount = 0
$NativeFailCount = 0
$NativeMismatchCount = 0

Push-Location $ProjectRoot
try {
    foreach ($File in $Files) {
        $ChronPath = $File.FullName
        $Stem = $File.BaseName

        Write-Host '----------------------------------------------------------------------'
        Write-Host ("BENCH: {0}" -f $File.Name)

        # --- Interpreter run (always performed) ---------------------------
        $script:CapOut = ''
        $script:CapCode = 0
        $InterpMeasure = Measure-Command {
            $script:CapOut = & $ExePath $ChronPath 2>&1 | Out-String
            $script:CapCode = $LASTEXITCODE
        }
        $InterpMs = $InterpMeasure.TotalMilliseconds
        $InterpCode = [int]$script:CapCode
        $InterpOut = [string]$script:CapOut
        $InterpLast = Get-LastNonEmptyLine -Text $InterpOut

        Write-Host ("interpreter: {0} ms (exit {1}) last=""{2}""" -f `
            $InterpMs.ToString('N1', $Invariant), $InterpCode, $InterpLast)

        if ($InterpCode -ne 0) { $InterpFailures++ }

        # --- Native run (optional) ----------------------------------------
        $NativeExe = Find-NativeExe -File $File -Directory $NativeDir

        if (-not $NativeExe) {
            # Exact required status line (kept at column zero).
            Write-Host 'native: pending (compiler not built)'
            $NativePendingCount++
            $Rows += [pscustomobject]@{
                Benchmark    = $Stem
                InterpMs     = $InterpMs
                NativeMs     = $null
                Speedup      = $null
                ExitCode     = $InterpCode
                NativeStatus = 'pending'
            }
            Write-Host ''
            continue
        }

        # Try a standalone launch (no args) first, then a source-argument
        # launch. Only a run that exits 0 and emits the interpreter's marker
        # line is accepted as the real benchmark execution.
        $Attempts = @(
            [pscustomobject]@{ Mode = 'none';   UseSource = $false },
            [pscustomobject]@{ Mode = 'source'; UseSource = $true }
        )

        $Chosen = $null
        $LastAttempt = $null

        foreach ($Attempt in $Attempts) {
            $UseSource = [bool]$Attempt.UseSource
            $script:NativeOut = ''
            $script:NativeCode = 0
            $NativeMeasure = Measure-Command {
                if ($UseSource) {
                    $script:NativeOut = & $NativeExe $ChronPath 2>&1 | Out-String
                }
                else {
                    $script:NativeOut = & $NativeExe 2>&1 | Out-String
                }
                $script:NativeCode = $LASTEXITCODE
            }

            $AttemptOut = [string]$script:NativeOut
            $AttemptCode = [int]$script:NativeCode
            $AttemptMs = $NativeMeasure.TotalMilliseconds
            $AttemptLast = Get-LastNonEmptyLine -Text $AttemptOut
            $AttemptValid = Test-NativeResult -ExitCode $AttemptCode -Output $AttemptOut -Marker $InterpLast

            $LastAttempt = [pscustomobject]@{
                Mode   = $Attempt.Mode
                Ms     = $AttemptMs
                Code   = $AttemptCode
                Out    = $AttemptOut
                Last   = $AttemptLast
                Valid  = $AttemptValid
            }

            if ($AttemptValid) {
                $Chosen = $LastAttempt
                break
            }
        }

        if ($Chosen) {
            $NativeMs = $Chosen.Ms
            $NativeCode = $Chosen.Code
            $NativeLast = $Chosen.Last
            $NativeOut = $Chosen.Out
            $NativeMode = $Chosen.Mode

            $Speedup = 0.0
            if ($NativeMs -gt 0.0) {
                $Speedup = $InterpMs / $NativeMs
            }

            $InterpNorm = ConvertTo-NormalizedOutput -Text $InterpOut
            $NativeNorm = ConvertTo-NormalizedOutput -Text $NativeOut
            $Identical = ($InterpNorm -ceq $NativeNorm)

            Write-Host ("native: {0} ms (exit {1}) last=""{2}""" -f `
                $NativeMs.ToString('N1', $Invariant), $NativeCode, $NativeLast)
            Write-Host ("native exe: {0}" -f $NativeExe)
            if ($NativeMode -eq 'source') {
                Write-Host 'native args: source path (no-arg launch did not emit the marker)'
            }
            Write-Host ("speedup: {0}x (interpreter {1} ms / native {2} ms)" -f `
                $Speedup.ToString('0.00', $Invariant), `
                $InterpMs.ToString('N1', $Invariant), `
                $NativeMs.ToString('N1', $Invariant))
            if ($Identical) {
                Write-Host 'native output: identical to interpreter'
            }
            else {
                Write-Host 'native output: DIFFERS from interpreter (checksum or formatting mismatch)'
                $NativeMismatchCount++
            }

            $NativeOkCount++
            $Rows += [pscustomobject]@{
                Benchmark    = $Stem
                InterpMs     = $InterpMs
                NativeMs     = $NativeMs
                Speedup      = $Speedup
                ExitCode     = $InterpCode
                NativeStatus = 'ok'
            }
        }
        else {
            $Fail = $LastAttempt
            Write-Host ("native: present but no valid benchmark result (last mode={0}, exit {1}, {2} ms)" -f `
                $Fail.Mode, $Fail.Code, $Fail.Ms.ToString('N1', $Invariant))
            Write-Host ("native last line: ""{0}""" -f $Fail.Last)
            Write-Host 'speedup: n/a (native launch did not complete the benchmark)'
            $NativeFailCount++
            $Rows += [pscustomobject]@{
                Benchmark    = $Stem
                InterpMs     = $InterpMs
                NativeMs     = $Fail.Ms
                Speedup      = $null
                ExitCode     = $InterpCode
                NativeStatus = 'fail'
            }
        }

        Write-Host ''
    }
}
finally {
    Pop-Location
}

# ---------------------------------------------------------------------------
# Comparison table (fixed-width, pipe separated, ASCII).
# ---------------------------------------------------------------------------

Write-Host '======================================================================'
Write-Host ' RESULTS (Measure-Command wall time, includes process startup)'
Write-Host '======================================================================'

$RowFormat = '{0,-12} | {1,14} | {2,10} | {3,8} | {4,4}'
$Separator = ('-' * 12) + '-+-' + ('-' * 14) + '-+-' + ('-' * 10) + '-+-' + ('-' * 8) + '-+-' + ('-' * 4)

Write-Host ($RowFormat -f 'benchmark', 'interpreter ms', 'native ms', 'speedup', 'exit')
Write-Host $Separator

foreach ($Row in $Rows) {
    $InterpCell = $Row.InterpMs.ToString('N1', $Invariant)
    if ($Row.NativeStatus -eq 'ok') {
        $NativeCell = $Row.NativeMs.ToString('N1', $Invariant)
        $SpeedCell = $Row.Speedup.ToString('0.00', $Invariant) + 'x'
    }
    elseif ($Row.NativeStatus -eq 'fail') {
        $NativeCell = $Row.NativeMs.ToString('N1', $Invariant)
        $SpeedCell = 'n/a'
    }
    else {
        $NativeCell = 'pending'
        $SpeedCell = 'pending'
    }

    Write-Host ($RowFormat -f $Row.Benchmark, $InterpCell, $NativeCell, $SpeedCell, $Row.ExitCode)
}

Write-Host ''
Write-Host ("interpreter summary: {0}/{1} benchmark(s) exited 0" -f `
    ($Rows.Count - $InterpFailures), $Rows.Count)
Write-Host ("native summary: {0} valid ({1} output mismatch), {2} pending, {3} invalid" -f `
    $NativeOkCount, $NativeMismatchCount, $NativePendingCount, $NativeFailCount)

# Missing native executables are expected until the compiler lands; only an
# interpreter benchmark failure makes the harness exit non-zero.
if ($InterpFailures -gt 0) {
    exit 1
}
exit 0

# ===========================================================================
# run_benchmarks.ps1 - Chronicle benchmark runner.
#
# Runs every benchmarks\*.chron file in this directory, measures wall-clock
# time with Measure-Command, and prints each program's output followed by
# its exit code and elapsed milliseconds.
#
# Runtime: the native build at <project-root>\dist\chronicle.exe (path derived
# from this file). Build it once with scripts\build.bat. The script never
# invokes cargo and has no Python dependency.
# ===========================================================================

# Stable, locale-independent numeric output (dot decimal separator) and make
# any non-ASCII paths/program output round-trip as UTF-8 through captures.
try {
    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [Console]::OutputEncoding = $Utf8NoBom
    $OutputEncoding = $Utf8NoBom
}
catch { }
[System.Threading.Thread]::CurrentThread.CurrentCulture = [System.Globalization.CultureInfo]::InvariantCulture

# This script lives in <project-root>\benchmarks, so its parent is the root.
$BenchmarkDir = $PSScriptRoot
if ([string]::IsNullOrEmpty($BenchmarkDir)) {
    $BenchmarkDir = Split-Path -Parent $MyInvocation.MyCommand.Path
}
$ProjectRoot = Split-Path -Parent $BenchmarkDir
$ExePath = Join-Path $ProjectRoot (Join-Path 'dist' 'chronicle.exe')

$Files = Get-ChildItem -Path $BenchmarkDir -Filter '*.chron' -File | Sort-Object Name

Write-Host '======================================================================'
Write-Host ' Chronicle benchmark suite'
Write-Host '======================================================================'
Write-Host ("Benchmark dir : {0}" -f $BenchmarkDir)
Write-Host ("Project root  : {0}" -f $ProjectRoot)
Write-Host ("Exe candidate : {0} [present={1}]" -f $ExePath, (Test-Path -LiteralPath $ExePath))
Write-Host ("Chron files   : {0}" -f ($Files.Count))

if (-not $Files -or $Files.Count -eq 0) {
    Write-Warning ("No .chron files found in {0}" -f $BenchmarkDir)
    exit 1
}

if (-not (Test-Path -LiteralPath $ExePath)) {
    Write-Error "dist\chronicle.exe not found. Build it first with scripts\build.bat."
    exit 1
}
Write-Host ("Runner        : native executable {0}" -f $ExePath)
Write-Host ''

# Run from the project root so relative paths match the documented commands.
Push-Location $ProjectRoot
try {
    $Failures = 0
    $Results = @()

    foreach ($File in $Files) {
        $ChronPath = $File.FullName

        Write-Host '----------------------------------------------------------------------'
        Write-Host ("BENCHMARK : {0}" -f $File.Name)
        Write-Host '----------------------------------------------------------------------'

        # Measure-Command discards the block's success output, so capture the
        # program output and exit code into script-scoped variables inside it.
        $script:CapturedOutput = ''
        $script:CapturedExit = 0

        $Measurement = Measure-Command {
            $script:CapturedOutput = & $ExePath $ChronPath 2>&1 | Out-String
            $script:CapturedExit = $LASTEXITCODE
        }
        $ElapsedMs = $Measurement.TotalMilliseconds

        Write-Host $script:CapturedOutput.TrimEnd()
        Write-Host '......................................................................'
        Write-Host ("exit={0}   time={1:N1} ms" -f $script:CapturedExit, $ElapsedMs)

        if ($script:CapturedExit -ne 0) {
            $Failures++
            Write-Host 'RESULT: FAILED'
        }
        else {
            Write-Host 'RESULT: OK'
        }
        Write-Host ''

        $Results += [pscustomobject]@{
            Benchmark    = $File.Name
            ExitCode     = [int]$script:CapturedExit
            Milliseconds = [math]::Round($ElapsedMs, 1)
        }
    }

    Write-Host '======================================================================'
    Write-Host ' SUMMARY (Measure-Command wall time, includes process startup)'
    Write-Host '======================================================================'
    $Results | Format-Table -AutoSize | Out-Host

    if ($Failures -gt 0) {
        Write-Host ("{0} benchmark(s) failed." -f $Failures)
        exit 1
    }

    $TotalMs = ($Results | Measure-Object -Property Milliseconds -Sum).Sum
    Write-Host ("All {0} benchmark(s) exited 0. Total measured time: {1:N1} ms" -f $Results.Count, $TotalMs)
    exit 0
}
finally {
    Pop-Location
}

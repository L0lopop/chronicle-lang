# run_compare.ps1 - Chronicle vs CPython on identical benchmark tasks.
# Runs each task under: CPython, Chronicle tree-walker (dist\chronicle.exe),
# and the Chronicle native compiler output (build\native\b_<name>.exe).
# Whole-process wall time (includes interpreter startup), 5 trials, median.
# ASCII-only; all paths are relative to the project root.

$ErrorActionPreference = 'Continue'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}

$ScriptDir = $PSScriptRoot
if (-not $ScriptDir) { $ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path }
$Root = (Resolve-Path (Join-Path $ScriptDir '..\..')).Path
Set-Location $Root

$Trials = 5
$Names = @('fib', 'loops', 'sieve', 'strings')
$ChronExe = 'dist\chronicle.exe'
$ResultsFile = Join-Path $ScriptDir 'results.txt'

function Normalize-Output($text) {
    return (($text | Out-String) -replace "`r`n", "`n").Trim()
}

function Run-Once($file, $argList) {
    if ($argList -and $argList.Count -gt 0) {
        return Normalize-Output (& $file @argList 2>&1)
    }
    return Normalize-Output (& $file 2>&1)
}

function Median-Ms($file, $argList) {
    $samples = @()
    for ($i = 0; $i -lt $Trials; $i++) {
        $t = Measure-Command {
            if ($argList -and $argList.Count -gt 0) {
                & $file @argList 2>&1 | Out-Null
            } else {
                & $file 2>&1 | Out-Null
            }
        }
        $samples += $t.TotalMilliseconds
    }
    $sorted = $samples | Sort-Object
    return [math]::Round($sorted[[int][math]::Floor($sorted.Count / 2)], 1)
}

$report = New-Object System.Collections.Generic.List[string]
function Emit($line) {
    Write-Host $line
    $script:report.Add($line) | Out-Null
}

Emit '================================================================================'
Emit ' Chronicle vs CPython - identical tasks, whole-process wall time (median of 5)'
Emit '================================================================================'
Emit (' date: ' + (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))
Emit (' python: ' + ((python --version 2>&1) -join ''))
Emit (' chronicle host: ' + $ChronExe)
Emit ''

$header = '{0,-9} {1,12} {2,12} {3,12}   {4}' -f 'task', 'Python ms', 'Chron ms', 'Native ms', 'output match'
Emit $header
Emit ('-' * 84)

foreach ($name in $Names) {
    $pyPath    = "benchmarks\python_compare\b_$name.py"
    $chronPath = "benchmarks\native\b_$name.chron"
    $nativeExe = "build\native\b_$name.exe"

    # --- correctness: one run per runtime ---
    $outPy   = Run-Once 'python' @($pyPath)
    $outCh   = Run-Once $ChronExe @($chronPath)
    $hasNative = Test-Path $nativeExe
    $outNat = ''
    if ($hasNative) { $outNat = Run-Once $nativeExe @() }

    $matchCh = ($outPy -ceq $outCh)
    $matchNat = $true
    if ($hasNative) { $matchNat = ($outPy -ceq $outNat) }
    $matchText = if ($matchCh -and $matchNat) { 'IDENTICAL' } else { 'DIFF' }

    # --- timing ---
    $msPy = Median-Ms 'python' @($pyPath)
    $msCh = Median-Ms $ChronExe @($chronPath)
    $msNat = $null
    if ($hasNative) { $msNat = Median-Ms $nativeExe @() }

    $natCell = if ($msNat -ne $null) { ('{0,12:N1}' -f $msNat) } else { ('{0,12}' -f '-') }
    $row = '{0,-9} {1,12:N1} {2,12:N1} {3}   {4}' -f $name, $msPy, $msCh, $natCell, $matchText
    Emit $row

    # ratios line
    $rCh = [math]::Round($msCh / $msPy, 2)
    $ratioLine = "          Chronicle/Python = ${rCh}x (>1 means Python faster)"
    if ($msNat -ne $null) {
        $rNatPy = [math]::Round($msNat / $msPy, 2)
        $speed = [math]::Round($msCh / $msNat, 2)
        $ratioLine += " | Native/Python = ${rNatPy}x | native vs interpreter = ${speed}x"
    }
    Emit $ratioLine

    if (-not $matchCh) {
        Emit "  [DIFF] Chronicle output for $name :"
        Emit ("    PY: " + ($outPy -split "`n" | Select-Object -First 2 | Out-String).Trim())
        Emit ("    CH: " + ($outCh -split "`n" | Select-Object -First 2 | Out-String).Trim())
    }
    if ($hasNative -and -not $matchNat) {
        Emit "  [DIFF] Native output for $name differs from Python."
    }
}

Emit ''
Emit 'Notes: timings include process startup. fib/loops are compute-dominated;'
Emit 'sieve (N=400) is startup-dominated. Chronicle stores a revision history per'
Emit 'variable, so loop counters keep a chronicle; the native codegen keeps the same'
Emit 'dynamic Val/Env model (it removes AST walking, not dynamic dispatch).'

$report | Out-File -FilePath $ResultsFile -Encoding utf8
Write-Host ''
Write-Host "Results saved to: $ResultsFile"

<#
.SYNOPSIS
    Runs the Chronicle test suite and all examples, reporting PASS/FAIL.

.DESCRIPTION
    - Builds the interpreter first (via scripts\build.ps1) if dist\chronicle.exe
      is missing.
    - Runs dist\chronicle.exe on tests\test_core.chron and every
      tests\test_*.chron file (test_core.chron is de-duplicated because it also
      matches test_*.chron).
    - Runs every examples\*.chron. If a sibling "<name>.input.txt" exists it is
      piped to the interpreter as stdin; otherwise stdin is closed immediately
      (EOF) so an interactive example cannot hang the runner.
    - Prints a per-file PASS/FAIL line with captured output and final totals.
    - Exits 1 if any file failed, otherwise 0.

    Pass/fail is determined by the interpreter process exit code (the Chronicle
    test contract aborts a failed assertion with a non-zero exit code); the
    captured output is shown for diagnostics and the success banner.
#>
[CmdletBinding()]
param(
    # Accept (and ignore) any extra arguments forwarded by test.bat so the
    # wrapper can safely pass %* through.
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$RemainingArguments
)

# Windows PowerShell 5.1 compatible.
$ErrorActionPreference = 'Continue'

$ScriptRoot  = $PSScriptRoot
$ProjectRoot = Split-Path -Parent $ScriptRoot
$ExePath     = Join-Path $ProjectRoot 'dist\chronicle.exe'
$BuildScript = Join-Path $ScriptRoot 'build.ps1'

function Get-RelativeProjectPath {
    param([Parameter(Mandatory = $true)][string]$FullPath)
    $prefix = $ProjectRoot.TrimEnd('\') + '\'
    if ($FullPath.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $FullPath.Substring($prefix.Length)
    }
    return $FullPath
}

<#
    Runs the interpreter on one .chron file, optionally piping a text file to
    stdin. Returns a result object with exit code, captured output and status.
#>
function Invoke-ChronicleFile {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [string]$StdinPath
    )

    $activeStdin = $null
    if ($StdinPath -and (Test-Path -LiteralPath $StdinPath)) {
        $activeStdin = $StdinPath
    }

    $result = [pscustomobject]@{
        Path      = $Path
        StdinPath = $activeStdin
        UsedStdin = [bool]$activeStdin
        ExitCode  = $null
        Passed    = $false
        Output    = ''
        Error     = $null
    }

    $merged = $null
    try {
        if ($activeStdin) {
            # Requested pattern: feed the input file lines through stdin.
            $merged = Get-Content -LiteralPath $activeStdin | & $script:ExePath $Path 2>&1
        } else {
            # Empty pipeline connects stdin and closes it at once (EOF),
            # preventing a script that reads input from blocking the runner.
            $merged = @() | & $script:ExePath $Path 2>&1
        }
        $result.ExitCode = $LASTEXITCODE
    } catch {
        $result.ExitCode = -1
        $result.Error = $_.Exception.Message
        $merged = @($_.Exception.Message)
    }

    # Normalize stdout strings and stderr ErrorRecords into plain text lines.
    $lines = New-Object System.Collections.Generic.List[string]
    foreach ($item in @($merged)) {
        if ($null -eq $item) { continue }
        if ($item -is [System.Management.Automation.ErrorRecord]) {
            $message = $item.Exception.Message
            if ($null -ne $message) { $lines.Add([string]$message) }
        } else {
            $lines.Add([string]$item)
        }
    }
    $result.Output = ($lines -join [Environment]::NewLine)
    $result.Passed = ($result.ExitCode -eq 0)
    return $result
}

function Show-ChronicleResult {
    param([Parameter(Mandatory = $true)]$Result)

    $relative = Get-RelativeProjectPath -FullPath $Result.Path
    $stdinTag = ''
    if ($Result.StdinPath) {
        $stdinTag = ', stdin=' + [System.IO.Path]::GetFileName($Result.StdinPath)
    }

    if ($Result.Passed) {
        Write-Host ("  [PASS] {0}" -f $relative) -ForegroundColor Green -NoNewline
        Write-Host ("  (exit 0{0})" -f $stdinTag) -ForegroundColor DarkGray

        $lastLine = $null
        foreach ($candidate in @($Result.Output -split '\r?\n' | Where-Object { $_.Trim() -ne '' })) {
            $lastLine = $candidate.Trim()
        }
        if ($lastLine) {
            if ($lastLine.Length -gt 120) { $lastLine = $lastLine.Substring(0, 117) + '...' }
            Write-Host ("         > {0}" -f $lastLine) -ForegroundColor DarkGray
        }
    } else {
        $codeText = if ($null -ne $Result.ExitCode) { [string]$Result.ExitCode } else { 'n/a' }
        Write-Host ("  [FAIL] {0}" -f $relative) -ForegroundColor Red -NoNewline
        Write-Host ("  (exit {0}{1})" -f $codeText, $stdinTag) -ForegroundColor DarkGray

        if (-not [string]::IsNullOrWhiteSpace($Result.Output)) {
            foreach ($line in ($Result.Output -split '\r?\n')) {
                Write-Host ("         | {0}" -f $line) -ForegroundColor Yellow
            }
        }
        if ($Result.Error) {
            Write-Host ("         ! {0}" -f $Result.Error) -ForegroundColor Red
        }
    }
}

# ------------------------- ensure the interpreter --------------------------

if (-not (Test-Path -LiteralPath $ExePath)) {
    Write-Host ''
    Write-Host 'dist\chronicle.exe is missing; building it first via scripts\build.ps1 ...' -ForegroundColor Yellow
    Write-Host ''
    if (-not (Test-Path -LiteralPath $BuildScript)) {
        Write-Host "[test] ERROR: build script not found: $BuildScript" -ForegroundColor Red
        exit 1
    }

    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $BuildScript
    $buildExitCode = $LASTEXITCODE

    if ($buildExitCode -ne 0 -or -not (Test-Path -LiteralPath $ExePath)) {
        Write-Host ''
        Write-Host "[test] ERROR: automatic build did not produce dist\chronicle.exe (build exit code $buildExitCode)." -ForegroundColor Red
        Write-Host '[test] Fix the build (or run scripts\build.bat), then re-run tests.' -ForegroundColor Red
        exit 1
    }
}

# Decode Chronicle's output as UTF-8 and send UTF-8 to its stdin.
$OutputEncoding = New-Object System.Text.UTF8Encoding($false)
try { [Console]::OutputEncoding = $OutputEncoding } catch { }

# --------------------------- discover test files ---------------------------

$testDir = Join-Path $ProjectRoot 'tests'
$coreTest = Join-Path $testDir 'test_core.chron'

$testList = New-Object System.Collections.Generic.List[string]
if (Test-Path -LiteralPath $coreTest) {
    $testList.Add($coreTest)
}
if (Test-Path -LiteralPath $testDir) {
    foreach ($file in @(Get-ChildItem -LiteralPath $testDir -Filter 'test_*.chron' -File -ErrorAction SilentlyContinue | Sort-Object Name)) {
        $testList.Add($file.FullName)
    }
}
# test_core.chron also matches test_*.chron, so de-duplicate (core stays first).
$testPaths = @($testList | Select-Object -Unique)

# ---------------------------- discover examples ----------------------------

$examplesDir = Join-Path $ProjectRoot 'examples'
$exampleEntries = New-Object System.Collections.Generic.List[object]
if (Test-Path -LiteralPath $examplesDir) {
    foreach ($file in @(Get-ChildItem -LiteralPath $examplesDir -Filter '*.chron' -File -ErrorAction SilentlyContinue | Sort-Object Name)) {
        $inputName = [System.IO.Path]::GetFileNameWithoutExtension($file.Name) + '.input.txt'
        $inputPath = Join-Path $examplesDir $inputName
        if (-not (Test-Path -LiteralPath $inputPath)) { $inputPath = $null }
        $exampleEntries.Add([pscustomobject]@{
            Script    = $file.FullName
            InputPath = $inputPath
        }) | Out-Null
    }
}

# --------------------------------- run -------------------------------------

$testsPassed = 0
$testsFailed  = 0
$examplesPassed = 0
$examplesFailed = 0
$runError = $null

Push-Location -LiteralPath $ProjectRoot
try {
    Write-Host ''
    Write-Host '============================================================' -ForegroundColor White
    Write-Host ' Chronicle test runner' -ForegroundColor White
    Write-Host " Root : $ProjectRoot" -ForegroundColor DarkGray
    Write-Host " Exe  : $ExePath" -ForegroundColor DarkGray
    Write-Host '============================================================' -ForegroundColor White

    Write-Host ''
    Write-Host 'Test suites (tests\test_core.chron and tests\test_*.chron)' -ForegroundColor Cyan
    if ($testPaths.Count -eq 0) {
        Write-Host '  (no tests\test_*.chron files found)' -ForegroundColor DarkYellow
    } else {
        foreach ($testPath in $testPaths) {
            $result = Invoke-ChronicleFile -Path $testPath
            Show-ChronicleResult -Result $result
            if ($result.Passed) { $testsPassed++ } else { $testsFailed++ }
        }
    }

    Write-Host ''
    Write-Host 'Examples (examples\*.chron)' -ForegroundColor Cyan
    if ($exampleEntries.Count -eq 0) {
        Write-Host '  (no examples\*.chron files found)' -ForegroundColor DarkYellow
    } else {
        foreach ($entry in $exampleEntries) {
            $result = Invoke-ChronicleFile -Path $entry.Script -StdinPath $entry.InputPath
            Show-ChronicleResult -Result $result
            if ($result.Passed) { $examplesPassed++ } else { $examplesFailed++ }
        }
    }

    $totalPassed = $testsPassed + $examplesPassed
    $totalFailed = $testsFailed + $examplesFailed
    $totalCount  = $totalPassed + $totalFailed

    Write-Host ''
    Write-Host '============================ Summary ========================' -ForegroundColor White
    Write-Host (" Tests    : {0} passed, {1} failed ({2} total)" -f $testsPassed, $testsFailed, ($testsPassed + $testsFailed))
    Write-Host (" Examples : {0} passed, {1} failed ({2} total)" -f $examplesPassed, $examplesFailed, ($examplesPassed + $examplesFailed))
    Write-Host (" TOTAL    : {0} passed, {1} failed ({2} total)" -f $totalPassed, $totalFailed, $totalCount)
    if ($totalFailed -gt 0) {
        Write-Host ' RESULT   : FAIL' -ForegroundColor Red
    } else {
        Write-Host ' RESULT   : PASS' -ForegroundColor Green
    }
    Write-Host '============================================================' -ForegroundColor White
    Write-Host ''
} catch {
    $runError = $_
} finally {
    Pop-Location
}

if ($runError) {
    Write-Host ''
    Write-Host "[test] ERROR: test runner aborted: $($runError.Exception.Message)" -ForegroundColor Red
    exit 1
}

if (($testsFailed + $examplesFailed) -gt 0) {
    exit 1
}
exit 0

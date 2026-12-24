# Line coverage of one workspace crate, measured from its own tests, on a
# Windows development PC (Windows PowerShell 5.1+ / pwsh). No admin rights,
# no extra tool: it uses the llvm-profdata and llvm-cov programs that rustup
# installs with the component `llvm-tools-preview`.
#
#   powershell -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate rapid-core
#   powershell -ExecutionPolicy Bypass -File scripts\coverage.ps1 -Crate kine -Minimum 85 -Offline
#
# What it does:
#   1. builds the crate's tests with `-C instrument-coverage` into a build
#      folder of its own (an instrumented build in the usual folder would
#      make the next ordinary build compile everything again),
#   2. runs them (`cargo test -p <crate> --tests`),
#   3. merges the profiles and prints llvm-cov's table for the files under
#      crates\<crate>\src,
#   4. prints one line
#        coverage: crate=rapid-core lines=8221/8579 95.83% minimum=85% files=12
#      and exits 0 at or above the minimum, 1 below it, 2 when nothing was
#      measured (a tool is missing, the tests fail, ...).
#
# The minimum is the project's gate (docs/testing.md): 85 % line coverage on
# rapid-core, kine, virtual-controller and backup. CI measures the same with
# cargo-llvm-cov on Linux; this script is the local way to see the number
# before pushing. Doc-tests are not counted (measuring them needs an
# unstable compiler flag).
#
# llvm-cov may warn "N functions have mismatched data". A test program
# holds an unused copy (hash 0, no counters) of a function that another
# test program compiled and ran; llvm-cov skips the copy and reports the
# function from a program whose record matches the profile (with none, the
# function is left out of the table). In the measurements of 2026-12-24
# every such function was in a registry crate (glam, hashbrown, foldhash,
# allocator-api2), outside the counted files. To list them, run the
# llvm-cov report line of this script by hand with -dump. The full story,
# with the measurement and its sources: docs/decisions.md, package REL-a6a.
#
# House rules for this file (as for scripts\openstation.ps1): ASCII only and
# no PowerShell 7 syntax.

[CmdletBinding()]
param(
    # The crate to measure: a folder name under crates\.
    [Parameter(Mandatory = $true)]
    [string]$Crate,

    # Smallest line coverage, in percent, that still passes.
    [double]$Minimum = 85,

    # Build folder of the instrumented build. Default:
    # %LOCALAPPDATA%\openstation-target-cov.
    [string]$TargetDir = '',

    # The target the tests are built for (docs/decisions.md, ADR-005: local
    # Windows builds use the MSVC target).
    [string]$Target = 'x86_64-pc-windows-msvc',

    # Pass --offline to cargo.
    [switch]$Offline
)

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

# "Nothing was measured": say why and leave with exit code 2.
function Stop-Coverage([string]$Message) {
    Write-Host "coverage: not measured - $Message"
    exit 2
}

# Run a program; its standard output is this function's output, its error
# output (cargo's progress, llvm-cov's warnings) goes to the host. Windows
# PowerShell 5.1 turns every error-output line of a program into an error
# record when the caller redirects the script's output (`*> log.txt`), and
# with 'Stop' the first progress line of cargo would end the script; so the
# preference is 'Continue' in here and the lines are passed on as text.
# $LASTEXITCODE is the program's exit code afterwards.
function Invoke-Tool([string]$Program, [string[]]$Arguments) {
    $ErrorActionPreference = 'Continue'
    & $Program @Arguments 2>&1 | ForEach-Object {
        if ($_ -is [System.Management.Automation.ErrorRecord]) {
            Write-Host $_.Exception.Message
        } else {
            $_
        }
    }
}

# A path (or a part of one) as a pattern for llvm-cov's
# --ignore-filename-regex, a POSIX extended expression: each separator
# matches \ or /, each ASCII letter either case (Windows paths are not case
# sensitive, and the drive letter's case differs between tools), digits and
# other non-ASCII characters stand for themselves, and every other character
# is escaped with a backslash, which makes it literal.
function ConvertTo-PathPattern([string]$Text) {
    $out = New-Object System.Text.StringBuilder
    foreach ($c in $Text.ToCharArray()) {
        $code = [int]$c
        if ($c -eq '\' -or $c -eq '/') {
            [void]$out.Append('[\\/]')
        } elseif (($code -ge 65 -and $code -le 90) -or ($code -ge 97 -and $code -le 122)) {
            [void]$out.Append('[' + [char]::ToLowerInvariant($c) + [char]::ToUpperInvariant($c) + ']')
        } elseif (($code -ge 48 -and $code -le 57) -or $code -gt 127) {
            [void]$out.Append($c)
        } else {
            [void]$out.Append('\' + $c)
        }
    }
    return $out.ToString()
}

$Invariant = [Globalization.CultureInfo]::InvariantCulture
$Repo = Split-Path -Parent $PSScriptRoot
$CratesDir = Join-Path $Repo 'crates'
$SourceDir = Join-Path (Join-Path $CratesDir $Crate) 'src'

if (-not (Test-Path -LiteralPath $SourceDir -PathType Container)) {
    $known = @(Get-ChildItem -LiteralPath $CratesDir -Directory | ForEach-Object { $_.Name }) -join ', '
    Stop-Coverage "there is no crate '$Crate' (no crates\$Crate\src). The crates are: $known"
}

# The coverage flag is handed to cargo with --config, so cargo adds it to the
# rustflags of its configuration files (the linker settings of this checkout
# and of the user). RUSTFLAGS would replace all of those - and cargo ignores
# configured rustflags when it is set, so the flag would be lost.
if ($env:RUSTFLAGS -or $env:CARGO_ENCODED_RUSTFLAGS) {
    Stop-Coverage 'RUSTFLAGS (or CARGO_ENCODED_RUSTFLAGS) is set. Clear it for this run: with it cargo ignores the coverage flag this script passes.'
}

if (-not (Get-Command rustc -ErrorAction SilentlyContinue) -or -not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Stop-Coverage 'rustc and cargo are not on the PATH. Run openstation.cmd once (it installs Rust), or open a new terminal after installing rustup.'
}

# llvm-profdata and llvm-cov sit beside the compiler, in the folder of the
# toolchain's own (host) system.
$Sysroot = (& rustc --print sysroot | Select-Object -First 1)
$HostLine = (& rustc -vV | Where-Object { $_ -like 'host:*' } | Select-Object -First 1)
if (-not $Sysroot -or -not $HostLine) {
    Stop-Coverage 'rustc did not say where its toolchain is (rustc --print sysroot, rustc -vV).'
}
$HostTriple = ($HostLine -replace '^host:\s*', '').Trim()
$ToolsDir = Join-Path $Sysroot (Join-Path 'lib\rustlib' (Join-Path $HostTriple 'bin'))
$ProfData = Join-Path $ToolsDir 'llvm-profdata.exe'
$LlvmCov = Join-Path $ToolsDir 'llvm-cov.exe'
if (-not (Test-Path -LiteralPath $ProfData) -or -not (Test-Path -LiteralPath $LlvmCov)) {
    Stop-Coverage "llvm-profdata.exe and llvm-cov.exe are not in $ToolsDir. Install them with:  rustup component add llvm-tools-preview"
}

if (-not $TargetDir) {
    if ($env:LOCALAPPDATA) {
        $TargetDir = Join-Path $env:LOCALAPPDATA 'openstation-target-cov'
    } else {
        $TargetDir = Join-Path $Repo 'target\coverage'
    }
}
$ProfileDir = Join-Path $TargetDir 'prof'
$Merged = Join-Path $TargetDir "$Crate.profdata"

$CargoArgs = @(
    'test', '-p', $Crate, '--target', $Target, '--tests',
    '--config', ('target.{0}.rustflags=[''-Cinstrument-coverage'']' -f $Target)
)
if ($Offline) { $CargoArgs += '--offline' }

$OldTargetDir = $env:CARGO_TARGET_DIR
$OldProfileFile = $env:LLVM_PROFILE_FILE
Push-Location -LiteralPath $Repo
try {
    New-Item -ItemType Directory -Force -Path $ProfileDir | Out-Null
    # Profiles of an earlier run of this crate would be merged into the number.
    Get-ChildItem -LiteralPath $ProfileDir -Filter "$Crate-*.profraw" | Remove-Item -Force
    if (Test-Path -LiteralPath $Merged) { Remove-Item -LiteralPath $Merged -Force }

    $env:CARGO_TARGET_DIR = $TargetDir
    # %p: the process, %m: the program. One file per test program and run.
    $env:LLVM_PROFILE_FILE = Join-Path $ProfileDir "$Crate-%p-%m.profraw"

    Write-Host "coverage: building and running the tests of $Crate with coverage (build folder: $TargetDir)"
    Invoke-Tool 'cargo' $CargoArgs
    if ($LASTEXITCODE -ne 0) {
        Stop-Coverage "the tests of $Crate did not pass (cargo exit code $LASTEXITCODE). Coverage is taken from a passing run only."
    }

    # The same command with --no-run lists the test programs it built.
    $Programs = @()
    foreach ($line in @(Invoke-Tool 'cargo' ($CargoArgs + @('--no-run', '--message-format=json')))) {
        if ($line -notlike '{*') { continue }
        try { $message = $line | ConvertFrom-Json } catch { continue }
        if ($message.reason -eq 'compiler-artifact' -and $message.profile.test -and $message.executable) {
            $Programs += [string]$message.executable
        }
    }
    if ($LASTEXITCODE -ne 0 -or $Programs.Count -eq 0) {
        Stop-Coverage "cargo did not list the test programs of $Crate (cargo test --no-run --message-format=json)."
    }

    $Profiles = @(Get-ChildItem -LiteralPath $ProfileDir -Filter "$Crate-*.profraw" | ForEach-Object { $_.FullName })
    if ($Profiles.Count -eq 0) {
        Stop-Coverage "the test run wrote no profile into $ProfileDir, so the build was not instrumented. Is a rustflags setting replacing the one this script passes?"
    }

    Invoke-Tool $ProfData (@('merge', '-sparse') + $Profiles + @('-o', $Merged))
    if ($LASTEXITCODE -ne 0) {
        Stop-Coverage "llvm-profdata could not merge the profiles (exit code $LASTEXITCODE)."
    }

    # llvm-cov takes the first program as it is and every further one behind
    # --object.
    $Objects = @($Programs[0])
    foreach ($program in @($Programs | Select-Object -Skip 1)) { $Objects += '--object'; $Objects += $program }

    # The number is added up from llvm-cov's JSON summary of every file (no
    # --ignore-filename-regex here), over the files whose full path is under
    # crates\<crate>\src of this checkout. A file is judged by where it
    # really is: a test-support file that a module under src takes in with
    # #[path = "../tests/..."] is named src\../tests/... in the coverage
    # data, and its full path is outside src, so it does not count (as
    # cargo-llvm-cov leaves out folders named tests).
    $SummaryText = (Invoke-Tool $LlvmCov (@('export', "--instr-profile=$Merged") + $Objects + @('--summary-only', '--format=text')) | Out-String)
    $ExportCode = $LASTEXITCODE
    $Files = @()
    try {
        $Summary = $SummaryText | ConvertFrom-Json
        $Files = @($Summary.data[0].files)
    } catch {
        $Files = @()
    }
    $Prefix = [IO.Path]::GetFullPath($SourceDir).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    $Count = 0
    $Covered = 0
    $Counted = 0
    # Files named through a '..' folder whose full path is outside src: the
    # table's name patterns below cannot see where such a name leads.
    $Outside = @()
    foreach ($file in $Files) {
        $name = [string]$file.filename
        $full = [IO.Path]::GetFullPath($name)
        if (-not $full.StartsWith($Prefix, [StringComparison]::OrdinalIgnoreCase)) {
            if ($name -match '(^|[\\/])\.\.([\\/]|$)') { $Outside += $name }
            continue
        }
        $Count += [long]$file.summary.lines.count
        $Covered += [long]$file.summary.lines.covered
        $Counted += 1
    }
    if ($ExportCode -ne 0 -or $Count -le 0) {
        Stop-Coverage "llvm-cov's summary names no source line under crates\$Crate\src (llvm-cov export --summary-only, exit code $ExportCode)."
    }

    # The table shows the same files. The test programs also hold the code
    # of the workspace crates it uses, of its tests, examples and benches,
    # of the standard library and of registry crates; the table leaves those
    # out by name (the pattern is a POSIX one: it cannot say "everything
    # but"). The parts that name folders of this checkout start with the
    # checkout's own path, so a folder called tests, benches or crates above
    # the checkout does not hide its files. The standard library's files are
    # named /rustc/<40-digit commit hash>/... The files found above outside
    # src under a '..' name are left out by their exact names.
    $RepoPattern = ConvertTo-PathPattern ([IO.Path]::GetFullPath($Repo).TrimEnd('\', '/'))
    $Others = @(Get-ChildItem -LiteralPath $CratesDir -Directory | Where-Object { $_.Name -ne $Crate } | ForEach-Object { ConvertTo-PathPattern $_.Name })
    $Skip = @(
        '\.cargo[\\/]registry[\\/]',
        '[\\/]rustc[\\/][0-9a-f]{40}[\\/]',
        ($RepoPattern + '[\\/]crates[\\/]' + (ConvertTo-PathPattern $Crate) + '[\\/](tests|examples|benches)[\\/]')
    )
    if ($Others.Count -gt 0) { $Skip += ($RepoPattern + '[\\/]crates[\\/](' + ($Others -join '|') + ')[\\/]') }
    foreach ($name in $Outside) { $Skip += ('^' + (ConvertTo-PathPattern $name) + '$') }
    $Ignore = '--ignore-filename-regex=(' + ($Skip -join '|') + ')'

    Invoke-Tool $LlvmCov (@('report', "--instr-profile=$Merged") + $Objects + @($Ignore, '--summary-only'))
    if ($LASTEXITCODE -ne 0) {
        Stop-Coverage "llvm-cov could not write its report (exit code $LASTEXITCODE)."
    }

    $Percent = 100.0 * $Covered / $Count
    Write-Output ('coverage: crate={0} lines={1}/{2} {3}% minimum={4}% files={5}' -f
        $Crate, $Covered, $Count,
        $Percent.ToString('0.00', $Invariant), $Minimum.ToString('0.##', $Invariant), $Counted)
    if ($Percent -lt $Minimum) {
        Write-Host ('coverage: BELOW THE MINIMUM - {0} of the lines of crates\{1}\src are run by its tests; the minimum is {2} %. The table above has the missed lines of each file.' -f
            ($Percent.ToString('0.00', $Invariant) + ' %'), $Crate, $Minimum.ToString('0.##', $Invariant))
        exit 1
    }
    exit 0
} finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $OldTargetDir
    $env:LLVM_PROFILE_FILE = $OldProfileFile
}

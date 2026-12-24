# OpenStation setup-and-run script for Windows (Windows PowerShell 5.1+ / pwsh).
#
#   openstation.cmd [command] [options] [-- extra arguments]
#   openstation.cmd help
#
# House rules for this file:
#   * ASCII only and no PowerShell 7 syntax: it has to run on the Windows
#     PowerShell 5.1 that ships with Windows.
#   * It never accepts a license for you. The Microsoft CRT / Windows SDK
#     libraries of the no-admin route are fetched only after you type "accept"
#     or pass --accept-microsoft-license.
#   * Everything it downloads is checksum-verified before it is run.
#   * External tools are started through Invoke-Quiet (output captured) or
#     Invoke-Live (inherits the console, exit code in $script:Rc), never with
#     `&`: that keeps exit codes exact, arguments quoted, and tool output out
#     of function return values.
#   * The Linux/macOS twin is openstation.sh; keep the two command sets equal.

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Continue'

# --- pinned facts -----------------------------------------------------------

# wgpu needs the MSVC target on Windows (docs/decisions.md, ADR-005). On
# Windows-on-ARM the same x64 program runs under emulation.
$Triple        = 'x86_64-pc-windows-msvc'
$AppPackage    = 'openstation-app'
$AppExeName    = 'openstation-app.exe'
$XwinVersion   = '0.10.0'
$XwinUrl       = "https://github.com/Jake-Shadle/xwin/releases/download/$XwinVersion/xwin-$XwinVersion-x86_64-pc-windows-msvc.tar.gz"
$XwinTarSha256 = '96e83665ef5c1406aabd0be603a8d08e67e604f36fda630b6807ee948a614e26'
$XwinExeSha256 = '1e611e167e4cd79478c523229e49f97dbeb0f5f9e2ae373cc360c5075a48690a'
$MsLicenseUrl  = 'https://go.microsoft.com/fwlink/?LinkId=2086102'
$RustupInitUrl = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
$VsWingetId    = 'Microsoft.VisualStudio.2022.BuildTools'
$VsOverride    = '--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
$KeyLibs       = @(
    'crt\lib\x86_64\msvcrt.lib',
    'crt\lib\x86_64\vcruntime.lib',
    'sdk\lib\um\x86_64\kernel32.lib',
    'sdk\lib\um\x86_64\user32.lib',
    'sdk\lib\ucrt\x86_64\ucrt.lib'
)

$Root = Split-Path -Parent $PSScriptRoot

# pwsh on Linux/macOS: the POSIX script is the implementation there.
$OnWindows = $true
if (Test-Path variable:IsWindows) { $OnWindows = [bool]$IsWindows }
if (-not $OnWindows) {
    & sh (Join-Path $Root 'openstation.sh') @args
    exit $LASTEXITCODE
}

$LocalApp  = $env:LOCALAPPDATA
$ToolsDir  = Join-Path $LocalApp 'openstation-tools'
$XwinDir   = Join-Path $LocalApp 'xwin'
$LldLink   = Join-Path $ToolsDir 'lld-link.exe'
$CargoHome = $env:CARGO_HOME
if (-not $CargoHome) { $CargoHome = Join-Path $env:USERPROFILE '.cargo' }

$script:Rc = 0
$script:ProbeError = ''
$script:DownloadError = ''

# --- command line -----------------------------------------------------------

$Opt = @{ Command = ''; Release = $false; Debug = $false; Vendor = $false; Yes = $false; DryRun = $false; Linker = ''; AcceptMs = $false; Help = $false; UsageError = '' }
$Extra = New-Object System.Collections.Generic.List[string]   # unrecognized arguments before "--"
$After = New-Object System.Collections.Generic.List[string]   # everything after "--"

$argv = @($args)
$argIndex = 0
if ($argv.Count -gt 0 -and -not ([string]$argv[0]).StartsWith('-')) {
    $Opt.Command = ([string]$argv[0]).ToLowerInvariant()
    $argIndex = 1
}
$afterDashes = $false
while ($argIndex -lt $argv.Count) {
    $arg = [string]$argv[$argIndex]
    $argIndex++
    if ($afterDashes) { $After.Add($arg) }
    elseif ($arg -ceq '--') { $afterDashes = $true }
    elseif ($arg -ceq '--release') { $Opt.Release = $true }
    elseif ($arg -ceq '--debug') { $Opt.Debug = $true }
    elseif ($arg -ceq '--offline-sources') { $Opt.Vendor = $true }
    elseif ($arg -ceq '--yes' -or $arg -ceq '-y') { $Opt.Yes = $true }
    elseif ($arg -ceq '--dry-run') { $Opt.DryRun = $true }
    elseif ($arg -ceq '--accept-microsoft-license') { $Opt.AcceptMs = $true }
    elseif ($arg -ceq '--help' -or $arg -ceq '-h') { $Opt.Help = $true }
    elseif ($arg -ceq '--linker') {
        if ($argIndex -lt $argv.Count) {
            $Opt.Linker = ([string]$argv[$argIndex]).ToLowerInvariant()
            $argIndex++
        }
        if ($Opt.Linker -ne 'vs' -and $Opt.Linker -ne 'xwin') { $Opt.UsageError = '--linker takes vs or xwin' }
    }
    else { $Extra.Add($arg) }
}

# --- small helpers ----------------------------------------------------------

function Write-Info([string]$Message) { Write-Host "[openstation] $Message" }
function Write-Warn([string]$Message) { Write-Host "[openstation] warning: $Message" -ForegroundColor Yellow }
function Write-Err([string]$Message) { Write-Host "[openstation] error: $Message" -ForegroundColor Red }
function Write-Row([string]$State, [string]$Name, [string]$Detail) {
    Write-Host ('  {0,-8} {1,-14} {2}' -f $State, $Name, $Detail)
}

function Stop-Script([string]$Message, [int]$Code = 1) {
    # Unwinds to the bottom of the file with the given exit code.
    if ($Message) { Write-Err $Message }
    if ($Code -eq 0) { $Code = 1 }
    $script:Rc = $Code
    throw 'OPENSTATION_STOP'
}

function Test-Interactive {
    try { return (-not [Console]::IsInputRedirected) } catch { return $false }
}

function Test-Confirmed([string]$Question) {
    if ($Opt.Yes) { return $true }
    if (-not (Test-Interactive)) {
        Write-Warn ('cannot ask "{0}" without a console; pass --yes to allow it.' -f $Question)
        return $false
    }
    $answer = Read-Host "[openstation] $Question [y/N]"
    return ("$answer" -match '^\s*(y|yes)\s*$')
}

function Get-ToolPath([string]$Name) {
    $found = @(Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue)
    if ($found.Count -eq 0) { return $null }
    return [string]$found[0].Path
}

function ConvertTo-NativeArg([string]$Value) {
    # Windows command-line quoting (the CommandLineToArgvW rules).
    if ($Value -ne '' -and $Value -notmatch '[\s"]') { return $Value }
    $escaped = $Value -replace '(\\*)"', '$1$1\"'
    $escaped = $escaped -replace '(\\+)$', '$1$1'
    return '"' + $escaped + '"'
}

function Join-NativeArgs([string[]]$ArgList) {
    $parts = @()
    foreach ($item in @($ArgList)) {
        if ($null -eq $item) { continue }
        $parts += (ConvertTo-NativeArg ([string]$item))
    }
    return ($parts -join ' ')
}

function New-StartInfo([string]$Exe, [string[]]$ArgList, [string]$WorkDir) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Exe
    $info.Arguments = Join-NativeArgs $ArgList
    $info.WorkingDirectory = $WorkDir
    $info.UseShellExecute = $false
    return $info
}

function Invoke-Quiet([string]$Exe, [string[]]$ArgList) {
    # Runs a tool from the repository root with its output captured.
    # Returns @{ Code; Out; Err }; Code is -1 when it could not be started.
    $result = @{ Code = -1; Out = ''; Err = '' }
    try {
        $info = New-StartInfo $Exe $ArgList $Root
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $info.CreateNoWindow = $true
        $proc = [System.Diagnostics.Process]::Start($info)
        $errTask = $proc.StandardError.ReadToEndAsync()
        $result.Out = $proc.StandardOutput.ReadToEnd()
        $proc.WaitForExit()
        $result.Err = $errTask.Result
        $result.Code = $proc.ExitCode
    } catch {
        $result.Err = $_.Exception.Message
    }
    return $result
}

function Invoke-Live([string]$Exe, [string[]]$ArgList, [string]$WorkDir) {
    # Runs a tool attached to this console; its exit code lands in $script:Rc.
    $script:Rc = 1
    try {
        $info = New-StartInfo $Exe $ArgList $WorkDir
        $proc = [System.Diagnostics.Process]::Start($info)
        $proc.WaitForExit()
        $script:Rc = $proc.ExitCode
    } catch {
        Write-Err ('could not start {0}: {1}' -f $Exe, $_.Exception.Message)
    }
}

function Invoke-Cargo([string[]]$CargoArgs) {
    $cargo = Get-ToolPath 'cargo'
    if (-not $cargo) { Stop-Script 'cargo was not found. Run: openstation.cmd setup' }
    Invoke-Live $cargo $CargoArgs $Root
}

function Write-TextFile([string]$Path, [string]$Text) {
    [IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

function New-TempDir([string]$Prefix) {
    $dir = Join-Path ([IO.Path]::GetTempPath()) ($Prefix + '-' + [Guid]::NewGuid().ToString('N'))
    [void](New-Item -ItemType Directory -Force -Path $dir)
    return $dir
}

function Save-Download([string]$Url, [string]$Destination) {
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    } catch { }
    $ProgressPreference = 'SilentlyContinue'
    try {
        Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -ErrorAction Stop
        return $true
    } catch {
        $script:DownloadError = $_.Exception.Message
        return $false
    }
}

function Test-Sha256([string]$Path, [string]$Expected) {
    try { $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $Path -ErrorAction Stop).Hash } catch { return $false }
    return ($actual -ieq $Expected.Trim())
}

function Add-CargoBinToPath {
    $bin = Join-Path $CargoHome 'bin'
    if ((Test-Path -LiteralPath $bin) -and (($env:PATH -split ';') -notcontains $bin)) { $env:PATH = "$bin;$env:PATH" }
}

function Set-TargetDirDefault {
    # Build output inside a synced folder is slow and fights the sync client,
    # so a checkout under OneDrive builds into %LOCALAPPDATA% unless
    # CARGO_TARGET_DIR says otherwise.
    if ($env:CARGO_TARGET_DIR) { return }
    foreach ($sync in @($env:OneDrive, $env:OneDriveCommercial, $env:OneDriveConsumer)) {
        if (-not $sync) { continue }
        $prefix = $sync.TrimEnd('\') + '\'
        if ($Root.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
            $env:CARGO_TARGET_DIR = Join-Path $LocalApp 'openstation-target'
            return
        }
    }
}

# --- facts about this machine (read-only) -----------------------------------

function Get-RustInfo {
    # @{ Host; Version; Sysroot; Verbose } of the toolchain rust-toolchain.toml
    # pins, or $null when it is not installed. Never installs anything
    # (RUSTUP_AUTO_INSTALL=0 is set for this process).
    $rustc = Get-ToolPath 'rustc'
    if (-not $rustc) { return $null }
    $verbose = Invoke-Quiet $rustc @('-vV')
    if ($verbose.Code -ne 0) { return $null }
    $rust = @{ Host = ''; Version = ''; Sysroot = ''; Verbose = (($verbose.Out -replace "`r", '').Trim()) }
    foreach ($line in ($rust.Verbose -split "`n")) {
        if ($line -match '^host:\s*(\S+)') { $rust.Host = $Matches[1] }
        if ($line -match '^release:\s*(\S+)') { $rust.Version = $Matches[1] }
    }
    $sysroot = Invoke-Quiet $rustc @('--print', 'sysroot')
    if ($sysroot.Code -eq 0) { $rust.Sysroot = $sysroot.Out.Trim() }
    return $rust
}

function Test-ToolchainReady {
    # cargo, rustfmt and clippy of the pinned toolchain all answer.
    $cargo = Get-ToolPath 'cargo'
    if (-not $cargo) { return $false }
    if ((Invoke-Quiet $cargo @('--version')).Code -ne 0) { return $false }
    if ((Invoke-Quiet $cargo @('fmt', '--version')).Code -ne 0) { return $false }
    if ((Invoke-Quiet $cargo @('clippy', '--version')).Code -ne 0) { return $false }
    return $true
}

function Test-TargetStdInstalled {
    # $true / $false, or $null when Rust was not installed through rustup.
    $rustup = Get-ToolPath 'rustup'
    if (-not $rustup) { return $null }
    $listed = Invoke-Quiet $rustup @('target', 'list', '--installed')
    if ($listed.Code -ne 0) { return $false }
    $names = @(($listed.Out -split "`r?`n") | ForEach-Object { $_.Trim() })
    return ($names -contains $Triple)
}

function Test-LinkProbe {
    # Builds a dependency-free hello-world for $Triple with the same cargo
    # configuration the real build uses: proves the standard library, the
    # linker and the system libraries in about a second, instead of finding out
    # at the end of a long first build.
    $script:ProbeError = ''
    $cargo = Get-ToolPath 'cargo'
    if (-not $cargo) { $script:ProbeError = 'cargo was not found'; return $false }
    $dir = New-TempDir 'openstation-probe'
    try {
        [void](New-Item -ItemType Directory -Force -Path (Join-Path $dir 'src'))
        Write-TextFile (Join-Path $dir 'Cargo.toml') "[package]`nname = `"openstation-link-probe`"`nversion = `"0.0.0`"`nedition = `"2021`"`n`n[workspace]`n"
        Write-TextFile (Join-Path $dir 'src\main.rs') "fn main() {`n    println!(`"ok`");`n}`n"
        $built = Invoke-Quiet $cargo @('build', '--quiet', '--offline', '--target', $Triple,
            '--manifest-path', (Join-Path $dir 'Cargo.toml'), '--target-dir', (Join-Path $dir 'target'))
        if ($built.Code -eq 0) { return $true }
        $firstError = @(($built.Err -split "`r?`n") | Where-Object { $_ -match '^error' })
        if ($firstError.Count -gt 0) { $script:ProbeError = $firstError[0].Trim() } else { $script:ProbeError = 'cargo build failed' }
        return $false
    } finally {
        Remove-Item -Recurse -Force -LiteralPath $dir -ErrorAction SilentlyContinue
    }
}

function Get-VsInstallPath {
    # Visual Studio / Build Tools with the C++ x64 tools, through vswhere.
    $programFiles = ${env:ProgramFiles(x86)}
    if (-not $programFiles) { $programFiles = $env:ProgramFiles }
    if (-not $programFiles) { return $null }
    $vswhere = Join-Path $programFiles 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) { return $null }
    $found = Invoke-Quiet $vswhere @('-latest', '-products', '*', '-requires',
        'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath')
    if ($found.Code -ne 0) { return $null }
    $lines = @(($found.Out -split "`r?`n") | Where-Object { $_.Trim() })
    if ($lines.Count -eq 0) { return $null }
    return $lines[0].Trim()
}

function Get-CargoConfigFiles {
    # The cargo configuration files that apply to a build in the repository:
    # .cargo/ in the checkout and its parents, then CARGO_HOME.
    $files = @()
    $dir = $Root
    while ($dir) {
        foreach ($name in @('config.toml', 'config')) {
            $candidate = Join-Path (Join-Path $dir '.cargo') $name
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { $files += $candidate }
        }
        $parent = Split-Path -Parent $dir
        if (-not $parent -or $parent -eq $dir) { break }
        $dir = $parent
    }
    foreach ($name in @('config.toml', 'config')) {
        $candidate = Join-Path $CargoHome $name
        if ((Test-Path -LiteralPath $candidate -PathType Leaf) -and ($files -notcontains $candidate)) { $files += $candidate }
    }
    return $files
}

function Get-ConfiguredLinker([string]$ConfigPath) {
    # Line-based scan (stock Windows has no TOML parser): the `linker` of the
    # [target.<triple>] table; '' when the table has none; $null without table.
    $found = $null
    $inTable = $false
    $header = '^\[target\.["'']?' + [regex]::Escape($Triple) + '["'']?\]'
    foreach ($line in [IO.File]::ReadAllLines($ConfigPath)) {
        $text = $line.Trim()
        if ($text.StartsWith('[')) {
            $inTable = (($text -replace '\s', '') -match $header)
            if ($inTable -and $null -eq $found) { $found = '' }
        } elseif ($inTable) {
            if ($text -match '^linker\s*=\s*"((?:[^"\\]|\\.)*)"') { $found = $Matches[1].Replace('\\', '\') }
            elseif ($text -match "^linker\s*=\s*'([^']*)'") { $found = $Matches[1] }
        }
    }
    return $found
}

function Get-LinkerNote {
    $envName = 'CARGO_TARGET_' + ($Triple.ToUpperInvariant() -replace '-', '_') + '_LINKER'
    $fromEnv = [Environment]::GetEnvironmentVariable($envName)
    if ($fromEnv) { return "$fromEnv (from the environment variable $envName)" }
    foreach ($config in (Get-CargoConfigFiles)) {
        $linker = Get-ConfiguredLinker $config
        if ($linker) { return "$linker (from $config)" }
    }
    $vs = Get-VsInstallPath
    if ($vs) { return "Visual Studio C++ tools at $vs" }
    return 'none configured'
}

function Get-TargetDir {
    $cargo = Get-ToolPath 'cargo'
    if (-not $cargo) { return $null }
    $meta = Invoke-Quiet $cargo @('metadata', '--format-version', '1', '--no-deps', '--locked')
    if ($meta.Code -ne 0) { return $null }
    try { return [string](($meta.Out | ConvertFrom-Json).target_directory) } catch { return $null }
}

function Get-ProfileName {
    if ($Opt.Release) { return 'release' }
    return 'debug'
}

function Get-AppExe {
    $targetDir = Get-TargetDir
    if (-not $targetDir) { return $null }
    return (Join-Path $targetDir (Join-Path $Triple (Join-Path (Get-ProfileName) $AppExeName)))
}

function Get-WorkDir {
    # The app saves stations and packages relative to its working folder; keep
    # that out of the source checkout.
    if ($env:OPENSTATION_WORKDIR) { return $env:OPENSTATION_WORKDIR }
    $documents = [Environment]::GetFolderPath('MyDocuments')
    if (-not $documents) { $documents = $env:USERPROFILE }
    return (Join-Path $documents 'OpenStation')
}

# A stamp in the build folder records the toolchain that passed the link
# probe, so everyday commands skip the probe until the toolchain changes.
function Get-ReadyStamp {
    $rust = Get-RustInfo
    if ($null -eq $rust) { return $null }
    return ($Triple + "`n" + $rust.Verbose)
}

function Test-ReadyStamp([string]$TargetDir) {
    $path = Join-Path $TargetDir '.openstation-ready'
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return $false }
    $now = Get-ReadyStamp
    if (-not $now) { return $false }
    return ((([IO.File]::ReadAllText($path)) -replace "`r", '').Trim() -eq $now)
}

function Save-ReadyStamp {
    $targetDir = Get-TargetDir
    $stamp = Get-ReadyStamp
    if (-not $targetDir -or -not $stamp) { return }
    try {
        [void](New-Item -ItemType Directory -Force -Path $targetDir -ErrorAction Stop)
        Write-TextFile (Join-Path $targetDir '.openstation-ready') $stamp
    } catch { }
}

# --- sources put back with older dates --------------------------------------
#
# Cargo decides what to compile again by file dates. A source file put back
# with a date OLDER than the last build (unzipped from an archive, restored
# from OneDrive or a backup, copied with its dates kept) looks unchanged, so
# the build keeps the old compiled code: it then fails on names the old code
# lacks, or runs the old code without a word. After every build attempt the
# launcher records a SHA-256 of every file under crates\ in the build
# folder, one record per profile. Before the next one, a file whose content
# differs from that record while its date is not newer than the record
# marks its package, and that package's compiled code is removed
# (cargo clean -p), so it is compiled from the files as they are now. The
# source files themselves are never changed.

function Get-SourceStampPath([string]$ProfileName) {
    $targetDir = Get-TargetDir
    if (-not $targetDir) { return $null }
    return (Join-Path $targetDir (Join-Path $Triple (Join-Path $ProfileName '.openstation-sources')))
}

function Get-SourceInventory {
    # Relative path -> @{ Hash; Ticks } for every file under crates\: the
    # sources, the embedded shader and the test data all live there.
    $inventory = @{}
    $crates = Join-Path $Root 'crates'
    if (-not (Test-Path -LiteralPath $crates -PathType Container)) { return $inventory }
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        foreach ($full in [IO.Directory]::GetFiles($crates, '*', [IO.SearchOption]::AllDirectories)) {
            try {
                $stream = [IO.File]::Open($full, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
                try { $hash = [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '') }
                finally { $stream.Dispose() }
                $rel = $full.Substring($Root.Length).TrimStart('\', '/')
                $inventory[$rel] = @{ Hash = $hash; Ticks = [IO.File]::GetLastWriteTimeUtc($full).Ticks }
            } catch { }
        }
    } finally { $sha.Dispose() }
    return $inventory
}

function Read-SourceStamp([string]$Path) {
    # @{ Ticks; Hashes } of the last build attempt, or $null when there is
    # no record (or it cannot be read).
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    try { $lines = [IO.File]::ReadAllLines($Path) } catch { return $null }
    if ($lines.Count -lt 2 -or $lines[0] -cne 'openstation-sources 1') { return $null }
    $ticks = [long]0
    if (-not [long]::TryParse($lines[1], [ref]$ticks)) { return $null }
    $hashes = @{}
    for ($i = 2; $i -lt $lines.Count; $i++) {
        $space = $lines[$i].IndexOf(' ')
        if ($space -gt 0) { $hashes[$lines[$i].Substring($space + 1)] = $lines[$i].Substring(0, $space) }
    }
    return @{ Ticks = $ticks; Hashes = $hashes }
}

function Find-RestoredSources([string]$ProfileName) {
    # @{ Restored (relative paths, sorted); Recorded ($true when an earlier
    # build left a record) }. Reads only.
    $inventory = Get-SourceInventory
    $stamp = Read-SourceStamp (Get-SourceStampPath $ProfileName)
    $restored = @()
    if ($null -ne $stamp) {
        foreach ($rel in @($inventory.Keys | Sort-Object)) {
            $item = $inventory[$rel]
            if ($item.Ticks -le $stamp.Ticks -and $stamp.Hashes[$rel] -cne $item.Hash) { $restored += $rel }
        }
    }
    return @{ Restored = $restored; Recorded = ($null -ne $stamp) }
}

function Get-WorkspacePackages {
    # @{ Name; Dir } of every workspace member, from cargo metadata.
    $cargo = Get-ToolPath 'cargo'
    if (-not $cargo) { return @() }
    $meta = Invoke-Quiet $cargo @('metadata', '--format-version', '1', '--no-deps', '--locked')
    if ($meta.Code -ne 0) { return @() }
    $list = @()
    try {
        foreach ($p in @(($meta.Out | ConvertFrom-Json).packages)) {
            $list += @{ Name = [string]$p.name; Dir = (Split-Path -Parent ([string]$p.manifest_path)) }
        }
    } catch { return @() }
    return $list
}

function Repair-RestoredSources([string]$ProfileName) {
    # Before a build: remove the compiled code of every package holding a
    # file put back with an older date. $true when the check ran and every
    # removal worked; $false tells the caller not to write a new record, so
    # the next run looks again. The build goes ahead either way.
    try { $found = Find-RestoredSources $ProfileName } catch {
        Write-Warn ('could not compare the sources with the last build: {0}' -f $_.Exception.Message)
        return $false
    }
    $count = @($found.Restored).Count
    if ($count -eq 0) { return $true }
    $packages = @(Get-WorkspacePackages)
    $names = @()
    foreach ($rel in @($found.Restored)) {
        $full = Join-Path $Root $rel
        $best = $null
        foreach ($p in $packages) {
            $prefix = $p.Dir.TrimEnd('\') + '\'
            if ($full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -and ($null -eq $best -or $p.Dir.Length -gt $best.Dir.Length)) { $best = $p }
        }
        if ($null -ne $best -and $names -notcontains $best.Name) { $names += $best.Name }
    }
    $shown = (@($found.Restored) | Select-Object -First 3) -join ', '
    if ($count -gt 3) { $shown += (', and {0} more' -f ($count - 3)) }
    Write-Warn ('{0} source file(s) changed since the last build but carry an older date ({1}), for example unzipped, restored from OneDrive or a backup, or copied with their dates. Cargo would keep the old compiled code, so it is compiled again for: {2}.' -f $count, $shown, ($names -join ', '))
    $cargo = Get-ToolPath 'cargo'
    $allRemoved = $true
    foreach ($name in $names) {
        $cleanArgs = @('clean', '--target', $Triple, '-p', $name)
        if ($ProfileName -eq 'release') { $cleanArgs += '--release' }
        $result = Invoke-Quiet $cargo $cleanArgs
        if ($result.Code -ne 0) {
            $allRemoved = $false
            Write-Warn ('could not remove the compiled code of {0} ({1}). If the build fails or the app acts like an older version, run: cargo clean' -f $name, "$($result.Err)".Trim())
        }
    }
    return $allRemoved
}

function Save-SourceStamp([string]$ProfileName, [long]$Ticks) {
    # After a build attempt, whether or not it succeeded: the files as they
    # are now, and when the attempt started. Code compiled in the attempt
    # came from them; code it did not reach is either still in step with
    # them or older than a file cargo will notice by date.
    $path = Get-SourceStampPath $ProfileName
    if (-not $path) { return }
    try {
        $inventory = Get-SourceInventory
        $text = New-Object System.Text.StringBuilder
        [void]$text.Append("openstation-sources 1`n").Append("$Ticks`n")
        foreach ($rel in @($inventory.Keys | Sort-Object)) {
            [void]$text.Append($inventory[$rel].Hash).Append(' ').Append($rel).Append("`n")
        }
        [void](New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) -ErrorAction Stop)
        Write-TextFile $path $text.ToString()
    } catch { }
}
# --- setup steps ------------------------------------------------------------

function Install-Rustup([string]$HostTriple) {
    $shown = "rustup-init.exe -y --default-host $HostTriple --profile minimal"
    if ($Opt.DryRun) {
        Write-Info "would download $RustupInitUrl, check its published SHA-256, and run: $shown"
        return
    }
    Write-Info 'Rust is not installed. rustup (https://rustup.rs) installs it for the current user; no administrator rights needed.'
    if (-not (Test-Confirmed 'Download and install Rust now?')) {
        Stop-Script 'Rust is required. Install it from https://rustup.rs and run setup again.'
    }
    $tmp = New-TempDir 'openstation-rustup'
    try {
        $exe = Join-Path $tmp 'rustup-init.exe'
        $sum = Join-Path $tmp 'rustup-init.exe.sha256'
        Write-Info 'downloading rustup-init.exe ...'
        if (-not (Save-Download $RustupInitUrl $exe)) { Stop-Script ('download failed: ' + $script:DownloadError) }
        if (-not (Save-Download ($RustupInitUrl + '.sha256') $sum)) { Stop-Script ('download failed: ' + $script:DownloadError) }
        # The checksum comes from the same server as the installer: it catches
        # a damaged download; HTTPS is what authenticates the source.
        $expected = ((([IO.File]::ReadAllText($sum)).Trim()) -split '\s+')[0]
        if (-not (Test-Sha256 $exe $expected)) { Stop-Script 'rustup-init.exe does not match its published SHA-256; not running it.' }
        Write-Info "running: $shown"
        Invoke-Live $exe @('-y', '--default-host', $HostTriple, '--profile', 'minimal') $Root
        if ($script:Rc -ne 0) { Stop-Script ('rustup-init failed (exit code {0}).' -f $script:Rc) }
    } finally {
        Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
    }
    Add-CargoBinToPath
}

function Initialize-Toolchain {
    # The toolchain rust-toolchain.toml pins (with clippy and rustfmt), plus
    # the standard library for $Triple.
    $rustup = Get-ToolPath 'rustup'
    if (-not (Test-ToolchainReady)) {
        if (-not $rustup) {
            Stop-Script 'cargo, clippy or rustfmt is missing and rustup is not installed; install Rust from https://rustup.rs.'
        }
        if ($Opt.DryRun) {
            Write-Info 'would run: rustup toolchain install   (the toolchain and components rust-toolchain.toml pins)'
        } else {
            Write-Info 'installing the Rust toolchain pinned by rust-toolchain.toml ...'
            Invoke-Live $rustup @('toolchain', 'install') $Root
            if (-not (Test-ToolchainReady)) {
                # rustup older than 1.28 wants the components named.
                Invoke-Live $rustup @('component', 'add', 'clippy', 'rustfmt') $Root
            }
            if (-not (Test-ToolchainReady)) {
                Stop-Script 'the pinned Rust toolchain (with clippy and rustfmt) could not be installed; see the rustup output above.'
            }
        }
    }
    $std = Test-TargetStdInstalled
    if ($std -eq $false) {
        if ($Opt.DryRun) {
            Write-Info "would run: rustup target add $Triple"
        } else {
            Write-Info "adding the Rust standard library for $Triple ..."
            Invoke-Live $rustup @('target', 'add', $Triple) $Root
            if ($script:Rc -ne 0) { Stop-Script "rustup target add $Triple failed." }
        }
    }
}

function Resolve-LinkerRoute {
    # 'vs', 'xwin', or '' (dry run without a choice).
    if ($Opt.Linker) { return $Opt.Linker }
    if (Get-VsInstallPath) { return 'vs' }
    Write-Host ''
    Write-Host "  Building for $Triple needs a linker plus Microsoft's C runtime and"
    Write-Host '  Windows SDK libraries. There are two ways to get them:'
    Write-Host ''
    Write-Host '    1  Visual Studio 2022 Build Tools (C++ workload), installed by winget.'
    Write-Host '       The standard route. Needs administrator approval and a'
    Write-Host '       multi-gigabyte download.'
    Write-Host '    2  No-admin kit: the linker that ships with Rust (rust-lld) plus the'
    Write-Host '       libraries, fetched by the open-source tool xwin into your user'
    Write-Host '       profile (about 620 MB). You must accept the Microsoft license it'
    Write-Host '       shows.'
    Write-Host ''
    if ($Opt.DryRun) {
        Write-Info 'would ask which route to use (or pass --linker vs / --linker xwin).'
        return ''
    }
    if (-not (Test-Interactive)) { Stop-Script 'choose a route with --linker vs or --linker xwin (there is no console to ask on).' }
    $answer = "$(Read-Host '[openstation] Choose 1 or 2 (anything else cancels)')".Trim()
    if ($answer -eq '1') { return 'vs' }
    if ($answer -eq '2') { return 'xwin' }
    Stop-Script 'setup cancelled; nothing was changed.'
}

function Install-VsBuildTools {
    $winget = Get-ToolPath 'winget'
    $wingetArgs = @('install', '--id', $VsWingetId, '--exact', '--source', 'winget', '--override', $VsOverride)
    $shown = 'winget ' + (Join-NativeArgs $wingetArgs)
    if ($Opt.DryRun) {
        Write-Info "would run: $shown"
        return
    }
    if (-not $winget) {
        Stop-Script ('winget is not available. Install "Build Tools for Visual Studio 2022" from ' +
            'https://visualstudio.microsoft.com/downloads/ with the "Desktop development with C++" workload and run setup again, ' +
            'or use the no-admin route: openstation.cmd setup --linker xwin')
    }
    Write-Info 'Visual Studio Build Tools is Microsoft software under its own license terms, which its installer presents.'
    Write-Info "this runs: $shown"
    if (-not (Test-Confirmed 'Install Visual Studio 2022 Build Tools with the C++ workload now?')) {
        Stop-Script 'setup cancelled; nothing was changed.'
    }
    Invoke-Live $winget $wingetArgs $Root
    if ($script:Rc -ne 0) {
        Stop-Script ('winget failed (exit code {0}). Fix that, or use the no-admin route: openstation.cmd setup --linker xwin' -f $script:Rc)
    }
}

function Test-XwinLibs {
    foreach ($lib in $KeyLibs) {
        if (-not (Test-Path -LiteralPath (Join-Path $XwinDir $lib) -PathType Leaf)) { return $false }
    }
    return $true
}

function ConvertTo-TomlString([string]$Value) {
    return '"' + $Value.Replace('\', '\\').Replace('"', '\"') + '"'
}

function Get-KitConfigText {
    $lines = @(
        '',
        '# OpenStation: MSVC target without Visual Studio - rust-lld as lld-link plus',
        '# the Microsoft CRT/SDK libraries fetched by `xwin splat` (OpenStation',
        '# docs/decisions.md, ADR-005). Added by scripts/openstation.ps1.',
        "[target.$Triple]",
        ('linker = ' + (ConvertTo-TomlString $LldLink)),
        'rustflags = [',
        ('  ' + (ConvertTo-TomlString ('-Lnative=' + (Join-Path $XwinDir 'crt\lib\x86_64'))) + ','),
        ('  ' + (ConvertTo-TomlString ('-Lnative=' + (Join-Path $XwinDir 'sdk\lib\um\x86_64'))) + ','),
        ('  ' + (ConvertTo-TomlString ('-Lnative=' + (Join-Path $XwinDir 'sdk\lib\ucrt\x86_64'))) + ','),
        ']',
        ''
    )
    return ($lines -join "`n")
}

function Get-KitConfigState {
    # Looks at every cargo configuration file that applies to the checkout:
    # 'ready'   one already points $Triple at our lld-link
    # 'absent'  none has a [target.<triple>] table: safe to append one
    # 'foreign' a table exists that this script did not write: leave it alone
    $state = 'absent'
    foreach ($path in (Get-CargoConfigFiles)) {
        $linker = Get-ConfiguredLinker $path
        if ($null -eq $linker) { continue }
        if ($linker -ieq $LldLink) { return 'ready' }
        $state = 'foreign'
    }
    return $state
}

function Add-KitConfig {
    $path = Join-Path $CargoHome 'config.toml'
    $legacy = Join-Path $CargoHome 'config'
    if (-not (Test-Path -LiteralPath $path -PathType Leaf) -and (Test-Path -LiteralPath $legacy -PathType Leaf)) { $path = $legacy }
    [void](New-Item -ItemType Directory -Force -Path $CargoHome)
    $text = Get-KitConfigText
    if (Test-Path -LiteralPath $path -PathType Leaf) {
        $backup = $path + '.openstation-backup-' + (Get-Date -Format 'yyyyMMdd-HHmmss')
        Copy-Item -LiteralPath $path -Destination $backup -Force
        Write-Info "cargo configuration backed up to $backup"
        $existing = [IO.File]::ReadAllText($path)
        if ($existing.Length -gt 0 -and -not $existing.EndsWith("`n")) { $text = "`n" + $text }
    }
    [IO.File]::AppendAllText($path, $text, (New-Object System.Text.UTF8Encoding($false)))
    Write-Info "added the [target.$Triple] linker table to $path"
}

function Confirm-MicrosoftLicense {
    Write-Host ''
    Write-Host "  The no-admin kit downloads Microsoft's C runtime and Windows SDK"
    Write-Host "  libraries with the open-source tool xwin $XwinVersion. They are Microsoft"
    Write-Host '  software, and xwin requires you to accept the Microsoft license at'
    Write-Host ''
    Write-Host "      $MsLicenseUrl"
    Write-Host ''
    Write-Host '  before it fetches them. OpenStation does not accept it for you.'
    Write-Host ''
    if ($Opt.AcceptMs) {
        Write-Info 'license accepted through --accept-microsoft-license.'
        return
    }
    if (-not (Test-Interactive)) {
        Stop-Script 'read the license, then rerun with --accept-microsoft-license (there is no console to ask on).'
    }
    $answer = "$(Read-Host '[openstation] Type "accept" to accept that license and continue (anything else cancels)')".Trim()
    if ($answer -ine 'accept') { Stop-Script 'license not accepted; nothing was downloaded.' }
}

function Get-XwinExe {
    # The pinned xwin release, reused when the copy on disk still matches.
    $exe = Join-Path $ToolsDir 'xwin.exe'
    if ((Test-Path -LiteralPath $exe -PathType Leaf) -and (Test-Sha256 $exe $XwinExeSha256)) { return $exe }
    # Windows' own bsdtar: a GNU tar earlier in PATH would read "C:" as a host.
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
    if (-not (Test-Path -LiteralPath $tar -PathType Leaf)) {
        Stop-Script 'tar.exe (part of Windows 10 1803 and later) is needed to unpack xwin.'
    }
    $tmp = New-TempDir 'openstation-xwin'
    try {
        $archive = Join-Path $tmp 'xwin.tar.gz'
        Write-Info "downloading xwin $XwinVersion ..."
        if (-not (Save-Download $XwinUrl $archive)) { Stop-Script ('download failed: ' + $script:DownloadError) }
        if (-not (Test-Sha256 $archive $XwinTarSha256)) { Stop-Script 'the xwin archive does not match the pinned SHA-256; not using it.' }
        $unpacked = Join-Path $tmp 'unpacked'
        [void](New-Item -ItemType Directory -Force -Path $unpacked)
        $untar = Invoke-Quiet $tar @('-xf', $archive, '-C', $unpacked)
        $inner = Join-Path $unpacked "xwin-$XwinVersion-x86_64-pc-windows-msvc\xwin.exe"
        if ($untar.Code -ne 0 -or -not (Test-Path -LiteralPath $inner -PathType Leaf)) { Stop-Script 'could not unpack the xwin archive.' }
        if (-not (Test-Sha256 $inner $XwinExeSha256)) { Stop-Script 'the unpacked xwin.exe does not match the pinned SHA-256; not using it.' }
        Copy-Item -LiteralPath $inner -Destination $exe -Force
    } finally {
        Remove-Item -Recurse -Force -LiteralPath $tmp -ErrorAction SilentlyContinue
    }
    return $exe
}

function Install-XwinKit {
    # The ADR-005 recipe: rust-lld as lld-link.exe, Microsoft CRT/SDK import
    # libraries from `xwin splat`, and a user-level cargo [target] table that
    # points the MSVC target at both. Everything lands in the user profile.
    if ($Opt.DryRun) {
        Write-Info "no-admin kit, after you accept the Microsoft license at $MsLicenseUrl :"
        Write-Info "  would download xwin $XwinVersion (SHA-256 pinned) from $XwinUrl"
        Write-Info "  would run: xwin --accept-license --cache-dir <tools>\xwin-cache splat --disable-symlinks --output $XwinDir"
        Write-Info "  would copy the toolchain's rust-lld.exe to $LldLink"
        Write-Info ("  would add a [target.$Triple] table to " + (Join-Path $CargoHome 'config.toml') + ' (backup kept)')
        return
    }
    $rust = Get-RustInfo
    if ($null -eq $rust) { Stop-Script 'the Rust toolchain is not installed yet.' }
    if (-not $rust.Host.EndsWith('-windows-gnu')) {
        Stop-Script ("the no-admin kit needs the GNU-hosted Rust toolchain, but this one is hosted on $($rust.Host): its build scripts " +
            'cannot link without Visual Studio. Either install the Build Tools (openstation.cmd setup --linker vs) or switch the ' +
            'default host (rustup set default-host x86_64-pc-windows-gnu, then rustup default stable) and run setup again.')
    }
    $rustLld = Join-Path $rust.Sysroot ('lib\rustlib\{0}\bin\rust-lld.exe' -f $rust.Host)
    if (-not (Test-Path -LiteralPath $rustLld -PathType Leaf)) { Stop-Script "rust-lld.exe was not found in the toolchain ($rustLld)." }
    $configState = Get-KitConfigState
    if ($configState -eq 'foreign') {
        Stop-Script ("your cargo configuration already has a [target.$Triple] table that this script did not write, so it is left " +
            "untouched. Remove that table, or merge these lines into it yourself:`n" + (Get-KitConfigText))
    }

    [void](New-Item -ItemType Directory -Force -Path $ToolsDir)
    if (Test-XwinLibs) {
        Write-Info "the Microsoft CRT/SDK libraries are already in $XwinDir"
    } else {
        Confirm-MicrosoftLicense
        $xwin = Get-XwinExe
        $cache = Join-Path $ToolsDir 'xwin-cache'
        Write-Info 'fetching and unpacking the libraries (about 620 MB on disk; this takes a few minutes) ...'
        Invoke-Live $xwin @('--accept-license', '--cache-dir', $cache, 'splat', '--disable-symlinks', '--output', $XwinDir) $ToolsDir
        $splatCode = $script:Rc
        Remove-Item -Recurse -Force -LiteralPath $cache -ErrorAction SilentlyContinue
        if (-not (Test-XwinLibs)) { Stop-Script "xwin did not produce the expected libraries in $XwinDir (exit code $splatCode)." }
        if ($splatCode -ne 0) {
            Write-Warn ("xwin ended with exit code $splatCode, but the libraries the linker needs are in place " +
                '(without symlink privileges it cannot create one header link, which linking does not use).')
        }
    }
    Copy-Item -LiteralPath $rustLld -Destination $LldLink -Force
    if ($configState -eq 'absent') { Add-KitConfig }
}

function Invoke-Setup {
    Add-CargoBinToPath
    $route = ''
    if (-not (Get-ToolPath 'cargo')) {
        # The linker route decides which Rust host toolchain to install: the
        # MSVC host needs Visual Studio, the GNU host is self-contained.
        $route = Resolve-LinkerRoute
        if ($route -eq 'vs' -and -not (Get-VsInstallPath)) { Install-VsBuildTools }
        $hostTriple = 'x86_64-pc-windows-gnu'
        if ($route -eq 'vs') { $hostTriple = 'x86_64-pc-windows-msvc' }
        Install-Rustup $hostTriple
        if ($Opt.DryRun) {
            Write-Info "would then install the pinned toolchain, add $Triple, and check it with a link probe."
            if ($route -eq 'xwin') { Install-XwinKit }
            Write-Info 'dry run: nothing was changed.'
            return
        }
    }
    Initialize-Toolchain
    if (Test-LinkProbe) {
        Write-Info "ready: a test program compiles and links for $Triple."
        if ($Opt.DryRun) { Write-Info 'dry run: everything is in place; setup would change nothing.' } else { Save-ReadyStamp }
        return
    }
    Write-Info "a test program does not link for $Triple yet ($($script:ProbeError))."
    if (-not $route) { $route = Resolve-LinkerRoute }
    if ($route -eq 'vs') { Install-VsBuildTools }
    elseif ($route -eq 'xwin') { Install-XwinKit }
    if ($Opt.DryRun) {
        Write-Info 'dry run: nothing was changed.'
        return
    }
    if (-not (Test-LinkProbe)) {
        Stop-Script "linking for $Triple still fails: $($script:ProbeError). Run: openstation.cmd doctor"
    }
    Write-Info "ready: a test program compiles and links for $Triple."
    Save-ReadyStamp
}

function Initialize-Ready {
    # Everyday commands: trust the stamp of the last passing link probe, and
    # fall back to the full setup when the toolchain is missing or changed.
    Add-CargoBinToPath
    if (Get-ToolPath 'cargo') {
        $targetDir = Get-TargetDir
        if ($targetDir -and (Test-ReadyStamp $targetDir)) { return }
    }
    Invoke-Setup
}

# --- commands ---------------------------------------------------------------

function Get-CargoPassthrough([string]$Default) {
    # Extra arguments for a cargo command: what was given before "--" (or the
    # default), then "--" and whatever followed it.
    $list = @()
    if ($Extra.Count -gt 0) { $list += $Extra.ToArray() } elseif ($Default) { $list += $Default }
    if ($After.Count -gt 0) { $list += '--'; $list += $After.ToArray() }
    return $list
}

function Invoke-BuildApp([string[]]$More, [bool]$Soft = $false) {
    # With $Soft a failed build returns its exit code (0 when it built)
    # instead of stopping the script.
    $profileName = Get-ProfileName
    $started = [DateTime]::UtcNow.Ticks
    $checked = Repair-RestoredSources $profileName
    $cargoArgs = @('build', '--locked', '--target', $Triple, '-p', $AppPackage)
    if ($Opt.Release) { $cargoArgs += '--release' }
    if ($More) { $cargoArgs += $More }
    Invoke-Cargo $cargoArgs
    $rc = $script:Rc
    if ($checked) { Save-SourceStamp $profileName $started }
    if ($Soft) { return $rc }
    if ($rc -ne 0) { Stop-Script 'the build failed (see the compiler output above).' $rc }
}

function Invoke-RunApp([string[]]$AppArgs) {
    $exe = Get-AppExe
    if (-not $exe -or -not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        Stop-Script ('the built program was not found ({0}).' -f $exe)
    }
    $workDir = Get-WorkDir
    try {
        [void](New-Item -ItemType Directory -Force -Path $workDir -ErrorAction Stop)
    } catch {
        Stop-Script ('cannot create the working folder {0}: {1}' -f $workDir, $_.Exception.Message)
    }
    Write-Info "starting OpenStation (stations and packages are saved under $workDir)"
    Invoke-Live $exe $AppArgs $workDir
}

function Invoke-Test {
    $profileName = Get-ProfileName
    $started = [DateTime]::UtcNow.Ticks
    $checked = Repair-RestoredSources $profileName
    $cargoArgs = @('test', '--locked', '--target', $Triple)
    if ($Opt.Release) { $cargoArgs += '--release' }
    $cargoArgs += @(Get-CargoPassthrough '--workspace')
    Invoke-Cargo $cargoArgs
    if ($checked) { Save-SourceStamp $profileName $started }
}

function Invoke-Check {
    # The Definition-of-Done gate. All three steps run even when one fails.
    $steps = @(
        @{ Name = 'format'; Args = @('fmt', '--all', '--check') },
        @{ Name = 'clippy'; Args = @('clippy', '--workspace', '--all-targets', '--locked', '--target', $Triple, '--', '-D', 'warnings') },
        @{ Name = 'tests'; Args = @('test', '--workspace', '--locked', '--target', $Triple) }
    )
    # The steps build in the debug profile, with or without --release.
    $started = [DateTime]::UtcNow.Ticks
    $checked = Repair-RestoredSources 'debug'
    $summary = @()
    $failed = 0
    foreach ($step in $steps) {
        Write-Info ('check: cargo ' + ($step.Args -join ' '))
        Invoke-Cargo $step.Args
        if ($script:Rc -eq 0) { $summary += ('  ok       ' + $step.Name) }
        else { $summary += ('  FAILED   ' + $step.Name + ' (exit code ' + $script:Rc + ')'); $failed++ }
    }
    if ($checked) { Save-SourceStamp 'debug' $started }
    Write-Info 'check summary:'
    foreach ($line in $summary) { Write-Host $line }
    if ($failed -gt 0) { $script:Rc = 1 } else { $script:Rc = 0 }
}

function Invoke-Smoke {
    Invoke-BuildApp @()
    Invoke-AutoPack
    $shot = Join-Path (Get-TargetDir) 'openstation-smoke.png'
    Remove-Item -LiteralPath $shot -Force -ErrorAction SilentlyContinue
    $appArgs = @('--smoke-shot', $shot) + $Extra.ToArray() + $After.ToArray()
    Invoke-RunApp $appArgs
    $code = $script:Rc
    $written = (Test-Path -LiteralPath $shot -PathType Leaf) -and ((Get-Item -LiteralPath $shot).Length -gt 0)
    if ($code -ne 0 -or -not $written) {
        Stop-Script ('smoke run failed (exit code {0}, screenshot written: {1}).' -f $code, $written) $code
    }
    Write-Info "smoke run passed; screenshot: $shot"
}

function Invoke-Perf {
    # The perf check of the 3D view: the app writes a generated torus of about
    # one million triangles to the temporary folder, imports it, turns the
    # view in every display mode with vsync off, prints the load time and the
    # frame intervals with the graphics adapter, and exits 1 when a figure
    # misses its budget. Run for the indexed and the unindexed model; both
    # always run. Timing needs a real window on a real GPU: this is not a CI step.
    Write-Info 'perf: if OpenStation is open from this build folder, close it first (the link step cannot replace a running program).'
    Invoke-BuildApp @()
    Invoke-AutoPack
    $failed = 0
    foreach ($kind in @('indexed', 'unindexed')) {
        $appArgs = @('--perf-check')
        if ($kind -eq 'unindexed') { $appArgs += '--unindexed' }
        $appArgs += $Extra.ToArray()
        $appArgs += $After.ToArray()
        Write-Info "perf: $kind model"
        Invoke-RunApp $appArgs
        if ($script:Rc -ne 0) {
            $failed++
            Write-Warn ('perf: the {0} model did not pass (exit code {1}).' -f $kind, $script:Rc)
        }
    }
    if ($failed -gt 0) {
        Write-Err ('perf: {0} of 2 runs did not pass (see the lines above).' -f $failed)
        $script:Rc = 1
    } else {
        Write-Info 'perf: both runs passed.'
        $script:Rc = 0
    }
}

# --- the transfer archive ---------------------------------------------------
#
# After every successful build of the app (and with `pack`), the checkout
# goes into dist\OpenStation-transfer.zip: the sources, launchers, docs and
# scripts, and the optimized Windows program when it has been built - one
# file to copy to another computer (Windows, Linux or macOS). Zip entries
# use forward slashes and the Unix scripts LF line ends, so the archive
# unpacks the same everywhere. Private samples, build output and other
# archives stay out. OPENSTATION_NO_PACK=1 skips the automatic packing.

function Get-PackFiles {
    # Paths relative to the checkout, forward slashes: what git tracks plus
    # new files it does not ignore; without git every file but build output,
    # private samples and archives.
    $list = @()
    $git = Get-ToolPath 'git'
    if ($git -and (Test-Path -LiteralPath (Join-Path $Root '.git'))) {
        $r = Invoke-Quiet $git @('-c', 'core.quotepath=off', 'ls-files', '--cached', '--others', '--exclude-standard')
        if ($r.Code -eq 0) {
            $list = @(($r.Out -split "`r?`n") | Where-Object { $_ })
        }
    }
    if ($list.Count -eq 0) {
        $base = $Root.TrimEnd('\') + '\'
        $list = @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force -ErrorAction SilentlyContinue |
            ForEach-Object { $_.FullName.Substring($base.Length).Replace('\', '/') })
    }
    return @($list | Where-Object {
        $_ -notmatch '(^|/)(\.git|target|dist|RobotStudioExampleFiles)/' -and
        $_ -notmatch '\.(zip|tar|gz|tgz|7z)$' -and
        (Test-Path -LiteralPath (Join-Path $Root $_) -PathType Leaf)
    })
}

function Get-WorkspaceVersion {
    $toml = Join-Path $Root 'Cargo.toml'
    try {
        foreach ($line in [IO.File]::ReadAllLines($toml)) {
            if ($line -match '^\s*version\s*=\s*"([^"]+)"') { return $Matches[1] }
        }
    } catch { }
    return 'unknown'
}

function Get-TransferNotes([string]$Commit, [bool]$WithExe, [bool]$WithVendor) {
    $version = Get-WorkspaceVersion
    $made = (Get-Date).ToString('yyyy-MM-dd HH:mm')
    $exeLine = '- No prebuilt program is in this archive (the optimized app had not been built from these sources): build it with openstation.cmd.'
    if ($WithExe) {
        $exeLine = '- Run it now: bin\windows-x64\openstation-app.exe (64-bit Windows 10/11; nothing to install - the C runtime is inside; a graphics driver with DirectX 12 or Vulkan).'
    }
    $vendorLine = '- The first build downloads the Rust libraries OpenStation uses (internet needed once).'
    if ($WithVendor) {
        $vendorLine = '- vendor/ holds every Rust library OpenStation uses: building needs no internet once Rust itself is installed.'
    }
    $lines = @(
        "# OpenStation $version - transfer archive",
        '',
        "Made $made from $Commit.",
        '',
        '## Windows (64-bit)',
        '',
        $exeLine,
        '- Build from the sources: double-click openstation.cmd (it sets up Rust, asking before every install, builds the optimized app and starts it).',
        '',
        '## Linux and macOS',
        '',
        '- In a terminal in this folder: sh openstation.sh (sets up Rust, builds the optimized app and starts it; sh openstation.sh help lists the commands).',
        $vendorLine,
        '',
        '## Inside',
        '',
        '- crates/ (the program), docs/ (USER_GUIDE.md first), e2e/, scripts/, Cargo.toml, Cargo.lock, rust-toolchain.toml, .cargo/config.toml, the launchers, README.md, CHANGELOG.md.',
        '- scripts/openstation_client.py drives a running OpenStation from Python (Edit > Preferences > Automation, or openstation-app --serve).',
        '- Not inside: private samples, build output, other archives.'
    )
    return (($lines -join "`n") + "`n")
}

function Add-ZipText($Zip, [string]$Name, [string]$Text) {
    $entry = $Zip.CreateEntry($Name, [System.IO.Compression.CompressionLevel]::Optimal)
    $stream = $entry.Open()
    try {
        $bytes = (New-Object System.Text.UTF8Encoding($false)).GetBytes($Text)
        $stream.Write($bytes, 0, $bytes.Length)
    } finally {
        $stream.Dispose()
    }
}

function Invoke-Pack([bool]$Quiet = $false, [bool]$WithVendor = $false, [bool]$NoProgram = $false) {
    # Returns nothing; a failure is a warning (the build itself succeeded).
    # $NoProgram leaves the optimized program out (pack's own build failed).
    try {
        Add-Type -AssemblyName System.IO.Compression
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $dist = Join-Path $Root 'dist'
        $zip = Join-Path $dist 'OpenStation-transfer.zip'
        $files = Get-PackFiles
        if ($files.Count -eq 0) { Write-Warn 'pack: no files found.'; return }
        # The optimized program, when built.
        $exe = $null
        $targetDir = $env:CARGO_TARGET_DIR
        if (-not $targetDir) { $targetDir = Get-TargetDir }
        if ($targetDir -and -not $NoProgram) {
            $candidate = Join-Path $targetDir (Join-Path $Triple (Join-Path 'release' $AppExeName))
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { $exe = $candidate }
        }
        # An optimized program older than the sources is another version
        # (a debug build, e.g. smoke, leaves it behind): it stays out.
        if ($exe) {
            $exeTime = (Get-Item -LiteralPath $exe).LastWriteTimeUtc
            foreach ($rel in $files) {
                $code = ($rel -like 'crates/*') -or ($rel -in @('Cargo.toml', 'Cargo.lock', '.cargo/config.toml'))
                if ($code -and (Get-Item -LiteralPath (Join-Path $Root $rel)).LastWriteTimeUtc -gt $exeTime) {
                    Write-Info 'pack: the optimized program is older than the sources, so it is left out (openstation.cmd or build --release makes it).'
                    $exe = $null
                    break
                }
            }
        }
        # Up to date: nothing newer than the archive.
        if ((-not $WithVendor) -and (-not $NoProgram) -and (Test-Path -LiteralPath $zip -PathType Leaf)) {
            $zipTime = (Get-Item -LiteralPath $zip).LastWriteTimeUtc
            $newer = $false
            foreach ($rel in $files) {
                if ((Get-Item -LiteralPath (Join-Path $Root $rel)).LastWriteTimeUtc -gt $zipTime) { $newer = $true; break }
            }
            if (-not $newer -and $exe -and (Get-Item -LiteralPath $exe).LastWriteTimeUtc -gt $zipTime) { $newer = $true }
            if (-not $newer) {
                if (-not $Quiet) { Write-Info "transfer archive up to date: $zip" }
                return
            }
        }
        $vendorDir = $null
        if ($WithVendor) {
            $cargo = Get-ToolPath 'cargo'
            if (-not $cargo) { Stop-Script 'cargo was not found. Run: openstation.cmd setup' }
            $vendorDir = New-TempDir 'openstation-vendor'
            Write-Info 'pack: copying every Rust library the build uses (cargo vendor)...'
            $v = Invoke-Quiet $cargo @('vendor', '--locked', $vendorDir)
            if ($v.Code -ne 0) { Write-Warn ('pack: cargo vendor failed: ' + $v.Err.Trim()); $vendorDir = $null }
        }
        $commit = 'a copy without git history'
        $git = Get-ToolPath 'git'
        if ($git) {
            $h = Invoke-Quiet $git @('rev-parse', '--short', 'HEAD')
            if ($h.Code -eq 0 -and $h.Out.Trim()) {
                $commit = 'commit ' + $h.Out.Trim()
                $d = Invoke-Quiet $git @('status', '--porcelain', '--untracked-files=no')
                if ($d.Code -eq 0 -and $d.Out.Trim()) { $commit += ' with uncommitted changes' }
            }
        }
        [void](New-Item -ItemType Directory -Force -Path $dist)
        $tmp = $zip + '.part'
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
        $fs = [IO.File]::Open($tmp, [IO.FileMode]::Create)
        $archive = New-Object System.IO.Compression.ZipArchive($fs, [System.IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($rel in $files) {
                $full = Join-Path $Root $rel
                $name = 'OpenStation/' + $rel
                if ($vendorDir -and $rel -eq '.cargo/config.toml') { continue }
                if ($rel -match '\.(sh|py)$') {
                    # Unix scripts: LF line ends whatever the checkout has.
                    Add-ZipText $archive $name ([IO.File]::ReadAllText($full).Replace("`r`n", "`n"))
                } else {
                    [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $full, $name, [System.IO.Compression.CompressionLevel]::Optimal)
                }
            }
            if ($exe) {
                [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $exe, 'OpenStation/bin/windows-x64/' + $AppExeName, [System.IO.Compression.CompressionLevel]::Optimal)
            }
            if ($vendorDir) {
                $vbase = $vendorDir.TrimEnd('\') + '\'
                foreach ($vf in Get-ChildItem -LiteralPath $vendorDir -Recurse -File -Force) {
                    $rel = $vf.FullName.Substring($vbase.Length).Replace('\', '/')
                    [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $vf.FullName, 'OpenStation/vendor/' + $rel, [System.IO.Compression.CompressionLevel]::Optimal)
                }
                $own = ''
                $ownPath = Join-Path $Root '.cargo\config.toml'
                if (Test-Path -LiteralPath $ownPath) { $own = [IO.File]::ReadAllText($ownPath).Replace("`r`n", "`n").TrimEnd() + "`n`n" }
                Add-ZipText $archive 'OpenStation/.cargo/config.toml' ($own + "# Every Rust library comes from vendor/ (openstation.cmd pack --offline-sources).`n[source.crates-io]`nreplace-with = `"vendored-sources`"`n`n[source.vendored-sources]`ndirectory = `"vendor`"`n")
            }
            Add-ZipText $archive 'OpenStation/TRANSFER.md' (Get-TransferNotes $commit ([bool]$exe) ([bool]$vendorDir))
        } finally {
            $archive.Dispose()
            $fs.Dispose()
        }
        Move-Item -LiteralPath $tmp -Destination $zip -Force
        if ($vendorDir) { Remove-Item -LiteralPath $vendorDir -Recurse -Force -ErrorAction SilentlyContinue }
        $mb = [Math]::Round((Get-Item -LiteralPath $zip).Length / 1MB, 1)
        $what = 'sources'
        if ($exe) { $what += ' + Windows program' }
        if ($vendorDir) { $what += ' + every Rust library' }
        Write-Info ("transfer archive: {0} ({1} MB, {2}; TRANSFER.md inside says how to run it)" -f $zip, $mb, $what)
    } catch {
        if ("$($_.Exception.Message)" -eq 'OPENSTATION_STOP') { throw }
        Write-Warn ('could not write the transfer archive: ' + $_.Exception.Message)
    }
}

function Invoke-AutoPack {
    if ($env:OPENSTATION_NO_PACK -eq '1') { return }
    Invoke-Pack $true $false
}

function Get-PackCommit {
    # The short commit id the packed program carries, or $null without git.
    $git = Get-ToolPath 'git'
    if (-not $git) { return $null }
    $h = Invoke-Quiet $git @('rev-parse', '--short', 'HEAD')
    if ($h.Code -eq 0 -and $h.Out.Trim()) { return $h.Out.Trim() }
    return $null
}

function Invoke-PackBuild {
    # pack builds the optimized app with its commit, so --version, About and
    # the diagnostics bundle of the packed program name it. Only pack sets
    # OPENSTATION_COMMIT: a value that changes with every commit would make
    # every everyday build compile the app again. The next everyday build
    # compiles the app crate once, because the value went away.
    # Returns $true when the program was built. When it was not (no cargo,
    # a checkout that does not compile, or the optimized program is running
    # and cannot be replaced), pack still writes the sources and leaves the
    # program out: it may be stale and names no commit.
    # Only the last value is returned: other output of the steps is dropped.
    $null = Add-CargoBinToPath
    if (-not (Get-ToolPath 'cargo')) {
        Write-Warn 'pack: cargo was not found, so the archive holds the sources only (openstation.cmd setup installs Rust).'
        return $false
    }
    $null = Initialize-Ready
    $Opt.Release = $true
    $commit = Get-PackCommit
    $before = $env:OPENSTATION_COMMIT
    if ($commit) {
        Write-Info "pack: building the optimized app for commit $commit"
        $env:OPENSTATION_COMMIT = $commit
    } else {
        Write-Info 'pack: building the optimized app (no git commit found to name in it)'
    }
    $rc = 1
    try {
        $out = @(Invoke-BuildApp @() $true)
        if ($out.Count -gt 0) { $rc = $out[$out.Count - 1] }
    } finally {
        $env:OPENSTATION_COMMIT = $before
    }
    if ($rc -ne 0) {
        Write-Warn 'pack: the build failed (see the compiler output above), so the archive holds the sources only. If OpenStation is running from the optimized build, close it and pack again.'
        return $false
    }
    return $true
}
function Invoke-Doctor {
    Add-CargoBinToPath
    $missing = 0
    Write-Info "doctor: Windows, target $Triple (this command changes nothing)"
    $arch = $env:PROCESSOR_ARCHITEW6432
    if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    if ($arch -eq 'ARM64') { Write-Row 'note' 'processor' 'ARM64: OpenStation is built as an x64 program and runs under emulation (untested)' }

    $rustup = Get-ToolPath 'rustup'
    if ($rustup) {
        $version = @(((Invoke-Quiet $rustup @('--version')).Out -split "`r?`n") | Where-Object { $_.Trim() })
        if ($version.Count -gt 0) { Write-Row 'ok' 'rustup' $version[0].Trim() } else { Write-Row 'ok' 'rustup' $rustup }
    } else {
        Write-Row 'note' 'rustup' 'not found (fine when Rust was installed another way)'
    }

    $rust = Get-RustInfo
    if ($rust) {
        Write-Row 'ok' 'rust' ("rustc {0}, host {1}" -f $rust.Version, $rust.Host)
    } else {
        Write-Row 'MISSING' 'rust' 'the toolchain rust-toolchain.toml pins is not installed'
        $missing++
    }

    if (Test-ToolchainReady) { Write-Row 'ok' 'components' 'cargo, clippy, rustfmt' }
    else { Write-Row 'MISSING' 'components' 'cargo, clippy or rustfmt does not run'; $missing++ }

    $std = Test-TargetStdInstalled
    if ($std -eq $true) { Write-Row 'ok' 'target std' $Triple }
    elseif ($std -eq $false) { Write-Row 'MISSING' 'target std' "$Triple (rustup target add $Triple)"; $missing++ }
    else { Write-Row 'note' 'target std' 'cannot tell without rustup; the link probe below decides' }

    if (Test-LinkProbe) { Write-Row 'ok' 'link probe' "a test program compiles and links for $Triple" }
    else { Write-Row 'MISSING' 'link probe' $script:ProbeError; $missing++ }

    Write-Row 'note' 'linker' (Get-LinkerNote)

    $targetDir = Get-TargetDir
    if ($targetDir) {
        Write-Row 'note' 'build output' $targetDir
        $exe = Get-AppExe
        if ($exe -and (Test-Path -LiteralPath $exe -PathType Leaf)) {
            Write-Row 'ok' 'app' ('{0} (built {1:yyyy-MM-dd HH:mm})' -f $exe, (Get-Item -LiteralPath $exe).LastWriteTime)
        } else {
            Write-Row 'note' 'app' 'not built yet (openstation.cmd build)'
        }
        $found = $null
        try { $found = Find-RestoredSources (Get-ProfileName) } catch { }
        $restoredCount = 0
        if ($null -ne $found) { $restoredCount = @($found.Restored).Count }
        if ($null -eq $found) {
            Write-Row 'note' 'sources' 'could not compare the sources with the last build'
        } elseif (-not $found.Recorded) {
            Write-Row 'note' 'sources' 'no record of an earlier build yet (the next build writes one)'
        } elseif ($restoredCount -eq 0) {
            Write-Row 'ok' 'sources' 'every changed file is newer than the last build'
        } else {
            Write-Row 'note' 'sources' ('{0} file(s) changed but carry an older date than the last build, e.g. {1}; the next build compiles their packages again' -f $restoredCount, @($found.Restored)[0])
        }
    }
    Write-Row 'note' 'work folder' (Get-WorkDir)

    if ($missing -gt 0) {
        Write-Info "$missing required item(s) missing. Run: openstation.cmd setup"
        $script:Rc = 1
    } else {
        Write-Info 'everything needed to build and run is in place.'
        $script:Rc = 0
    }
}

function Show-Help {
    $text = @'
OpenStation - setup and run

Usage:
  openstation.cmd [command] [options] [-- extra arguments]

Commands:
  (none)   set up whatever is missing, build (optimized), and start the app
  setup    install and verify the build prerequisites (asks before each install)
  run      build (optimized) and start the app (extra arguments go to the app)
  build    build the app                  (extra arguments go to cargo build)
  test     run the tests                  (extra arguments go to cargo test;
                                           without any: --workspace)
  check    the full gate: cargo fmt --check, clippy -D warnings, all tests
  smoke    start the app, save one screenshot, and exit
  perf     build (optimized), then time loading and turning a generated
           1M-triangle model, indexed and unindexed (extra arguments go to
           the app, e.g. -- --triangles 200000); needs a GPU, not run in CI
  doctor   report what is installed; changes nothing
  pack     build (optimized, with the git commit in --version and About) and put
           everything into dist\OpenStation-transfer.zip for another computer;
           if that build fails (close a running optimized OpenStation first),
           the sources only (also done, without a build, after every
           successful build of the app)
  help     this text

Options:
  --release                    optimized build for build/test/smoke (starting the app and perf are optimized already)
  --debug                      start the app (or perf) from the quick-to-compile, slow-to-run debug build
  --offline-sources            with pack: add every Rust library (about 470 MB) so the archive
                               builds without internet
  --yes, -y                    answer yes to install questions (never to a license)
  --dry-run                    with setup: show what would be done, change nothing
  --linker vs|xwin             which linker route setup uses when none works yet:
                               Visual Studio Build Tools, or the no-admin kit
  --accept-microsoft-license   accept the Microsoft license of the no-admin kit
  --help, -h                   this text

Environment:
  OPENSTATION_WORKDIR   folder the app starts in (default: Documents\OpenStation)
  OPENSTATION_NO_PACK   1: do not write the transfer archive after a build
  CARGO_TARGET_DIR      build output folder; when unset and the checkout is inside
                        OneDrive, %LOCALAPPDATA%\openstation-target is used

Notes:
  Every build compares the files under crates\ with what the last build of
  that profile saw. A file put back with an older date (unzipped, restored
  from OneDrive or a backup) gets its package compiled again; cargo alone
  would keep the old compiled code. doctor lists such files.

Examples:
  openstation.cmd
  openstation.cmd run -- --demo-sim 0.75
  openstation.cmd test -p kine
  openstation.cmd perf
  openstation.cmd setup --dry-run
'@
    Write-Host $text
}

function Invoke-Main {
    if ($Opt.Help -or $Opt.Command -eq 'help') {
        Show-Help
        return
    }
    if ($Opt.UsageError) {
        Write-Err $Opt.UsageError
        $script:Rc = 2
        return
    }
    $known = @('', 'start', 'setup', 'run', 'build', 'test', 'check', 'smoke', 'perf', 'doctor', 'pack')
    if ($known -notcontains $Opt.Command) {
        Write-Err ("unknown command '{0}'. Run: openstation.cmd help" -f $Opt.Command)
        $script:Rc = 2
        return
    }
    if ($Opt.DryRun -and $Opt.Command -ne 'setup') {
        Write-Err '--dry-run only applies to setup.'
        $script:Rc = 2
        return
    }

    # Starting the app builds it optimized (several times faster at work)
    # unless --debug asks for the quick-to-compile build; perf measures the
    # build users run, so it is optimized too; build, test, check and smoke
    # stay in the debug profile unless --release is given.
    $starts = @('', 'start', 'run', 'perf') -contains $Opt.Command
    if ($Opt.Debug) { $Opt.Release = $false } elseif ($starts) { $Opt.Release = $true }

    # Checks must not trigger a silent toolchain download; setup installs explicitly.
    $env:RUSTUP_AUTO_INSTALL = '0'
    Set-TargetDirDefault

    if ($Opt.Command -eq 'setup') { Invoke-Setup }
    elseif ($Opt.Command -eq 'doctor') { Invoke-Doctor }
    elseif ($Opt.Command -eq 'build') {
        Initialize-Ready
        Invoke-BuildApp @(Get-CargoPassthrough '')
        Write-Info ('built: ' + (Get-AppExe))
        Invoke-AutoPack
    }
    elseif ($Opt.Command -eq 'pack') { $built = ($true -eq @(Invoke-PackBuild)[-1]); Invoke-Pack $false $Opt.Vendor (-not $built) }
    elseif ($Opt.Command -eq 'test') { Initialize-Ready; Invoke-Test }
    elseif ($Opt.Command -eq 'check') { Initialize-Ready; Invoke-Check }
    elseif ($Opt.Command -eq 'smoke') { Initialize-Ready; Invoke-Smoke }
    elseif ($Opt.Command -eq 'perf') { Initialize-Ready; Invoke-Perf }
    else {
        # '', start, run
        Initialize-Ready
        if ($Opt.Release) { Write-Info 'building the optimized app (the first build takes a few minutes, later ones are quick)' }
        Invoke-BuildApp @()
        Invoke-AutoPack
        Invoke-RunApp ($Extra.ToArray() + $After.ToArray())
    }
}

try {
    Invoke-Main
} catch {
    if ("$($_.Exception.Message)" -ne 'OPENSTATION_STOP') {
        Write-Err ('unexpected failure: ' + $_.Exception.Message)
        if ($script:Rc -eq 0) { $script:Rc = 1 }
    }
}
exit $script:Rc

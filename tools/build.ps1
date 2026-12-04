#Requires -Version 5.1
<#
.SYNOPSIS
    Build Edgar from a fresh clone (bootstrap + cargo).

.DESCRIPTION
    Runs tools/bootstrap.ps1 first. That fetches the pinned Rune checkout and the
    crates pinned by app/Cargo.lock into `.deps/` inside the repository, so the
    build never needs a sibling folder. After the first run, builds are offline.

    The build uses app/target (already gitignored) and a TMP directory under
    `.deps/tmp`, because the MSVC linker needs a writable temporary directory.

.PARAMETER Test
    Run `cargo test --offline --locked` before building.

.PARAMETER DebugBuild
    Build the debug binary instead of the release binary.

.PARAMETER NoBootstrap
    Skip the dependency check. Only use this when `.deps/` is already prepared.

.EXAMPLE
    .\tools\build.ps1
    Build the release binary at app\target\release\edgar.exe.

.EXAMPLE
    .\tools\build.ps1 -Test
    Run the test suite, then build a release binary.
#>
[CmdletBinding()]
param(
    [switch]$Test,
    [switch]$DebugBuild,
    [switch]$NoBootstrap
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$DepsDir = Join-Path $RepoRoot ".deps"
$TmpDir = Join-Path $DepsDir "tmp"

function Find-Tool([string]$Name, [string]$Fallback) {
    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    if ($Fallback -and (Test-Path $Fallback)) { return $Fallback }
    return $null
}

$cargo = Find-Tool "cargo" (Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe")
if (-not $cargo) {
    throw "cargo was not found. Install Rust 1.99.1 with rustup: https://rustup.rs"
}

if (-not $NoBootstrap) {
    & (Join-Path $PSScriptRoot "bootstrap.ps1")
}

New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
foreach ($name in @("TMP", "TEMP", "TMPDIR")) {
    Set-Item -Path "env:$name" -Value $TmpDir
}

# Keep Cargo's home inside the clone: bootstrap and build must not depend on a
# writable %USERPROFILE%\.cargo.
$CargoHome = Join-Path $DepsDir "cargo-home"
New-Item -ItemType Directory -Force -Path $CargoHome | Out-Null
$env:CARGO_HOME = $CargoHome

# Remap local host/home/checkout/vendor paths so release binaries never embed
# personal filesystem paths. Use CARGO_ENCODED_RUSTFLAGS (0x1f separated) so
# paths containing spaces are preserved cleanly.
$RuneDir = Join-Path $DepsDir "rune"
$VendorDir = Join-Path $DepsDir "vendor"
$VendorUnnormDir = Join-Path (Join-Path $AppDir "..") ".deps\vendor"
$rustFlags = @()
if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $rustFlags += $env:CARGO_ENCODED_RUSTFLAGS.Split([char]0x1f) | Where-Object { $_ }
} elseif ($env:RUSTFLAGS) {
    $rustFlags += ($env:RUSTFLAGS.Trim() -split '\s+') | Where-Object { $_ }
}
Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue

$remapPairs = @()
if ($env:USERPROFILE) { $remapPairs += ,@($env:USERPROFILE, "~") }
$remapPairs += ,@($RepoRoot, ".")
$remapPairs += ,@($CargoHome, ".deps/cargo-home")
$remapPairs += ,@($RuneDir, ".deps/rune")
$remapPairs += ,@($VendorDir, ".deps/vendor")
$remapPairs += ,@($VendorUnnormDir, ".deps/vendor")
foreach ($pair in $remapPairs) {
    $from = $pair[0]
    $to = $pair[1]
    if (-not $from) { continue }
    $rustFlags += "--remap-path-prefix=$from=$to"
    $slashFrom = $from.Replace('\', '/')
    if ($slashFrom -ne $from) {
        $rustFlags += "--remap-path-prefix=$slashFrom=$to"
    }
}
$env:CARGO_ENCODED_RUSTFLAGS = ($rustFlags -join [char]0x1f)

# cargo writes progress and warnings to stderr. Redirect to files so a warning
# cannot become a terminating error under $ErrorActionPreference = 'Stop'.
function Invoke-Cargo([string]$Label, [string[]]$Arguments) {
    Write-Host "==> $Label" -ForegroundColor Cyan
    $outLog = Join-Path $DepsDir "cargo.out.log"
    $errLog = Join-Path $DepsDir "cargo.err.log"
    $process = Start-Process -FilePath $cargo -ArgumentList $Arguments `
        -WorkingDirectory $AppDir -NoNewWindow -PassThru `
        -RedirectStandardOutput $outLog -RedirectStandardError $errLog
    # Do not use -Wait: Windows PowerShell waits on redirected stream handles even
    # after cargo exits when MSVC's telemetry helper (vctip.exe) inherits them and
    # stays resident. Poll instead, then read the exit code.
    $null = $process.Handle
    while (-not $process.HasExited) { Start-Sleep -Milliseconds 100 }
    $exitCode = $process.ExitCode
    $process.Dispose()
    if ($exitCode -ne 0) {
        Write-Host "$Label failed (exit $exitCode)" -ForegroundColor Red
        Get-Content $outLog -ErrorAction SilentlyContinue | Select-Object -Last 20 | Write-Host
        Get-Content $errLog -ErrorAction SilentlyContinue | Select-Object -Last 30 | Write-Host
        throw "$Label failed (exit $exitCode)"
    }
    Get-Content $outLog -ErrorAction SilentlyContinue |
        Select-String -Pattern "^test result:" | ForEach-Object { Write-Host $_ }
}

if ($Test) {
    Invoke-Cargo "Testing" @("test", "--offline", "--locked")
}

if ($DebugBuild) {
    Invoke-Cargo "Building debug" @("build", "--offline", "--locked")
    $exe = Join-Path $AppDir "target\debug\edgar.exe"
} else {
    Invoke-Cargo "Building release" @("build", "--release", "--offline", "--locked")
    $exe = Join-Path $AppDir "target\release\edgar.exe"
}

if (-not (Test-Path $exe)) {
    throw "Build finished but the expected binary is missing: $exe"
}

Write-Host "Built $exe" -ForegroundColor Green

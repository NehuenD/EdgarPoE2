#Requires -Version 5.1
<#
.SYNOPSIS
    Fetch the exact Rune checkout and the crates pinned by app/Cargo.lock.

.DESCRIPTION
    Edgar depends on a pinned Rune commit (which carries its own patched `vendor/`
    crates) and on the crates.io graph pinned in `app/Cargo.lock`. This script puts
    both under `.deps/` inside this repository, so a plain clone is all a builder
    needs to fetch. It never writes outside the clone.

    The first run needs network access. Later runs reuse `.deps/` and are offline.

    Reproducibility:
      * Rune is checked out at a full commit hash, verified with `git rev-parse`.
      * `cargo vendor --locked` refuses to change `app/Cargo.lock`; every vendored
        crate carries Cargo's `.cargo-checksum.json`.
      * `.deps/bootstrap.json` records the Rune commit, Cargo.lock digest and the
        rustc/cargo versions used to fetch them.

.PARAMETER RuneUrl
    Git URL for Rune. Override only if you mirror it; the commit hash is fixed.

.PARAMETER Force
    Delete and re-fetch `.deps/rune` and `.deps/vendor`.

.PARAMETER AllowToolchainMismatch
    Do not stop when rustc is not the pinned 1.99.1.

.EXAMPLE
    pwsh -File tools/bootstrap.ps1
#>
[CmdletBinding()]
param(
    [string]$RuneUrl = "https://github.com/anomalyco/rune.git",
    [switch]$Force,
    [switch]$AllowToolchainMismatch
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$DepsDir = Join-Path $RepoRoot ".deps"
$RuneDir = Join-Path $DepsDir "rune"
$VendorDir = Join-Path $DepsDir "vendor"
$MarkerPath = Join-Path $DepsDir "bootstrap.json"
$VendorLog = Join-Path $DepsDir "cargo-vendor.log"
$VendorErrLog = Join-Path $DepsDir "cargo-vendor.err.log"

# Keep this in step with app/Cargo.toml, README.md and SOURCE.md.
$RuneCommit = "911058d72b96ae49664bee8b5afd9222012acd4e"
$RuneShort = "911058d7"
$RustVersion = "1.99.1"
$MarkerSchema = 1

function Write-Step([string]$Message) {
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Fail([string]$Message) {
    throw $Message
}

function Find-Tool([string]$Name, [string]$Fallback) {
    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    if ($Fallback -and (Test-Path $Fallback)) { return $Fallback }
    return $null
}

function Invoke-Git([string[]]$Arguments, [switch]$Quiet) {
    # Native stderr is an ErrorRecord in Windows PowerShell; keep it data while
    # still checking $LASTEXITCODE explicitly.
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & git @Arguments 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if (-not $Quiet) {
        $output | ForEach-Object { Write-Host $_ }
    }
    return [pscustomobject]@{ ExitCode = $code; Output = ($output | Out-String).Trim() }
}

# Hash the text content with LF line endings, so a CRLF checkout and a LF checkout
# of the same commit agree.
function Get-TextSha256([string]$Path) {
    $text = [System.IO.File]::ReadAllText($Path).Replace("`r`n", "`n")
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($text)
        $hash = $sha.ComputeHash($bytes)
        return ([System.BitConverter]::ToString($hash) -replace "-", "").ToLowerInvariant()
    } finally {
        $sha.Dispose()
    }
}

# ---------------------------------------------------------------------------
# Tools
# ---------------------------------------------------------------------------
$git = Find-Tool "git" $null
if (-not $git) {
    Fail "git was not found on PATH. Install Git for Windows: https://git-scm.com/download/win"
}

$cargo = Find-Tool "cargo" (Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe")
if (-not $cargo) {
    Fail "cargo was not found. Install Rust 1.99.1 with rustup: https://rustup.rs"
}

$rustc = Find-Tool "rustc" (Join-Path $env:USERPROFILE ".cargo\bin\rustc.exe")
if (-not $rustc) {
    Fail "rustc was not found. Install Rust 1.99.1 with rustup: https://rustup.rs"
}

$rustcVersion = (& $rustc --version 2>&1 | Out-String).Trim()
$cargoVersion = (& $cargo --version 2>&1 | Out-String).Trim()
Write-Step "Using $rustcVersion"
Write-Step "Using $cargoVersion"

if ($rustcVersion -notmatch [regex]::Escape($RustVersion)) {
    $message = "Rust $RustVersion is pinned by rust-toolchain.toml, but this shell used: $rustcVersion"
    if (-not $AllowToolchainMismatch) {
        Fail "$message`nRun from the repository root so rustup reads rust-toolchain.toml, or pass -AllowToolchainMismatch."
    }
    Write-Warning $message
}

# ---------------------------------------------------------------------------
# Pinned Rune checkout
# ---------------------------------------------------------------------------
New-Item -ItemType Directory -Force -Path $DepsDir | Out-Null

# Keep Cargo's download cache and locks inside the clone. Besides making the
# build self-contained, this avoids a read-only or per-user CARGO_HOME.
$CargoHome = Join-Path $DepsDir "cargo-home"
New-Item -ItemType Directory -Force -Path $CargoHome | Out-Null
$env:CARGO_HOME = $CargoHome

if ($Force -and (Test-Path $RuneDir)) {
    Write-Step "Removing .deps/rune"
    Remove-Item -Recurse -Force $RuneDir
}

if (-not (Test-Path $RuneDir)) {
    Write-Step "Fetching Rune $RuneShort from $RuneUrl"
    New-Item -ItemType Directory -Force -Path $RuneDir | Out-Null
    $init = Invoke-Git @("init", "--quiet", $RuneDir) -Quiet
    if ($init.ExitCode -ne 0) { Fail "git init failed: $($init.Output)" }
    $remote = Invoke-Git @("-C", $RuneDir, "remote", "add", "origin", $RuneUrl) -Quiet
    if ($remote.ExitCode -ne 0) { Fail "git remote add failed: $($remote.Output)" }

    # GitHub supports fetching a commit by hash; fall back to a full fetch if a
    # mirror does not, so the pinned hash is still the only accepted revision.
    $fetched = Invoke-Git @("-C", $RuneDir, "fetch", "--quiet", "--depth", "1", "origin", $RuneCommit) -Quiet
    if ($fetched.ExitCode -ne 0) {
        Write-Step "Fetch-by-commit refused; fetching full Rune history (larger, one time)"
        $fetched = Invoke-Git @("-C", $RuneDir, "fetch", "--quiet", "origin") -Quiet
    }
    if ($fetched.ExitCode -ne 0) {
        Fail "Could not fetch Rune $RuneCommit from $RuneUrl.`n$($fetched.Output)"
    }
    $checkout = Invoke-Git @("-C", $RuneDir, "-c", "advice.detachedHead=false", "checkout", "--quiet", "--detach", $RuneCommit) -Quiet
    if ($checkout.ExitCode -ne 0) { Fail "Could not check out Rune $RuneCommit.`n$($checkout.Output)" }
}

if (-not (Test-Path (Join-Path $RuneDir ".git"))) {
    Fail ".deps/rune exists but is not a git checkout. Re-run with -Force to replace it."
}

$status = Invoke-Git @("-C", $RuneDir, "status", "--porcelain") -Quiet
if ($status.ExitCode -ne 0) { Fail "Could not read the Rune checkout status: $($status.Output)" }
if ($status.Output -and -not $Force) {
    Fail ".deps/rune has local changes. Re-run with -Force to discard them and restore the pinned commit."
}
if ($Force -and $status.Output) {
    $reset = Invoke-Git @("-C", $RuneDir, "reset", "--quiet", "--hard", $RuneCommit) -Quiet
    if ($reset.ExitCode -ne 0) { Fail "Could not reset .deps/rune: $($reset.Output)" }
}

$head = Invoke-Git @("-C", $RuneDir, "rev-parse", "HEAD") -Quiet
if ($head.ExitCode -ne 0) { Fail "Could not read the Rune commit: $($head.Output)" }
if ($head.Output -ne $RuneCommit) {
    # A previous run may have left another revision; move it to the pin.
    Write-Step "Rune is at $($head.Output); checking out $RuneCommit"
    $checkout = Invoke-Git @("-C", $RuneDir, "-c", "advice.detachedHead=false", "checkout", "--quiet", "--detach", $RuneCommit) -Quiet
    if ($checkout.ExitCode -ne 0) { Fail "Could not check out Rune $RuneCommit.`n$($checkout.Output)" }
    $head = Invoke-Git @("-C", $RuneDir, "rev-parse", "HEAD") -Quiet
}
if ($head.Output -ne $RuneCommit) {
    Fail "Rune is at $($head.Output), expected $RuneCommit. Re-run with -Force."
}

$requiredRune = @(
    "crates/rune/Cargo.toml",
    "vendor/wgpu-hal",
    "vendor/naga",
    "vendor/winit",
    "vendor/sctk-adwaita",
    "vendor/parley_engine"
)
foreach ($relative in $requiredRune) {
    if (-not (Test-Path (Join-Path $RuneDir $relative))) {
        Fail "Rune $RuneShort is missing $relative. The checkout is incomplete; re-run with -Force."
    }
}
Write-Step "Rune $RuneShort verified at $RuneCommit"

# ---------------------------------------------------------------------------
# Vendored crates.io graph
# ---------------------------------------------------------------------------
$lockPath = Join-Path $AppDir "Cargo.lock"
$manifestPath = Join-Path $AppDir "Cargo.toml"
if (-not (Test-Path $lockPath)) { Fail "app/Cargo.lock is missing; it pins every third-party crate." }
$lockHash = Get-TextSha256 $lockPath

$needVendor = $true
if (-not $Force -and (Test-Path $VendorDir) -and (Test-Path $MarkerPath)) {
    try {
        $marker = Get-Content -Raw -Path $MarkerPath | ConvertFrom-Json
        if ($marker.schema -eq $MarkerSchema -and
            $marker.runeCommit -eq $RuneCommit -and
            $marker.cargoLockSha256 -eq $lockHash) {
            $needVendor = $false
        }
    } catch {
        $needVendor = $true
    }
}

if ($needVendor) {
    if (Test-Path $VendorDir) {
        # Guard the recursive delete to exactly this repo's .deps/vendor.
        $resolvedVendor = (Resolve-Path -Path $VendorDir).Path
        $expectedVendor = [System.IO.Path]::GetFullPath($VendorDir)
        if ($resolvedVendor -ne $expectedVendor) {
            Fail "Refusing to delete unexpected vendor path: $resolvedVendor"
        }
        Remove-Item -Recurse -Force $VendorDir
    }

    $vendorCwd = Join-Path ([System.IO.Path]::GetTempPath()) ("edgar-vendor-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $vendorCwd | Out-Null
    $previousOffline = $env:CARGO_NET_OFFLINE
    Push-Location $vendorCwd
    try {
        $env:CARGO_NET_OFFLINE = "false"
        Write-Step "Vendoring the crates pinned by app/Cargo.lock (one-time network use)"
        # Run from a neutral directory: cargo reads config from the current directory,
        # and app/.cargo/config.toml redirects crates.io to the vendor directory that
        # does not exist yet. Redirect streams to files: cargo reports progress on
        # stderr, which Windows PowerShell would otherwise turn into a terminating
        # error under $ErrorActionPreference = 'Stop'.
        $vendorArguments = @(
            "vendor", "--locked",
            "--manifest-path", "`"$manifestPath`"",
            "`"$VendorDir`""
        )
        $vendorProcess = Start-Process -FilePath $cargo -ArgumentList $vendorArguments `
            -WorkingDirectory $vendorCwd -NoNewWindow -PassThru `
            -RedirectStandardOutput $VendorLog -RedirectStandardError $VendorErrLog
        # Do not wait on redirected handles: a helper process that inherits them can
        # keep Windows PowerShell blocked after cargo has already exited.
        $null = $vendorProcess.Handle
        while (-not $vendorProcess.HasExited) { Start-Sleep -Milliseconds 100 }
        $vendorCode = $vendorProcess.ExitCode
        $vendorProcess.Dispose()
        if ($vendorCode -ne 0) {
            Get-Content $VendorLog -ErrorAction SilentlyContinue | Select-Object -Last 20 | Write-Host
            Get-Content $VendorErrLog -ErrorAction SilentlyContinue | Select-Object -Last 40 | Write-Host
            Fail "cargo vendor failed (exit $vendorCode). Full log: $VendorErrLog"
        }
    } finally {
        Pop-Location
        if ($null -eq $previousOffline) {
            Remove-Item Env:CARGO_NET_OFFLINE -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_NET_OFFLINE = $previousOffline
        }
        Remove-Item -Recurse -Force $vendorCwd -ErrorAction SilentlyContinue
    }

    $vendored = @(Get-ChildItem -Path $VendorDir -Directory -ErrorAction SilentlyContinue)
    if ($vendored.Count -lt 100) {
        Fail "cargo vendor produced only $($vendored.Count) packages; expected the full app/Cargo.lock graph."
    }

    $marker = [ordered]@{
        schema           = $MarkerSchema
        runeUrl          = $RuneUrl
        runeCommit       = $RuneCommit
        rustc            = $rustcVersion
        cargo            = $cargoVersion
        cargoLockSha256  = $lockHash
        vendoredPackages = $vendored.Count
        createdAt        = (Get-Date).ToUniversalTime().ToString("o")
    }
    $json = $marker | ConvertTo-Json
    [System.IO.File]::WriteAllText($MarkerPath, $json, (New-Object System.Text.UTF8Encoding($false)))
    Write-Step "Vendored $($vendored.Count) packages into .deps/vendor"
} else {
    Write-Step "Reusing .deps/vendor (matches Rune $RuneShort and app/Cargo.lock)"
}

Write-Step "Bootstrap complete. Next: pwsh -File tools/build.ps1"

#Requires -Version 5.1
<#
.SYNOPSIS
    Build a release binary and stage a copyable folder plus a zip.

.DESCRIPTION
    Refuses to package a working tree that is not exactly at the release tag
    `v<Cargo.toml version>` (unless -AllowUntagged is passed for a local build).
    The tag and commit are embedded in the binary and written to BUILD.txt so
    distributed binaries are reproducible and traceable to their exact release tag.

.PARAMETER NoZip
    Stage dist/Edgar/ but do not create the zip.

.PARAMETER AllowUntagged
    Package a local/dev build. BUILD.txt records the commit and marks it untagged
    or modified, so such a zip cannot be mistaken for a release.

.EXAMPLE
    .\tools\package.ps1
#>
[CmdletBinding()]
param(
    [switch]$NoZip,
    [switch]$AllowUntagged
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$DepsDir = Join-Path $RepoRoot ".deps"
$DistDir = Join-Path $RepoRoot "dist"
$StageDir = Join-Path $DistDir "Edgar"

function Find-Tool([string]$Name, [string]$Fallback) {
    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    if ($Fallback -and (Test-Path $Fallback)) { return $Fallback }
    return $null
}

function Invoke-GitText([string[]]$Arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & git @Arguments 2>&1
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    return [pscustomobject]@{ ExitCode = $code; Text = (($output | Out-String).Trim()) }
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

$git = Find-Tool "git" $null
$rustc = Find-Tool "rustc" (Join-Path $env:USERPROFILE ".cargo\bin\rustc.exe")
if (-not $rustc) { throw "rustc was not found. Install Rust 1.99.1 with rustup." }

$cargoToml = Join-Path $AppDir "Cargo.toml"
$version = [regex]::Match((Get-Content -Raw -Path $cargoToml), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "Could not read the package version from $cargoToml" }

$commit = $null
$tag = $null
$dirty = $false
if ($git -and (Test-Path (Join-Path $RepoRoot ".git"))) {
    $head = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "HEAD")
    if ($head.ExitCode -eq 0) { $commit = $head.Text }

    $described = Invoke-GitText @("-C", $RepoRoot, "describe", "--tags", "--exact-match", "HEAD")
    if ($described.ExitCode -eq 0 -and $described.Text) { $tag = $described.Text }

    $status = Invoke-GitText @("-C", $RepoRoot, "status", "--porcelain")
    $dirty = [bool]($status.ExitCode -eq 0 -and $status.Text)
}

# A release script can pass the identity in when the source archive has no .git.
if (-not $commit -and $env:EDGAR_GIT_COMMIT) { $commit = $env:EDGAR_GIT_COMMIT }
if (-not $tag -and $env:EDGAR_GIT_TAG) { $tag = $env:EDGAR_GIT_TAG }
if (-not $commit) { $commit = "unknown" }

$expectedTag = "v$version"
if (-not $AllowUntagged) {
    if (-not $tag -or $tag -eq "untagged") {
        throw "No release tag at HEAD. Release from a tagged commit:`n  git tag -a $expectedTag -m `"Edgar $version`"`n  git push origin $expectedTag`n  .\tools\release.ps1`nFor a local build, pass -AllowUntagged."
    }
    if ($tag -ne $expectedTag) {
        throw "HEAD is tagged '$tag', but app/Cargo.toml says version $version. Tag the version you are shipping: $expectedTag."
    }
    if ($dirty) {
        throw "The working tree has uncommitted changes. A distributed binary must come from the release tag. Commit or stash them first."
    }
    $tagCommit = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "$expectedTag^{commit}")
    if ($tagCommit.ExitCode -ne 0 -or $tagCommit.Text -ne $commit) {
        throw "Tag $expectedTag does not point at HEAD ($commit). A release tag must point at the exact source of the binary."
    }
    $tagType = Invoke-GitText @("-C", $RepoRoot, "cat-file", "-t", $expectedTag)
    if ($tagType.ExitCode -ne 0 -or $tagType.Text -ne "tag") {
        throw "Tag $expectedTag is lightweight. Use an annotated tag so the release metadata is part of the tag: git tag -a $expectedTag -m `"Edgar $version`""
    }
} elseif (-not $tag) {
    $tag = "untagged"
}

# A modified tree cannot claim the tag it happens to be checked out from, and an
# untagged commit must not keep a stale tag from `git describe`.
if ($AllowUntagged -and ($dirty -or $tag -ne $expectedTag)) { $tag = "untagged" }

$env:EDGAR_GIT_COMMIT = $commit
$env:EDGAR_GIT_TAG = $tag
$env:EDGAR_GIT_DIRTY = if ($dirty) { "1" } else { "0" }

Write-Host "==> Building Edgar $version ($tag, $commit)" -ForegroundColor Cyan
& (Join-Path $PSScriptRoot "build.ps1")

$exe = Join-Path $AppDir "target\release\edgar.exe"
if (-not (Test-Path $exe)) { throw "Release binary missing at $exe" }

# Stage. The folder also holds the user's own config, progress and imported guides once
# the app has run from it, so only the files this script owns are replaced: deleting the
# folder would throw away their settings and imports.
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
Copy-Item -Force $exe (Join-Path $StageDir "Edgar.exe")
Copy-Item -Force (Join-Path $PSScriptRoot "README.txt") (Join-Path $StageDir "README.txt")
Copy-Item -Force (Join-Path $RepoRoot "LICENSE") (Join-Path $StageDir "LICENSE")
Copy-Item -Force (Join-Path $RepoRoot "ASSETS.md") (Join-Path $StageDir "ASSETS.md")
if (Test-Path (Join-Path $RepoRoot "THIRD_PARTY_LICENSES")) {
    Copy-Item -Force (Join-Path $RepoRoot "THIRD_PARTY_LICENSES") (Join-Path $StageDir "THIRD_PARTY_LICENSES")
}
if (Test-Path (Join-Path $RepoRoot "SOURCE.md")) {
    Copy-Item -Force (Join-Path $RepoRoot "SOURCE.md") (Join-Path $StageDir "SOURCE.md")
}

$runeCommit = "911058d72b96ae49664bee8b5afd9222012acd4e"
$markerPath = Join-Path $DepsDir "bootstrap.json"
if (Test-Path $markerPath) {
    try {
        $marker = Get-Content -Raw -Path $markerPath | ConvertFrom-Json
        if ($marker.runeCommit) { $runeCommit = $marker.runeCommit }
    } catch {
        # The pinned fallback above is still correct.
    }
}

$lockHash = Get-TextSha256 (Join-Path $AppDir "Cargo.lock")
$rustcVersion = (& $rustc --version 2>&1 | Out-String).Trim()
$sourceRef = if ($tag -ne "untagged") { $tag } else { $commit }
$buildInfo = @(
    "Edgar $version",
    "Release tag: $tag",
    "Source commit: $commit",
    "Working tree: $(if ($dirty) { 'modified (not a release build)' } else { 'clean' })",
    "Source tree: https://github.com/NehuenD/EdgarPoE2/tree/$sourceRef",
    "Rune: https://github.com/anomalyco/rune/tree/$runeCommit",
    "Cargo.lock SHA-256: $lockHash",
    "Built with: $rustcVersion",
    "",
    "Build from source: README.md, Build from source section (tools/build.ps1).",
    "License: MIT; see LICENSE and THIRD_PARTY_LICENSES.",
    "Third-party assets and notices: see ASSETS.md."
)
$buildInfoPath = Join-Path $StageDir "BUILD.txt"
[System.IO.File]::WriteAllLines($buildInfoPath, $buildInfo, (New-Object System.Text.UTF8Encoding($false)))

$size = [math]::Round((Get-Item $exe).Length / 1MB, 1)
Write-Host "==> Staged $size MB in $StageDir" -ForegroundColor Green

if (-not $NoZip) {
    $zip = Join-Path $DistDir "Edgar-${version}.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $zip
    Write-Host "==> Wrote $zip" -ForegroundColor Green
}

Write-Host "Run it: `"$(Join-Path $StageDir 'Edgar.exe')`"" -ForegroundColor Green

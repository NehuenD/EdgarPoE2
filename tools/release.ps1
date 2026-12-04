#Requires -Version 5.1
<#
.SYNOPSIS
    Tag, verify, test, package and archive the tagged source for a release.

.DESCRIPTION
    A release is only valid when the tag `v<Cargo.toml version>` is an annotated
    tag pointing at the exact clean commit that produced the binary. This script
    enforces that, embeds the tag and commit in the binary, writes BUILD.txt into
    the zip, and creates `dist/Edgar-<version>-source.zip` from the same tag
    for reproducible source snapshots.

.PARAMETER SkipTests
    Skip the test run. The build still has to succeed.

.PARAMETER NoZip
    Skip the binary zip.

.PARAMETER CreateTag
    Create the annotated tag at HEAD if it does not exist yet. Never moves an
    existing tag.

.EXAMPLE
    .\tools\release.ps1
#>
[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$NoZip,
    [switch]$CreateTag
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
$AppDir = Join-Path $RepoRoot "app"
$DistDir = Join-Path $RepoRoot "dist"

function Find-Tool([string]$Name) {
    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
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

$git = Find-Tool "git"
if (-not $git) { throw "git was not found on PATH." }

$version = [regex]::Match((Get-Content -Raw -Path (Join-Path $AppDir "Cargo.toml")), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw "Could not read the package version from app/Cargo.toml" }
$tag = "v$version"

$head = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "HEAD")
if ($head.ExitCode -ne 0) { throw "This is not a git checkout; a release needs the tagged source tree." }
$commit = $head.Text

$status = Invoke-GitText @("-C", $RepoRoot, "status", "--porcelain")
if ($status.ExitCode -ne 0) { throw "Could not read git status." }
if ($status.Text) {
    throw "The working tree is not clean. Commit or stash changes before tagging:`n$($status.Text)"
}

$tagRef = "refs/tags/$tag"
$tagCheck = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "--verify", "--quiet", $tagRef)
if ($tagCheck.ExitCode -ne 0) {
    if (-not $CreateTag) {
        throw "Tag $tag does not exist. Create and push it first:`n  git tag -a $tag -m `"Edgar $version`"`n  git push origin $tag`nOr re-run with -CreateTag."
    }
    $created = Invoke-GitText @("-C", $RepoRoot, "tag", "-a", $tag, "-m", "Edgar $version")
    if ($created.ExitCode -ne 0) { throw "Could not create tag $tag`: $($created.Text)" }
    $tagCheck = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "--verify", "--quiet", $tagRef)
}

$tagType = Invoke-GitText @("-C", $RepoRoot, "cat-file", "-t", $tag)
if ($tagType.ExitCode -ne 0 -or $tagType.Text -ne "tag") {
    throw "Tag $tag is lightweight. A release tag must be annotated: git tag -a $tag -m `"Edgar $version`""
}

$tagCommit = Invoke-GitText @("-C", $RepoRoot, "rev-parse", "$tag^{commit}")
if ($tagCommit.ExitCode -ne 0 -or $tagCommit.Text -ne $commit) {
    throw "Tag $tag points at $($tagCommit.Text), but HEAD is $commit. Refusing to ship a binary whose tag is not its source."
}

$env:EDGAR_GIT_COMMIT = $commit
$env:EDGAR_GIT_TAG = $tag
$env:EDGAR_GIT_DIRTY = "0"

Write-Host "==> Release $tag at $commit" -ForegroundColor Cyan

if (-not $SkipTests) {
    & (Join-Path $PSScriptRoot "check.ps1")
}

& (Join-Path $PSScriptRoot "package.ps1") -NoZip:$NoZip

if (-not $NoZip) {
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    $sourceZip = Join-Path $DistDir "Edgar-${version}-source.zip"
    if (Test-Path $sourceZip) { Remove-Item -Force $sourceZip }

    $prefix = "Edgar-${version}/"
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & git -C $RepoRoot archive --format=zip --prefix=$prefix -o $sourceZip $tag
        $archiveCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($archiveCode -ne 0) { throw "git archive failed (exit $archiveCode)" }

    # Confirm the archive really contains the build entry points.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [System.IO.Compression.ZipFile]::OpenRead($sourceZip)
    try {
        $names = @($archive.Entries | ForEach-Object { $_.FullName })
    } finally {
        $archive.Dispose()
    }
    foreach ($required in @("README.md", "SOURCE.md", "rust-toolchain.toml", "app/Cargo.lock", "tools/bootstrap.ps1", "tools/build.ps1")) {
        if ($names -notcontains "$prefix$required") {
            throw "Source archive is missing $required. Refusing to publish it."
        }
    }
    Write-Host "==> Wrote $sourceZip (tagged source snapshot at $tag)" -ForegroundColor Green
}

$archiveLine = if ($NoZip) {
    "Source archive: not created (-NoZip); use the repository at the tag"
} else {
    "Source archive: Edgar-${version}-source.zip (from git archive $tag)"
}
$sourceNote = @(
    "Edgar ${version} - tagged release source manifest",
    "",
    "Release tag: $tag",
    "Source commit: $commit",
    $archiveLine,
    "Repository: https://github.com/NehuenD/EdgarPoE2/tree/$tag",
    "Rune: https://github.com/anomalyco/rune/tree/911058d72b96ae49664bee8b5afd9222012acd4e",
    "Crate graph: app/Cargo.lock, vendored by tools/bootstrap.ps1 using cargo vendor --locked",
    "",
    "Build instructions: README.md, Build from source."
)
$notePath = Join-Path $DistDir "Edgar-${version}-SOURCE.txt"
[System.IO.File]::WriteAllLines($notePath, $sourceNote, (New-Object System.Text.UTF8Encoding($false)))
Write-Host "==> Wrote $notePath" -ForegroundColor Green

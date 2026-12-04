#Requires -Version 5.1
<#
.SYNOPSIS
    Run the release gate: the test suite, then a release build.

.DESCRIPTION
    Prepares .deps/ if needed, runs cargo test and cargo build offline against the
    vendored crates, and stops at the first failure.

.EXAMPLE
    .\tools\check.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

& (Join-Path $PSScriptRoot "build.ps1") -Test

Write-Host "OK" -ForegroundColor Green

<#
.SYNOPSIS
    Build Edgar and (re)start it, optionally again on every source save.

.DESCRIPTION
    A save-triggered dev loop. It builds `app` with cargo, stops the running copy (the
    single-instance guard is a kernel mutex, so the old process has to go), and starts the
    new binary with its console hidden. The app keeps running when the watcher stops, and
    Ctrl+C never takes it down with the watcher.

    While Path of Exile 2 is the foreground window, a detected change is held back: the
    restart happens the moment you leave the game. Restarting the app activates its control
    window, and losing focus mid-fight is not a price a dev loop should charge. Pass
    -ForceRestart to restart immediately anyway.

    Watched inputs: app/src, app/assets, app/data, Cargo.toml, Cargo.lock, build.rs. The
    build is `cargo build --offline` because the pinned Rune checkout and vendored crates
    live in `.deps/` inside this repository.

.PARAMETER NoWatch
    Build and start once, then exit. Useful from a shortcut or another script.

.PARAMETER ForceRestart
    Restart on a change even while the game has focus.

.PARAMETER IntervalMs
    Poll interval for the file watcher. Default 700 ms.

.PARAMETER Cargo
    Path to cargo.exe. Defaults to `cargo` on PATH, then %USERPROFILE%\.cargo\bin\cargo.exe.

.EXAMPLE
    .\tools\dev.ps1
    Stop with Ctrl+C; the app stays up.

.EXAMPLE
    .\tools\dev.ps1 -NoWatch
    Build once and launch, no watcher.
#>
[CmdletBinding()]
param(
    [switch]$NoWatch,
    [switch]$ForceRestart,
    [int]$IntervalMs = 700,
    [string]$Cargo
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$app = Join-Path $root 'app'
$exe = Join-Path $app 'target\debug\edgar.exe'
$logDir = Join-Path $app '.dev'

if (-not (Test-Path (Join-Path $root '.deps\bootstrap.json'))) {
    & (Join-Path $PSScriptRoot 'bootstrap.ps1')
}

# Cargo home and TMP stay inside the clone. The MSVC linker needs a writable TMP.
$cargoHome = Join-Path $root '.deps\cargo-home'
$tmp = Join-Path $root '.deps\tmp'
New-Item -ItemType Directory -Force -Path $cargoHome | Out-Null
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$env:CARGO_HOME = $cargoHome
foreach ($name in @('TMP', 'TEMP', 'TMPDIR')) { Set-Item -Path "env:$name" -Value $tmp }

if (-not $Cargo) {
    $found = Get-Command cargo -ErrorAction SilentlyContinue
    if ($found) { $Cargo = $found.Source }
    else { $Cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
}
if (-not (Test-Path $Cargo)) { throw "cargo not found; pass -Cargo <path to cargo.exe>" }

# The game check needs the foreground window's class. Add-Type compiles in memory, so the
# machine's script-signing policy is irrelevant here.
if (-not ('Edgar.Win' -as [type])) {
    Add-Type -Namespace Edgar -Name Win -MemberDefinition @'
        [DllImport("user32.dll")]
        public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")]
        public static extern int GetClassName(IntPtr hWnd, System.Text.StringBuilder name, int count);
'@
}

function Write-Step([string]$text) {
    Write-Host ("[{0}] {1}" -f (Get-Date -Format 'HH:mm:ss'), $text)
}

function Get-AppProcesses {
    Get-CimInstance Win32_Process -Filter "Name='edgar.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -eq $exe }
}

function Stop-App {
    $running = @(Get-AppProcesses)
    if ($running.Count -eq 0) { return }
    $running | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    for ($i = 0; $i -lt 30; $i++) {
        if (-not (Get-AppProcesses)) { break }
        Start-Sleep -Milliseconds 100
    }
}

function Build-App {
    # Capture cargo to files rather than the console: a clean build prints one line, and a
    # failing one prints the error tail.
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
    $outLog = Join-Path $logDir 'build.out.log'
    $errLog = Join-Path $logDir 'build.err.log'
    # Do not pass `-Wait`: PowerShell 5.1 waits on redirected stream handles even after
    # cargo exits if MSVC's telemetry helper (`vctip.exe`) inherits them and stays resident.
    $proc = Start-Process -FilePath $Cargo -ArgumentList @('build', '--offline') `
        -WorkingDirectory $app -RedirectStandardOutput $outLog -RedirectStandardError $errLog `
        -NoNewWindow -PassThru
    $null = $proc.Handle
    while (-not $proc.HasExited) { Start-Sleep -Milliseconds 100 }
    if ($proc.ExitCode -ne 0) {
        $tail = Get-Content $errLog -Tail 40 -ErrorAction SilentlyContinue
        if (-not $tail) { $tail = Get-Content $outLog -Tail 40 -ErrorAction SilentlyContinue }
        Write-Host ($tail | Out-String)
        return $false
    }
    return $true
}

function Start-App {
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
    $out = Join-Path $logDir 'app.out.log'
    $err = Join-Path $logDir 'app.err.log'

    # Start through cmd so the app's own output lands in files instead of this console,
    # and through WMI so the app is a child of WmiPrvSE, not of this PowerShell: Ctrl+C on
    # the watcher must not take the app with it. ShowWindow=0 keeps the console-subsystem
    # binary's console hidden.
    $cmd = 'cmd.exe /c ""' + $exe + '" 1>"' + $out + '" 2>"' + $err + '""'
    $startup = New-CimInstance -ClassName Win32_ProcessStartup -Namespace root/cimv2 -ClientOnly `
        -Property @{ ShowWindow = [uint16]0 }
    $result = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{
        CommandLine               = $cmd
        CurrentDirectory          = $app
        ProcessStartupInformation = $startup
    }
    if ($result.ReturnValue -ne 0) {
        throw "Win32_Process.Create failed (return value $($result.ReturnValue))"
    }
    for ($i = 0; $i -lt 40; $i++) {
        $p = @(Get-AppProcesses)
        if ($p.Count -gt 0) {
            Write-Step ("app started (pid {0})" -f $p[0].ProcessId)
            return
        }
        Start-Sleep -Milliseconds 100
    }
    Write-Step "app did not appear; see $err"
}

function Test-GameFocused {
    $name = New-Object System.Text.StringBuilder 256
    [void][Edgar.Win]::GetClassName([Edgar.Win]::GetForegroundWindow(), $name, 256)
    return ($name.ToString() -like '*POEWindowClass*')
}

# Every build input, or one string that changes whenever any of them changes. mtime+length
# is enough to notice a save and cheap enough to poll while the app runs.
function Get-SourceItems {
    $paths = @(
        (Join-Path $app 'Cargo.toml'),
        (Join-Path $app 'Cargo.lock'),
        (Join-Path $app 'build.rs'),
        (Join-Path $app 'src'),
        (Join-Path $app 'assets'),
        (Join-Path $app 'data')
    )
    $items = @()
    foreach ($path in $paths) {
        if (-not (Test-Path $path)) { continue }
        if ((Get-Item $path).PSIsContainer) {
            $items += Get-ChildItem -Path $path -Recurse -File -ErrorAction SilentlyContinue
        } else {
            $items += Get-Item $path
        }
    }
    return $items
}

function Get-SourceSignature {
    $parts = Get-SourceItems |
        Where-Object { $_.FullName -notmatch '\\target\\|\\.dev\\' } |
        Sort-Object FullName |
        ForEach-Object { '{0}|{1}|{2}' -f $_.FullName, $_.LastWriteTimeUtc.Ticks, $_.Length }
    return ($parts -join "`n")
}

# The running binary already contains every source change?
function Test-AppCurrent {
    if (-not (Test-Path $exe)) { return $false }
    $exeTime = (Get-Item $exe).LastWriteTimeUtc
    $newest = Get-SourceItems |
        Where-Object { $_.FullName -notmatch '\\target\\|\\.dev\\' } |
        Measure-Object -Property LastWriteTimeUtc -Maximum
    if (-not $newest.Maximum) { return $true }
    return ($exeTime -ge $newest.Maximum)
}

try {
    $running = @(Get-AppProcesses)
    if ($running.Count -gt 0 -and (Test-AppCurrent)) {
        Write-Step ("app already running and current (pid {0}); not restarting" -f $running[0].ProcessId)
    } else {
        # A build takes seconds, and the app activates its window when it starts. If the
        # game has focus now, wait: starting ten seconds later while you are back in the
        # game is exactly the focus loss this loop exists to avoid.
        if (-not $ForceRestart -and (Test-GameFocused)) {
            Write-Step "game has focus; waiting to build until you leave it"
            while (Test-GameFocused) { Start-Sleep -Milliseconds 300 }
        }
        Write-Step "building"
        # Windows locks the running exe, so it has to go before cargo can replace it.
        Stop-App
        if (Build-App) {
            Start-App
        } else {
            Write-Step "build failed; nothing started"
            if ($NoWatch) { exit 1 }
        }
    }

    if ($NoWatch) { return }

    $signature = Get-SourceSignature
    Write-Step ("watching for changes every {0} ms - Ctrl+C stops the watcher, not the app" -f $IntervalMs)

    $pending = $false
    $waiting = $false
    while ($true) {
        Start-Sleep -Milliseconds $IntervalMs

        if (-not $pending -and (Get-SourceSignature) -ne $signature) {
            # A save often arrives in pieces; settle, then take the final state.
            Start-Sleep -Milliseconds 250
            $next = Get-SourceSignature
            if ($next -ne $signature) {
                $signature = $next
                $pending = $true
            }
        }
        if (-not $pending) { continue }

        if (-not $ForceRestart -and (Test-GameFocused)) {
            if (-not $waiting) {
                Write-Step "change saved; waiting for you to leave the game"
                $waiting = $true
            }
            continue
        }

        $pending = $false
        $waiting = $false
        Write-Step "change detected; restarting"
        # The running exe blocks cargo's link step, so stop first; a failed build then
        # brings the previous binary back rather than leaving the desktop without the app.
        Stop-App
        if (Build-App) {
            Write-Step "build ok"
        } else {
            Write-Step "build failed; starting the previous binary"
        }
        # The build takes seconds. If focus went back to the game meanwhile, starting the
        # app now would steal it mid-play: hold the launch until the game is left again.
        if (-not $ForceRestart -and (Test-GameFocused)) {
            Write-Step "built; waiting for you to leave the game before restarting"
            while (Test-GameFocused) { Start-Sleep -Milliseconds 300 }
        }
        if (Test-Path $exe) { Start-App }
        # Files touched during the build are already compiled; rebaseline so they do not
        # trigger a second rebuild.
        $signature = Get-SourceSignature
    }
} finally {
    Write-Step 'watcher stopped'
}

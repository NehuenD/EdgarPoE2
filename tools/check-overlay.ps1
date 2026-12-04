$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $repoRoot 'app\target\debug\edgar.exe'

Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class Win {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", EntryPoint="GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
"@

$proc = Start-Process -FilePath $exe -PassThru -RedirectStandardError "$env:TEMP\edgar-check-overlay.err"
Start-Sleep -Seconds 5
Write-Output "pid=$($proc.Id)  stderr:"
if (Test-Path "$env:TEMP\edgar-check-overlay.err") { Get-Content "$env:TEMP\edgar-check-overlay.err" | ForEach-Object { "  $_" } }
Write-Output ''

$rows = New-Object System.Collections.ArrayList
$cb = [Win+EnumProc]{
  param($h, $l)
  $pid2 = 0
  [void][Win]::GetWindowThreadProcessId($h, [ref]$pid2)
  if ($pid2 -eq $proc.Id -and [Win]::IsWindowVisible($h)) {
    $ex = [long]([Win]::GetWindowLongPtr($h, -20))
    $sb = New-Object System.Text.StringBuilder 256
    [void][Win]::GetWindowTextW($h, $sb, 256)
    $cn = New-Object System.Text.StringBuilder 256
    [void][Win]::GetClassNameW($h, $cn, 256)
    $r = New-Object Win+RECT
    [void][Win]::GetWindowRect($h, [ref]$r)
    [void]$rows.Add([pscustomobject]@{
      Handle  = ('0x{0:X}' -f $h.ToInt64())
      Class   = $cn.ToString()
      Title   = $sb.ToString()
      Size    = "$($r.Right - $r.Left)x$($r.Bottom - $r.Top) at ($($r.Left),$($r.Top))"
      ExStyle = ('0x{0:X8}' -f $ex)
      TOPMOST    = (($ex -band 0x8) -ne 0)
      TRANSPARENT= (($ex -band 0x20) -ne 0)
      LAYERED    = (($ex -band 0x80000) -ne 0)
      NOACTIVATE = (($ex -band 0x8000000) -ne 0)
      TOOLWINDOW = (($ex -band 0x80) -ne 0)
    })
  }
  return $true
}
[void][Win]::EnumWindows($cb, [IntPtr]::Zero)

$rows | Format-Table -AutoSize | Out-String -Width 200
Stop-Process -Id $proc.Id -Force
Write-Output "stopped pid=$($proc.Id)"

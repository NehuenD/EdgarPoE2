@echo off
setlocal
rem Double-clickable wrapper for tools\dev.ps1.
rem
rem The machine's execution policy is AllSigned, so an unsigned local script is refused.
rem Bypass is scoped to this process only: nothing about the machine changes.
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0dev.ps1" %*
if errorlevel 1 pause

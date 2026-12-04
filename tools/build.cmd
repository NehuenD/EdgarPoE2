@echo off
setlocal
rem Double-clickable wrapper for tools\build.ps1.
rem
rem Some machines use an AllSigned execution policy, which refuses an unsigned
rem local script. Bypass is scoped to this process only; nothing is changed on
rem the machine.
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1" %*
if errorlevel 1 pause

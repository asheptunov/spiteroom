@echo off
setlocal
REM Compatibility entry point; Task Scheduler is managed by reap-lanes-windows.ps1.
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0reap-lanes-windows.ps1" run

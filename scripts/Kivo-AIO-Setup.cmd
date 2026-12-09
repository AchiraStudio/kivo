@echo off
rem Double-click to set up Kivo + Antigravity CLI. Extra arguments are passed through (e.g. -DryRun).
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0kivo-aio.ps1" %*
echo.
pause

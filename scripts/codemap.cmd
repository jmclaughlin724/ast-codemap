@echo off
setlocal
if exist "%~dp0codemap-bin.exe" (
  "%~dp0codemap-bin.exe" %*
  exit /b %ERRORLEVEL%
)
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0codemap.ps1" %*
exit /b %ERRORLEVEL%

@echo off
rem OpenStation launcher for Windows. Double-click it to set up (first time)
rem and start the app, or run "openstation.cmd help" in a terminal.
rem The work is done by scripts\openstation.ps1; this file only starts it with
rem the Windows PowerShell that ships with Windows, for this one run.
setlocal
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\openstation.ps1" %*
set "OPENSTATION_RC=%ERRORLEVEL%"
rem Started without arguments (the double-click case): keep a failure readable.
if not "%OPENSTATION_RC%"=="0" if "%~1"=="" pause
exit /b %OPENSTATION_RC%

@echo off
setlocal DisableDelayedExpansion
if "%~1"=="" (
    echo Drop one original RSHCRBBB3_P trio member here to test Steel Armour.
    pause
    exit /b 1
)
set "TEMP=%~dp0.work\tmp"
set "TMP=%TEMP%"
"%~dp0Reader\bin\Release\net10.0\JbmArmour.exe" "%~f1" --steel
set "result=%ERRORLEVEL%"
pause
exit /b %result%

@echo off
setlocal DisableDelayedExpansion
if "%~1"=="" (
    echo Drop the TikoMods 1.0.0 ZIP or TikoOSRS_FighterTorso folder here.
    pause
    exit /b 1
)
if not "%~2"=="" (
    echo Drop one module at a time.
    pause
    exit /b 1
)
echo.
echo   Fighter Torso  /  1:1 replacement
echo   One input produces one complete ZIP. Only Fighter Torso is converted.
echo   Remove the installed original and previous conversions before installing.
echo   Never load the original and replacement together. Keep your source ZIP.
echo   This tool leaves your game files untouched.
echo.
set "TEMP=%~dp0.work\tmp"
set "TMP=%TEMP%"
set "TMPDIR=%TEMP%"
set "LOCALAPPDATA=%~dp0.work\app"
set "APPDATA=%LOCALAPPDATA%"
set "POWERSHELL_TELEMETRY_OPTOUT=1"
set "runner=pwsh.exe"
if exist "%~dp0.work\pwsh.txt" set /p "runner="<"%~dp0.work\pwsh.txt"
if not exist "%runner%" set "runner=pwsh.exe"
"%runner%" -NoLogo -NoProfile -File "%~dp0Pack-Fighter.ps1" -TrioMember "%~f1" -Mode Standalone
set "result=%ERRORLEVEL%"
pause
exit /b %result%

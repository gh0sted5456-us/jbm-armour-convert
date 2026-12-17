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
echo   Fighter Torso  /  private conversion
echo.
echo   1   Add-on       Keep the original installed. Adds a separate test item.
echo   2   Standalone   Replace the original. Keeps its item ID and recipe.
echo   3   Cancel
echo.
echo   JBM is optional for both. Your installed files will stay unchanged.
"%SystemRoot%\System32\choice.exe" /c 123 /n /m "Choose 1, 2 or 3  "
if errorlevel 4 exit /b 1
if errorlevel 3 exit /b 0
if not errorlevel 1 exit /b 1
if errorlevel 2 (set "mode=Standalone") else (set "mode=AddOn")
set "TEMP=%~dp0.work\tmp"
set "TMP=%TEMP%"
set "TMPDIR=%TEMP%"
set "LOCALAPPDATA=%~dp0.work\app"
set "APPDATA=%LOCALAPPDATA%"
set "POWERSHELL_TELEMETRY_OPTOUT=1"
set "runner=pwsh.exe"
if exist "%~dp0.work\pwsh.txt" set /p "runner="<"%~dp0.work\pwsh.txt"
if not exist "%runner%" set "runner=pwsh.exe"
"%runner%" -NoLogo -NoProfile -File "%~dp0Pack-Fighter.ps1" -TrioMember "%~f1" -Mode %mode%
set "result=%ERRORLEVEL%"
pause
exit /b %result%

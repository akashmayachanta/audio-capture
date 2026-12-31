@echo off
rem Installs the latest release build of AudCap (build it with build.ps1 first)
rem into C:\Drive\Software\Apps\audio-capture:
rem   1. stops every running AudCap (tray and window)
rem   2. deletes the old exe there and the obsolete build folders from before the
rem      x86_64-pc-windows-msvc target (repo target\, backend\recorder\target\release|debug)
rem   3. copies the new exe, removes the old transcriber\ link, starts the tray.
rem With "Start with Windows" on, the new tray points the sign-in entry at itself.
setlocal
set "REPO=%~dp0"
set "SRC=%REPO%backend\recorder\target\x86_64-pc-windows-msvc\release\audcap.exe"
set "DEST=C:\Drive\Software\Apps\audio-capture"

if not exist "%SRC%" (
    echo No release build at "%SRC%".
    echo Run build.ps1 first.
    pause
    exit /b 1
)

echo Stopping AudCap (an open recording is finalized as "recovered" on the next start)...
powershell -NoProfile -Command ^
  "$p = Get-Process audcap -ErrorAction SilentlyContinue; $p | Stop-Process -Force; $p | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue"

echo Deleting old files...
if exist "%DEST%\audcap.exe" del /F /Q "%DEST%\audcap.exe"
for %%D in ("%REPO%target" "%REPO%backend\recorder\target\release" "%REPO%backend\recorder\target\debug") do (
    if exist "%%~D" (
        rmdir /S /Q "%%~D"
        echo   removed %%~D
    )
)

if not exist "%DEST%" mkdir "%DEST%"
copy /Y "%SRC%" "%DEST%\audcap.exe" >nul
if errorlevel 1 (
    echo Copying to "%DEST%" failed.
    pause
    exit /b 1
)
echo Copied to %DEST%\audcap.exe

rem Older versions linked the Python transcriber here. Without /S this removes only the link.
rmdir "%DEST%\transcriber" 2>nul

start "" "%DEST%\audcap.exe"
echo Started AudCap from %DEST%.

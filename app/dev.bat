@echo off
setlocal EnableExtensions
set "APP_DIR=%~dp0"
for %%I in ("%APP_DIR%.") do set "APP_DIR=%%~fI"
set "EXE=%APP_DIR%\target\debug\anova.exe"
set "MODE=build-run"

:parse
if "%~1"=="" goto mode
if /I "%~1"=="--no-build" (
    set "MODE=run"
    shift
    goto parse
)
if /I "%~1"=="--build-only" (
    set "MODE=build"
    shift
    goto parse
)
if /I "%~1"=="--help" goto usage
if /I "%~1"=="-h" goto usage
echo Unknown option: %~1
goto usage_error

:mode
if /I "%MODE%"=="run" goto launch

echo COMMAND: app.bat build
call "%APP_DIR%\app.bat" build
if errorlevel 1 exit /b 1

if /I "%MODE%"=="build" goto built

:launch
if not exist "%EXE%" (
    echo Missing binary: %EXE%
    echo Run dev.bat without options to build it first.
    exit /b 1
)

echo Starting: %EXE%
start "" /D "%APP_DIR%" "%EXE%"
exit /b 0

:built
echo DEV_BUILD_RESULT: SUCCESS
echo EXE: %EXE%
exit /b 0

:usage
echo Usage: dev.bat [--no-build] [--build-only]
echo   (no options)  build the debug app (frontend + cargo) and start it
echo   --no-build    start the existing target\debug\anova.exe
echo   --build-only  build without opening a window
echo This is the local test build; the installer is not involved.
exit /b 0

:usage_error
exit /b 2

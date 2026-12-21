cd /d "%~dp0..\.."
@if errorlevel 1 exit /b 1
@echo off
setlocal EnableExtensions EnableDelayedExpansion
set "POC_DIR=%CD%\poc\libtorrent"
set "SCRIPT_DIR=%POC_DIR%\scripts"
set "ACTION=%~1"
if not defined ACTION goto :usage
if /I "%ACTION%"=="help" goto :usage

set "SCRIPT="
set "ARGNAME=-Mode"
set "ARGVALUE=%ACTION%"
set "NEEDVS=1"
if /I "%ACTION%"=="build" (set "SCRIPT=build-binding.ps1" & set "ARGVALUE=poc-locked-offline")
for %%M in (upstream poc poc-locked-offline t03 t04 t04-cancel-proof t05 t05-aggregate) do if /I "%ACTION%"=="%%M" set "SCRIPT=build-binding.ps1"
for %%M in (t07 t08 t09 t09-adaptive) do if /I "%ACTION%"=="%%M" set "SCRIPT=build-mvp-tests.ps1"
if /I "%ACTION%"=="bootstrap" (set "SCRIPT=prepare-deps.ps1" & set "ARGNAME=-Step" & set "NEEDVS=0")
if /I "%ACTION%"=="install" (set "SCRIPT=prepare-deps.ps1" & set "ARGNAME=-Step" & set "NEEDVS=0")
if /I "%ACTION%"=="clone" (set "SCRIPT=clone-rsbtd.ps1" & set "ARGNAME=" & set "NEEDVS=0")
if /I "%ACTION%"=="verify" (set "SCRIPT=verify-linkage.ps1" & set "ARGNAME=")
if /I "%ACTION%"=="audit" (set "SCRIPT=audit-t06.ps1" & set "ARGNAME=" & set "NEEDVS=0")
if /I "%ACTION%"=="env" (set "SCRIPT=check-env.ps1" & set "ARGNAME=" & set "NEEDVS=0")
if /I "%ACTION%"=="env-extra" (set "SCRIPT=check-extra.ps1" & set "ARGNAME=" & set "NEEDVS=0")
if not defined SCRIPT (
    echo Unknown action: %ACTION%
    echo Run poc.bat help for supported actions.
    exit /b 2
)
if not defined ARGNAME set "ARGVALUE="
if not exist "%SCRIPT_DIR%\%SCRIPT%" (
    echo Required script missing: %SCRIPT_DIR%\%SCRIPT%
    exit /b 1
)
if not exist "%POC_DIR%\logs\" (
    echo Required logs directory missing: %POC_DIR%\logs
    exit /b 1
)
set "RUN_ID=%~2"
if not defined RUN_ID set "RUN_ID=%RANDOM%-%RANDOM%"
for /f "delims=abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-" %%X in ("%RUN_ID%") do (
    echo Invalid run identifier. Use letters, digits, underscore or hyphen.
    exit /b 2
)
set "RUN_LOG=%POC_DIR%\logs\run-%ACTION%-%RUN_ID%.log"
if exist "%RUN_LOG%" (
    echo Refusing to overwrite existing log: %RUN_LOG%
    exit /b 1
)
call :run > "%RUN_LOG%" 2>&1
set "RUN_RC=%ERRORLEVEL%"
type "%RUN_LOG%"
echo LOG_PATH: %RUN_LOG%
exit /b %RUN_RC%

:run
if "%NEEDVS%"=="1" (
    set "TEMP=%POC_DIR%\deps\tmp"
    set "TMP=%POC_DIR%\deps\tmp"
    rem Locate Visual Studio (any edition/version) instead of assuming one
rem machine's install path: vswhere first, then a scan of the standard
rem install roots.
set "VS_INSTALL="
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
    for /f "usebackq tokens=*" %%I in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2^>nul`) do set "VS_INSTALL=%%I"
)
if not defined VS_INSTALL (
    for %%R in ("%ProgramFiles(x86)%" "%ProgramFiles%") do (
        for /d %%V in ("%%~R\Microsoft Visual Studio\*") do (
            for /d %%E in ("%%V\*") do (
                if exist "%%E\Common7\Tools\VsDevCmd.bat" set "VS_INSTALL=%%E"
            )
        )
    )
)
if not defined VS_INSTALL (
    echo Visual Studio with the C++ workload was not found.
    echo Install Visual Studio 2022 or newer ^(Build Tools or Community^) with the Desktop development with C++ workload, then retry.
    exit /b 1
)
echo VS_INSTALL: !VS_INSTALL!
call "!VS_INSTALL!\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64
    if errorlevel 1 exit /b 1
    echo VSCMD_ARG_TGT_ARCH=!VSCMD_ARG_TGT_ARCH!
    if /I not "!VSCMD_ARG_TGT_ARCH!"=="x64" exit /b 1
    where cl.exe
    if errorlevel 1 exit /b 1
)
echo COMMAND: powershell.exe -File "%SCRIPT_DIR%\%SCRIPT%" %ARGNAME% %ARGVALUE%
if defined ARGNAME (
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT_DIR%\%SCRIPT%" %ARGNAME% "%ARGVALUE%"
) else (
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT_DIR%\%SCRIPT%"
)
exit /b %ERRORLEVEL%

:usage
echo Usage: poc.bat ACTION [unique-run-id]
echo Build: build ^(locked and offline^), upstream, poc
echo Tests: t03, t04, t04-cancel-proof, t05, t05-aggregate, t07, t08, t09, t09-adaptive
echo Setup/diagnostics: bootstrap, install, clone, verify, audit, env, env-extra
echo Each run creates a new log under poc\libtorrent\logs and refuses to overwrite one.
exit /b 0

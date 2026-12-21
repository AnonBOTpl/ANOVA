@echo off
setlocal EnableExtensions EnableDelayedExpansion
set "APP_DIR=%~dp0"
for %%I in ("%APP_DIR%.") do set "APP_DIR=%%~fI"
for %%I in ("%APP_DIR%\..") do set "PROJECT_ROOT=%%~fI"
cd /d "%APP_DIR%"
if errorlevel 1 exit /b 1
set "SCRIPT_DIR=%APP_DIR%\scripts"
set "ACTION=%~1"
if not defined ACTION goto :usage
if /I "%ACTION%"=="help" goto :usage

set "VALID="
for %%M in (fetch web build release installer test test-core test-engine test-shell test-web test-public headless fmt clippy all) do if /I "%ACTION%"=="%%M" set "VALID=1"
if not defined VALID (
    echo Unknown action: %ACTION%
    echo Run app.bat help for supported actions.
    exit /b 2
)
if not exist "%APP_DIR%\logs\" mkdir "%APP_DIR%\logs"
if errorlevel 1 (
    echo Could not create log directory: %APP_DIR%\logs
    exit /b 1
)
if not exist "%SCRIPT_DIR%\build-engine.ps1" (
    echo Required script missing: %SCRIPT_DIR%\build-engine.ps1
    exit /b 1
)
set "MODE=%ACTION%"
set "RUN_ID=%~2"
if not defined RUN_ID set "RUN_ID=%RANDOM%-%RANDOM%"
for /f "delims=abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-\" %%X in ("%RUN_ID%") do (
    echo Invalid run identifier. Use letters, digits, underscore or hyphen.
    exit /b 2
)
set "RUN_LOG=%APP_DIR%\logs\run-%ACTION%-%RUN_ID%.log"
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
set "TEMP=%PROJECT_ROOT%\poc\libtorrent\deps\tmp"
set "TMP=%TEMP%"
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
echo VS_INSTALL: %VS_INSTALL%
call "%VS_INSTALL%\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64
if errorlevel 1 exit /b 1
echo VSCMD_ARG_TGT_ARCH=!VSCMD_ARG_TGT_ARCH!
if /I not "!VSCMD_ARG_TGT_ARCH!"=="x64" exit /b 1
where cl.exe
if errorlevel 1 exit /b 1
echo COMMAND: powershell.exe -File "%SCRIPT_DIR%\build-engine.ps1" -Mode !MODE!
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT_DIR%\build-engine.ps1" -Mode !MODE!
exit /b %ERRORLEVEL%

:usage
echo Usage: app.bat ACTION [unique-run-id]
echo Build and tests of the engine workspace (app\).
echo   fetch    one-time download of missing crates into the local deps\cargo-home
echo   web      build the Vue frontend into app\dist (needs app\node_modules)
echo   build    cargo build --workspace --locked --offline
echo   release  cargo build --release --workspace --locked --offline (optimised binary)
echo   installer  tauri build --bundles nsis (needs @tauri-apps/cli in node_modules)
echo   test     cargo test --workspace (engine, adapter and shell)
echo   test-core   cargo test -p anon-engine-core
echo   test-engine cargo test -p anon-engine-libtorrent (unit + integration)
echo   test-shell  cargo test -p anova (uses dist; builds only if missing)
echo   test-web    npm run build + npm run test:unit (no Rust)
echo   test-public  public-network probe; needs ANOVA_PUBLIC_TORRENT and consent
echo   headless headless integration test of anon-engine-libtorrent (stage 2, step 6)
echo For a local debug build and launch, use dev.bat (see dev.bat --help).
echo   fmt      cargo fmt (workspace packages only) -- --check
echo   clippy   cargo clippy --workspace --all-targets -- -D warnings
echo   all      build, unit tests and the headless test
echo Each run creates a new log under app\logs and refuses to overwrite one.
exit /b 0

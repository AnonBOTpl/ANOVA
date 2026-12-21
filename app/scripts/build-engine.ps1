param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('fetch', 'web', 'build', 'release', 'installer', 'test', 'test-core', 'test-engine', 'test-shell', 'test-web', 'test-public', 'headless', 'fmt', 'clippy', 'all')]
    [string]$Mode
)
$AppRoot = Split-Path -Parent $PSScriptRoot
$ProjectRoot = Split-Path -Parent $AppRoot
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
$deps = Join-Path $ProjectRoot 'poc\libtorrent\deps'
$vcpkg = Join-Path $deps 'vcpkg'
$prefix = Join-Path $vcpkg 'installed\x64-windows-static-md'
$libclang = Join-Path $deps 'libclang-18.1.1\libclang-18.1.1.data\platlib\clang\native'
$tmp = Join-Path $deps 'tmp'
# Locate Visual Studio (any edition/version) instead of assuming one
# machine's install path: vswhere first, then a scan of the standard
# install roots. The bundled CMake/Ninja come from that installation;
# tools already on PATH are the last resort.
function Get-VsInstallPath {
    $pf86 = ${env:ProgramFiles(x86)}
    if ($pf86) {
        $vswhere = Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
            $found = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null | Select-Object -First 1
            if ($found -and (Test-Path -LiteralPath $found -PathType Container)) { return $found }
        }
    }
    foreach ($root in @($pf86, $env:ProgramFiles)) {
        if (-not $root) { continue }
        $vsRoot = Join-Path $root 'Microsoft Visual Studio'
        if (-not (Test-Path -LiteralPath $vsRoot -PathType Container)) { continue }
        $candidates = Get-ChildItem -LiteralPath $vsRoot -Directory -ErrorAction SilentlyContinue |
            ForEach-Object { Get-ChildItem -LiteralPath $_.FullName -Directory -ErrorAction SilentlyContinue } |
            Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'Common7\Tools\VsDevCmd.bat') -PathType Leaf } |
            Sort-Object FullName -Descending
        if ($candidates) { return ($candidates | Select-Object -First 1).FullName }
    }
    return $null
}
$vsInstall = Get-VsInstallPath
if (-not $vsInstall) {
    throw 'Visual Studio with the C++ workload was not found. Install Visual Studio 2022 or newer (Build Tools or Community) with the Desktop development with C++ workload, then retry.'
}
$cmakeDir = Join-Path $vsInstall 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin'
$ninjaDir = Join-Path $vsInstall 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja'
if (-not (Test-Path -LiteralPath (Join-Path $cmakeDir 'cmake.exe') -PathType Leaf)) {
    $cmakeOnPath = Get-Command cmake.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmakeOnPath) { $cmakeDir = Split-Path -Parent $cmakeOnPath.Source }
}
if (-not (Test-Path -LiteralPath (Join-Path $ninjaDir 'ninja.exe') -PathType Leaf)) {
    $ninjaOnPath = Get-Command ninja.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($ninjaOnPath) { $ninjaDir = Split-Path -Parent $ninjaOnPath.Source }
}
Write-Output ('VS_INSTALL: {0}' -f $vsInstall)
$toolchain = Join-Path $ProjectRoot 'poc\libtorrent\scripts\msvc-static-md.cmake'
$coreCrate = Join-Path $AppRoot 'crates\anon-engine-core'
$adapterCrate = Join-Path $AppRoot 'crates\anon-engine-libtorrent'
foreach ($required in @($coreCrate, $adapterCrate, $deps, $prefix, $libclang, $tmp, $cmakeDir, $ninjaDir)) {
    if (-not (Test-Path -LiteralPath $required -PathType Container)) { throw ('Required directory missing: {0}' -f $required) }
}
if (-not (Test-Path -LiteralPath $toolchain -PathType Leaf)) { throw ('Required toolchain file missing: {0}' -f $toolchain) }
if (-not (Test-Path -LiteralPath (Join-Path $libclang 'libclang.dll') -PathType Leaf)) { throw 'libclang.dll is missing.' }
foreach ($rel in @('include\openssl\ssl.h', 'lib\libssl.lib', 'lib\libcrypto.lib', 'include\libtorrent\version.hpp')) {
    $requiredFile = Join-Path $prefix $rel
    if (-not (Test-Path -LiteralPath $requiredFile -PathType Leaf)) { throw ('Required local dependency missing: {0}' -f $requiredFile) }
}
$cargo = (Get-Command cargo.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$rustc = (Get-Command rustc.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
# Same process-local environment as the PoC, except for the target directory:
# app artifacts stay in app\target and never mix with the PoC build.
$env:CARGO_HOME = Join-Path $deps 'cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $AppRoot 'target'
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
$env:RUSTFLAGS = '-C target-feature=-crt-static'
# Incremental cache grew past 2 GB for this crate graph and only speeds up local
# rebuilds, so it is off: the folder is expected to stay small.
$env:CARGO_INCREMENTAL = '0'
$env:VCPKG_ROOT = $vcpkg
$env:VCPKG_TARGET_TRIPLET = 'x64-windows-static-md'
$env:CMAKE_TOOLCHAIN_FILE = $toolchain
$env:CMAKE_GENERATOR = 'Ninja'
$env:CTORRENT_LIBTORRENT_PREFIX = $prefix
$env:OPENSSL_ROOT_DIR = $prefix
$env:LIBCLANG_PATH = $libclang
$env:TEMP = $tmp
$env:TMP = $tmp
$env:PATH = $cmakeDir + ';' + $ninjaDir + ';' + $env:PATH
$env:GIT_TERMINAL_PROMPT = '0'
foreach ($d in @($env:CARGO_HOME, $env:CARGO_TARGET_DIR)) {
    if (-not (Test-Path -LiteralPath $d)) { New-Item -ItemType Directory -Path $d | Out-Null }
}
if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') { throw 'The MSVC developer environment is not targeting x64.' }
Write-Output ('MODE: {0}' -f $Mode)
Write-Output ('APP_ROOT: {0}' -f $AppRoot)
foreach ($name in @('CARGO_HOME', 'CARGO_TARGET_DIR', 'RUSTUP_TOOLCHAIN', 'RUSTFLAGS', 'CARGO_INCREMENTAL', 'VCPKG_ROOT', 'VCPKG_TARGET_TRIPLET', 'CMAKE_TOOLCHAIN_FILE', 'CMAKE_GENERATOR', 'CTORRENT_LIBTORRENT_PREFIX', 'OPENSSL_ROOT_DIR', 'LIBCLANG_PATH', 'TEMP', 'VSCMD_ARG_TGT_ARCH')) {
    Write-Output ('{0}: {1}' -f $name, [Environment]::GetEnvironmentVariable($name, 'Process'))
}
Write-Output 'COMMAND: rustc --version'
& $rustc --version
if ($LASTEXITCODE -ne 0) { throw ('rustc --version failed, exit {0}' -f $LASTEXITCODE) }
Write-Output 'COMMAND: cargo --version'
& $cargo --version
if ($LASTEXITCODE -ne 0) { throw ('cargo --version failed, exit {0}' -f $LASTEXITCODE) }

function Get-Npm {
    $npm = Get-Command npm.cmd -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $npm) { $npm = Get-Command npm -CommandType Application -ErrorAction Stop | Select-Object -First 1 }
    return $npm
}
function Invoke-Web {
    # `generate_context!` embeds `frontendDist` at compile time, so every cargo
    # mode that builds the shell needs app\dist to exist first.
    $nodeModules = Join-Path $AppRoot 'node_modules'
    if (-not (Test-Path -LiteralPath $nodeModules -PathType Container)) {
        throw 'app\node_modules is missing; run "npm install" in app\ once (requires network).'
    }
    $npm = Get-Npm
    Write-Output 'COMMAND: npm run build (Vue frontend into app\dist)'
    & $npm.Source run build
    if ($LASTEXITCODE -ne 0) { throw ('npm run build failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'WEB_BUILD_RESULT: SUCCESS'
}
function Invoke-WebTest {
    # The Node runner is deliberately separate from the Rust suites: a UI-only
    # change can be checked with `test-web` without compiling the engine.
    $npm = Get-Npm
    Write-Output 'COMMAND: npm run test:unit'
    & $npm.Source run test:unit
    if ($LASTEXITCODE -ne 0) { throw ('npm run test:unit failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'WEB_TEST_RESULT: SUCCESS'
}
function Invoke-Fetch {
    Write-Output 'COMMAND: cargo fetch'
    & $cargo fetch
    if ($LASTEXITCODE -ne 0) { throw ('cargo fetch failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'FETCH_RESULT: SUCCESS'
}
function Invoke-Build {
    Write-Output 'COMMAND: cargo build --workspace --locked --offline'
    & $cargo build --workspace --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('cargo build failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'BUILD_RESULT: SUCCESS'
}
function Invoke-Release {
    # Optimised binary for the installer. The C++ libtorrent part is compiled
    # again for this profile, so the first release build is much slower than an
    # incremental debug one.
    Write-Output 'COMMAND: cargo build --release --workspace --locked --offline'
    & $cargo build --release --workspace --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('cargo build --release failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'RELEASE_BUILD_RESULT: SUCCESS'
}
function Invoke-Installer {
    # The bundler is the Tauri CLI, not cargo: it needs the same environment
    # (VCPKG, libclang, MSVC) that this script already sets up, so it is called
    # from here and not from a bare shell. NSIS itself is downloaded by the CLI
    # into the user's local app data the first time.
    $cli = Join-Path $AppRoot 'node_modules\.bin\tauri.cmd'
    if (-not (Test-Path -LiteralPath $cli -PathType Leaf)) {
        throw 'app\node_modules\.bin\tauri.cmd is missing; run "npm install --save-dev @tauri-apps/cli" in app\ once (requires network).'
    }
    Write-Output 'COMMAND: tauri build --bundles nsis'
    & $cli build --bundles nsis
    if ($LASTEXITCODE -ne 0) { throw ('tauri build failed, exit {0}' -f $LASTEXITCODE) }
    $bundle = Join-Path $env:CARGO_TARGET_DIR 'release\bundle\nsis'
    if (-not (Test-Path -LiteralPath $bundle -PathType Container)) {
        throw ('the NSIS bundle directory is missing: {0}' -f $bundle)
    }
    Get-ChildItem -LiteralPath $bundle -Filter '*.exe' | ForEach-Object {
        Write-Output ('INSTALLER_FILE: {0} ({1:N0} B)' -f $_.FullName, $_.Length)
    }
    Write-Output 'INSTALLER_RESULT: SUCCESS'
}
function Invoke-Test {
    # Full gate: frontend logic plus every Rust target. The focused modes below
    # keep the common cases short; this one stays the release-quality check.
    Invoke-WebTest
    Write-Output 'COMMAND: cargo test --workspace --locked --offline'
    & $cargo test --workspace --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('cargo test failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'TEST_RESULT: SUCCESS'
}
function Invoke-CoreTest {
    Write-Output 'COMMAND: cargo test -p anon-engine-core --locked --offline'
    & $cargo test -p anon-engine-core --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('anon-engine-core tests failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'CORE_TEST_RESULT: SUCCESS'
}
function Invoke-EngineTest {
    Write-Output 'COMMAND: cargo test -p anon-engine-libtorrent --locked --offline'
    & $cargo test -p anon-engine-libtorrent --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('anon-engine-libtorrent tests failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'ENGINE_TEST_RESULT: SUCCESS'
}
function Invoke-PublicTest {
    # Never part of the normal suite: this test is ignored and only reaches the
    # public network when the caller names an official torrent explicitly.
    if (-not $env:ANOVA_PUBLIC_TORRENT) {
        throw 'ANOVA_PUBLIC_TORRENT is not set; pass an official .torrent path.'
    }
    Write-Output ('PUBLIC_TORRENT: {0}' -f $env:ANOVA_PUBLIC_TORRENT)
    Write-Output 'COMMAND: cargo test -p anon-engine-libtorrent --test public_network --locked --offline -- --ignored --nocapture'
    & $cargo test -p anon-engine-libtorrent --test public_network --locked --offline -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw ('public network test failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'PUBLIC_TEST_RESULT: SUCCESS'
}
function Invoke-ShellTest {
    # The shell embeds dist at compile time. Reuse an existing build; only a
    # missing dist needs the frontend build, so a normal shell test stays fast.
    $dist = Join-Path $AppRoot 'dist\index.html'
    if (-not (Test-Path -LiteralPath $dist -PathType Leaf)) {
        Write-Output 'FRONTEND_DIST_MISSING: building the frontend once'
        Invoke-Web
    }
    Write-Output 'COMMAND: cargo test -p anova --locked --offline'
    & $cargo test -p anova --locked --offline
    if ($LASTEXITCODE -ne 0) { throw ('anova tests failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'SHELL_TEST_RESULT: SUCCESS'
}
function Invoke-Fmt {
    Write-Output 'COMMAND: cargo fmt -p anon-engine-core -p anon-engine-libtorrent -p anova -- --check'
    & $cargo fmt -p anon-engine-core -p anon-engine-libtorrent -p anova -- --check
    if ($LASTEXITCODE -ne 0) { throw ('cargo fmt --check failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'FMT_RESULT: SUCCESS'
}
function Invoke-Clippy {
    Write-Output 'COMMAND: cargo clippy --workspace --all-targets --locked --offline -- -D warnings'
    & $cargo clippy --workspace --all-targets --locked --offline -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw ('cargo clippy failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'CLIPPY_RESULT: SUCCESS'
}
function Invoke-Headless {
    $testFile = Join-Path $adapterCrate 'tests\headless.rs'
    if (-not (Test-Path -LiteralPath $testFile -PathType Leaf)) {
        throw 'The headless integration test does not exist yet; it arrives in step 6 of stage 2.'
    }
    Write-Output 'COMMAND: cargo test -p anon-engine-libtorrent --test headless --locked --offline -- --nocapture'
    & $cargo test -p anon-engine-libtorrent --test headless --locked --offline -- --nocapture
    if ($LASTEXITCODE -ne 0) { throw ('headless test failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output 'HEADLESS_TEST_RESULT: SUCCESS'
}

Push-Location $AppRoot
try {
    switch ($Mode) {
        'fetch' { Invoke-Fetch }
        'web' { Invoke-Web }
        'build' { Invoke-Web; Invoke-Build }
        'release' { Invoke-Web; Invoke-Release }
        'installer' { Invoke-Installer }
        'test' { Invoke-Web; Invoke-Test }
        'test-core' { Invoke-CoreTest }
        'test-engine' { Invoke-EngineTest }
        'test-shell' { Invoke-ShellTest }
        'test-web' { Invoke-Web; Invoke-WebTest }
        'test-public' { Invoke-PublicTest }
        'headless' { Invoke-Headless }
        'fmt' { Invoke-Fmt }
        'clippy' { Invoke-Web; Invoke-Clippy }
        'all' { Invoke-Web; Invoke-Build; Invoke-Test; Invoke-Headless }
    }
} finally { Pop-Location }
Write-Output ('ENGINE_RESULT: SUCCESS mode={0}' -f $Mode)

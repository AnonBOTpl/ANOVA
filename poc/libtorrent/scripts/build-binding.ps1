param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('upstream', 'poc', 'poc-locked-offline', 't03', 't04', 't04-cancel-proof', 't05', 't05-aggregate')]
    [string]$Mode
)
$PocRoot = Split-Path -Parent $PSScriptRoot
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
$deps = Join-Path $PocRoot 'deps'
$repo = Join-Path $deps 'rsbtd'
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
foreach ($required in @($repo, $prefix, $libclang, $tmp, $cmakeDir, $ninjaDir)) {
    if (-not (Test-Path -LiteralPath $required -PathType Container)) { throw ('Required directory missing: {0}' -f $required) }
}
if (-not (Test-Path -LiteralPath (Join-Path $libclang 'libclang.dll') -PathType Leaf)) { throw 'libclang.dll is missing.' }
foreach ($rel in @('include\openssl\ssl.h', 'lib\libssl.lib', 'lib\libcrypto.lib', 'include\libtorrent\version.hpp')) {
    $requiredFile = Join-Path $prefix $rel
    if (-not (Test-Path -LiteralPath $requiredFile -PathType Leaf)) { throw ('Required local dependency missing: {0}' -f $requiredFile) }
}
$git = (Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$cargo = (Get-Command cargo.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$rustc = (Get-Command rustc.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$head = (& $git -C $repo rev-parse HEAD | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $head -ne '78276783364f004182f50db6a5ec6115f5ebcb8b') { throw ('Unexpected rsbtd HEAD: {0}' -f $head) }
$env:CARGO_HOME = Join-Path $deps 'cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $deps 'cargo-target'
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
$env:RUSTFLAGS = '-C target-feature=-crt-static'
$env:VCPKG_ROOT = $vcpkg
$env:VCPKG_TARGET_TRIPLET = 'x64-windows-static-md'
$env:CMAKE_TOOLCHAIN_FILE = Join-Path $PocRoot 'scripts\msvc-static-md.cmake'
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
Write-Output ('RSBTD_HEAD: {0}' -f $head)
foreach ($name in @('CARGO_HOME', 'CARGO_TARGET_DIR', 'RUSTUP_TOOLCHAIN', 'RUSTFLAGS', 'VCPKG_ROOT', 'VCPKG_TARGET_TRIPLET', 'CMAKE_TOOLCHAIN_FILE', 'CMAKE_GENERATOR', 'CTORRENT_LIBTORRENT_PREFIX', 'OPENSSL_ROOT_DIR', 'LIBCLANG_PATH', 'TEMP', 'VSCMD_ARG_TGT_ARCH')) {
    Write-Output ('{0}: {1}' -f $name, [Environment]::GetEnvironmentVariable($name, 'Process'))
}
Write-Output 'COMMAND: rustc --version'
& $rustc --version
if ($LASTEXITCODE -ne 0) { throw ('rustc --version failed, exit {0}' -f $LASTEXITCODE) }
Write-Output 'COMMAND: cargo --version'
& $cargo --version
if ($LASTEXITCODE -ne 0) { throw ('cargo --version failed, exit {0}' -f $LASTEXITCODE) }
Write-Output 'COMMAND: cmake --version'
& (Join-Path $cmakeDir 'cmake.exe') --version
if ($LASTEXITCODE -ne 0) { throw ('cmake --version failed, exit {0}' -f $LASTEXITCODE) }
if ($Mode -eq 'upstream') {
    Write-Output 'COMMAND: cargo build --release --locked -p rbtorrent -vv'
    Push-Location $repo
    try {
        & $cargo build --release --locked -p rbtorrent -vv
        if ($LASTEXITCODE -ne 0) { throw ('rbtorrent cargo build failed, exit {0}' -f $LASTEXITCODE) }
    } finally { Pop-Location }
    Write-Output 'UPSTREAM_BUILD_RESULT: SUCCESS'
} elseif ($Mode -eq 't05-aggregate') {
    $fixtureParent = Join-Path $PocRoot 'fixtures'
    $sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
    $runName = 't05-aggregate-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
    $runRoot = Join-Path $fixtureParent $runName
    if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse fixture directory: {0}' -f $runRoot) }
    New-Item -ItemType Directory -Path $runRoot | Out-Null
    Write-Output ('T05_AGGREGATE_RUN_ROOT: {0}' -f $runRoot)
    $failures = 0
    Push-Location $PocRoot
    try {
        Write-Output 'COMMAND: cargo build --release --locked --offline --example t05'
        & $cargo build --release --locked --offline --example t05
        if ($LASTEXITCODE -ne 0) { throw ('T0.5 aggregate build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t05.exe'
        foreach ($case in @('aggregate-download','aggregate-upload')) {
            $caseRoot = Join-Path $runRoot $case
            Write-Output ('COMMAND: "{0}" {1} "{2}" "{3}"' -f $exe, $case, $sourceRoot, $caseRoot)
            & $exe $case $sourceRoot $caseRoot
            $caseExit = $LASTEXITCODE
            Write-Output ('T05_AGGREGATE_CASE_EXIT: case={0} code={1}' -f $case, $caseExit)
            if ($caseExit -ne 0) { $failures++ }
        }
    } finally { Pop-Location }
    if ($failures -ne 0) { Write-Output ('T05_AGGREGATE_RESULT: FAILED failures={0}' -f $failures); throw 'T0.5 aggregate rate test failed; see full log.' }
    Write-Output 'T05_AGGREGATE_RESULT: SUCCESS'
} elseif ($Mode -eq 't05') {
    $fixtureParent = Join-Path $PocRoot 'fixtures'
    $sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
    $runName = 't05-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
    $runRoot = Join-Path $fixtureParent $runName
    if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse fixture directory: {0}' -f $runRoot) }
    New-Item -ItemType Directory -Path $runRoot | Out-Null
    Write-Output ('T05_RUN_ROOT: {0}' -f $runRoot)
    $failures = 0
    Push-Location $PocRoot
    try {
        Write-Output 'COMMAND: cargo build --release --locked --offline --example t05'
        & $cargo build --release --locked --offline --example t05
        if ($LASTEXITCODE -ne 0) { throw ('T0.5 cargo build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t05.exe'
        foreach ($case in @('queue','baseline','download-limit','upload-limit')) {
            $caseRoot = Join-Path $runRoot $case
            Write-Output ('COMMAND: "{0}" {1} "{2}" "{3}"' -f $exe, $case, $sourceRoot, $caseRoot)
            & $exe $case $sourceRoot $caseRoot
            $caseExit = $LASTEXITCODE
            Write-Output ('T05_CASE_EXIT: case={0} code={1}' -f $case, $caseExit)
            if ($caseExit -ne 0) { $failures++ }
        }
    } finally { Pop-Location }
    $sourceFile = Join-Path $sourceRoot 'seed\bundle\file-a.bin'
    $sourceHash = (Get-FileHash -LiteralPath $sourceFile -Algorithm SHA256).Hash
    foreach ($case in @('baseline','download-limit','upload-limit')) {
        $target = Join-Path $runRoot ($case + '\download\bundle\file-a.bin')
        if (-not (Test-Path -LiteralPath $target -PathType Leaf)) {
            Write-Output ('T05_SHA256: case={0} file_missing=true' -f $case)
            $failures++
            continue
        }
        $actual = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
        $bytes = (Get-Item -LiteralPath $target).Length
        Write-Output ('T05_SHA256: case={0} bytes={1} source={2} downloaded={3} match={4}' -f $case, $bytes, $sourceHash, $actual, ($sourceHash -eq $actual))
        if ($sourceHash -ne $actual -or $bytes -ne 4194304) { $failures++ }
    }
    if ($failures -ne 0) { Write-Output ('T05_RESULT: FAILED failures={0}' -f $failures); throw 'T0.5 had failed cases; see the full log.' }
    Write-Output 'T05_RESULT: SUCCESS'
} elseif ($Mode -eq 't04-cancel-proof') {
    $fixtureParent = Join-Path $PocRoot 'fixtures'
    $sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
    if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'fixture.torrent') -PathType Leaf)) { throw 'T0.3 fixture.torrent missing.' }
    $runName = 't04-cancel-proof-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
    $runRoot = Join-Path $fixtureParent $runName
    if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse fixture directory: {0}' -f $runRoot) }
    Write-Output ('T04_PRESERVE_RUN_ROOT: {0}' -f $runRoot)
    Push-Location $PocRoot
    try {
        Write-Output 'COMMAND: cargo build --release --locked --offline --example t04'
        & $cargo build --release --locked --offline --example t04
        if ($LASTEXITCODE -ne 0) { throw ('T0.4 preservation cargo build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t04.exe'
        Write-Output ('COMMAND: "{0}" prepare "{1}" "{2}"' -f $exe, $sourceRoot, $runRoot)
        & $exe prepare $sourceRoot $runRoot
        if ($LASTEXITCODE -ne 0) { throw ('T0.4 preservation prepare failed, exit {0}' -f $LASTEXITCODE) }
    } finally { Pop-Location }
    $expected = @{
        'existing-a.keep' = '3F8879F83F525DE838977577A1EB899B292ACD3BC53B86CFB5F136BEBDBD6A50'
        'existing-b.keep' = 'ADBFA894126EF7F585278922F5EC47EECB3383A8B7AC04647EEF74E4A3242943'
    }
    foreach ($name in @('existing-a.keep','existing-b.keep')) {
        $path = Join-Path $runRoot ('cancel\' + $name)
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw ('Existing test file missing after cancellation: {0}' -f $path) }
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
        $bytes = (Get-Item -LiteralPath $path).Length
        Write-Output ('T04_PRESERVE_SHA256: name={0}; bytes={1}; actual={2}; expected={3}' -f $name, $bytes, $hash, $expected[$name])
        if ($hash -ne $expected[$name]) { throw ('Existing test file changed: {0}' -f $path) }
    }
    Write-Output 'T04_CANCEL_PRESERVATION_RESULT: SUCCESS'
} elseif ($Mode -eq 't04') {
    $fixtureParent = Join-Path $PocRoot 'fixtures'
    $sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
    if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'fixture.torrent') -PathType Leaf)) { throw 'T0.3 fixture.torrent missing; do not invent a seed.' }
    $runName = 't04-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
    $runRoot = Join-Path $fixtureParent $runName
    if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse fixture directory: {0}' -f $runRoot) }
    Write-Output ('T04_RUN_ROOT: {0}' -f $runRoot)
    Push-Location $PocRoot
    try {
        Write-Output 'COMMAND: cargo build --release --locked --offline --example t04'
        & $cargo build --release --locked --offline --example t04
        if ($LASTEXITCODE -ne 0) { throw ('T0.4 cargo build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t04.exe'
        foreach ($phase in @('prepare', 'resume')) {
            Write-Output ('COMMAND: "{0}" {1} "{2}" "{3}"' -f $exe, $phase, $sourceRoot, $runRoot)
            & $exe $phase $sourceRoot $runRoot
            if ($LASTEXITCODE -ne 0) { throw ('T0.4 phase {0} failed, exit {1}' -f $phase, $LASTEXITCODE) }
        }
    } finally { Pop-Location }
    Write-Output 'T04_RESULT: SUCCESS'
} elseif ($Mode -eq 't03') {
    $fixtureParent = Join-Path $PocRoot 'fixtures'
    if (-not (Test-Path -LiteralPath $fixtureParent -PathType Container)) {
        New-Item -ItemType Directory -Path $fixtureParent | Out-Null
    }
    $runName = 't03-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
    $runRoot = Join-Path $fixtureParent $runName
    if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse fixture directory: {0}' -f $runRoot) }
    Write-Output ('T03_RUN_ROOT: {0}' -f $runRoot)
    Push-Location $PocRoot
    try {
        Write-Output 'COMMAND: cargo build --release --example t03'
        & $cargo build --release --example t03
        if ($LASTEXITCODE -ne 0) { throw ('T0.3 cargo build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t03.exe'
        Write-Output ('COMMAND: "{0}" "{1}"' -f $exe, $runRoot)
        & $exe $runRoot
        if ($LASTEXITCODE -ne 0) { throw ('T0.3 transfer failed, exit {0}' -f $LASTEXITCODE) }
    } finally { Pop-Location }
    foreach ($name in @('file-a.bin', 'file-b.bin')) {
        $src = Join-Path $runRoot ('seed\bundle\' + $name)
        $dst = Join-Path $runRoot ('download\bundle\' + $name)
        if (-not (Test-Path -LiteralPath $src -PathType Leaf) -or -not (Test-Path -LiteralPath $dst -PathType Leaf)) {
            throw ('T0.3 missing file pair: {0}' -f $name)
        }
        $srcSize = (Get-Item -LiteralPath $src).Length
        $dstSize = (Get-Item -LiteralPath $dst).Length
        $srcHash = (Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash
        $dstHash = (Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash
        Write-Output ('T03_HASH_FILE: {0}' -f $name)
        Write-Output ('T03_SOURCE: {0}; bytes={1}; SHA256={2}' -f $src, $srcSize, $srcHash)
        Write-Output ('T03_DOWNLOADED: {0}; bytes={1}; SHA256={2}' -f $dst, $dstSize, $dstHash)
        if ($srcSize -ne $dstSize -or $srcHash -ne $dstHash) { throw ('T0.3 size or SHA256 mismatch: {0}' -f $name) }
        Write-Output 'T03_HASH_MATCH: true'
    }
    Write-Output 'T03_RESULT: SUCCESS'
} else {
    Push-Location $PocRoot
    try {
        if ($Mode -eq 'poc-locked-offline') {
            Write-Output 'COMMAND: cargo build --release --locked --offline'
            & $cargo build --release --locked --offline
        } else {
            Write-Output 'COMMAND: cargo build --release'
            & $cargo build --release
        }
        if ($LASTEXITCODE -ne 0) { throw ('PoC cargo build failed, exit {0}' -f $LASTEXITCODE) }
        $exe = Join-Path $env:CARGO_TARGET_DIR 'release\poc-libtorrent.exe'
        Write-Output ('COMMAND: {0}' -f $exe)
        & $exe
        if ($LASTEXITCODE -ne 0) { throw ('PoC executable failed, exit {0}' -f $LASTEXITCODE) }
    } finally { Pop-Location }
    Write-Output 'POC_BUILD_AND_VERSION_RESULT: SUCCESS'
    if ($Mode -eq 'poc-locked-offline') { Write-Output 'LOCKED_OFFLINE_RESULT: SUCCESS' }
}

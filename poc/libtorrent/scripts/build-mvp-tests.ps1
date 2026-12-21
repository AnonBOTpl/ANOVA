param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('t07', 't08', 't09', 't09-adaptive')]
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
if ($Mode -eq 't07') {
$fixtureParent = Join-Path $PocRoot 'fixtures'
$sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
$runName = 't07-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
$runRoot = Join-Path $fixtureParent $runName
if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse run directory: {0}' -f $runRoot) }
if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'fixture.torrent') -PathType Leaf)) { throw 'Owned T0.3 fixture is missing.' }
Push-Location $PocRoot
try {
    Write-Output 'COMMAND: cargo build --release --locked --offline --example t07'
    & $cargo build --release --locked --offline --example t07
    if ($LASTEXITCODE -ne 0) { throw ('T0.7 build failed, exit {0}' -f $LASTEXITCODE) }
    $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t07.exe'
    Write-Output ('COMMAND: "{0}" "{1}" "{2}"' -f $exe, $sourceRoot, $runRoot)
    & $exe $sourceRoot $runRoot
    if ($LASTEXITCODE -ne 0) { throw ('T0.7 magnet transfer failed, exit {0}' -f $LASTEXITCODE) }
} finally { Pop-Location }
$source = Join-Path $sourceRoot 'seed\bundle\file-a.bin'
$target = Join-Path $runRoot 'download\bundle\file-a.bin'
if (-not (Test-Path -LiteralPath $target -PathType Leaf)) { throw 'Downloaded payload missing after remove(empty) and session close.' }
$sourceHash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
$targetHash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
$bytes = (Get-Item -LiteralPath $target).Length
Write-Output ('T07_SHA256_AFTER_REMOVAL: bytes={0} source={1} downloaded={2} match={3}' -f $bytes, $sourceHash, $targetHash, ($sourceHash -eq $targetHash))
if ($bytes -ne 4194304 -or $sourceHash -ne $targetHash) { throw 'Selected payload hash or size differs after removal.' }
Write-Output 'T07_RESULT: SUCCESS'

} elseif ($Mode -eq 't08') {
$fixtureParent = Join-Path $PocRoot 'fixtures'
$sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
$runName = 't08-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
$runRoot = Join-Path $fixtureParent $runName
if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse run directory: {0}' -f $runRoot) }
if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'fixture.torrent') -PathType Leaf)) { throw 'Owned T0.3 fixture is missing.' }
Push-Location $PocRoot
try {
    Write-Output 'COMMAND: cargo build --release --locked --offline --example t08'
    & $cargo build --release --locked --offline --example t08
    if ($LASTEXITCODE -ne 0) { throw ('T0.8 build failed, exit {0}' -f $LASTEXITCODE) }
    $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t08.exe'
    Write-Output ('COMMAND: "{0}" orchestrate "{1}" "{2}"' -f $exe, $sourceRoot, $runRoot)
    & $exe orchestrate $sourceRoot $runRoot
    if ($LASTEXITCODE -ne 0) { throw ('T0.8 forced-termination/resume test failed, exit {0}' -f $LASTEXITCODE) }
} finally { Pop-Location }
foreach ($resumeName in @('metadata.fastresume','payload.fastresume')) {
    $resume = Join-Path $runRoot $resumeName
    if (-not (Test-Path -LiteralPath $resume -PathType Leaf)) { throw ('Native resume file missing: {0}' -f $resume) }
    $info = Get-Item -LiteralPath $resume
    if ($info.Length -eq 0) { throw ('Native resume file empty: {0}' -f $resume) }
    Write-Output ('T08_RESUME_ARTIFACT: name={0} bytes={1} SHA256={2}' -f $resumeName, $info.Length, (Get-FileHash -LiteralPath $resume -Algorithm SHA256).Hash)
}
$source = Join-Path $sourceRoot 'seed\bundle\file-a.bin'
$target = Join-Path $runRoot 'download\bundle\file-a.bin'
if (-not (Test-Path -LiteralPath $target -PathType Leaf)) { throw 'Selected payload missing after native resume.' }
$sourceHash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
$targetHash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
$bytes = (Get-Item -LiteralPath $target).Length
Write-Output ('T08_SHA256: bytes={0} source={1} downloaded={2} match={3}' -f $bytes, $sourceHash, $targetHash, ($sourceHash -eq $targetHash))
if ($bytes -ne 4194304 -or $sourceHash -ne $targetHash) { throw 'Resumed payload hash or size differs.' }
Write-Output 'T08_RESULT: SUCCESS'

} elseif ($Mode -in @('t09', 't09-adaptive')) {
$fixtureParent = Join-Path $PocRoot 'fixtures'
$sourceRoot = Join-Path $fixtureParent 't03-20261030T145923224-9004'
$runName = $Mode + '-' + [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfff') + '-' + $PID
$runRoot = Join-Path $fixtureParent $runName
if (Test-Path -LiteralPath $runRoot) { throw ('Refusing to reuse run directory: {0}' -f $runRoot) }
if (-not (Test-Path -LiteralPath (Join-Path $sourceRoot 'fixture.torrent') -PathType Leaf)) { throw 'Owned T0.3 fixture is missing.' }
New-Item -ItemType Directory -Path $runRoot | Out-Null
Write-Output ('T09_RUN_ROOT: {0}' -f $runRoot)
$failed = 0
Push-Location $PocRoot
try {
    Write-Output 'COMMAND: cargo build --release --locked --offline --example t05'
    & $cargo build --release --locked --offline --example t05
    if ($LASTEXITCODE -ne 0) { throw ('T0.9 build failed, exit {0}' -f $LASTEXITCODE) }
    $exe = Join-Path $env:CARGO_TARGET_DIR 'release\examples\t05.exe'
    $cases = if ($Mode -eq 't09-adaptive') { @('adaptive-download','adaptive-upload') } else { @('rolling-download','rolling-upload') }
    foreach ($case in $cases) {
        $caseRoot = Join-Path $runRoot $case
        Write-Output ('COMMAND: "{0}" {1} "{2}" "{3}"' -f $exe, $case, $sourceRoot, $caseRoot)
        & $exe $case $sourceRoot $caseRoot
        $rc = $LASTEXITCODE
        Write-Output ('T09_CASE_EXIT: case={0} code={1}' -f $case, $rc)
        if ($rc -ne 0) { $failed++ }
    }
} finally { Pop-Location }
if ($failed -ne 0) { Write-Output ('T09_RESULT: FAILED failures={0}' -f $failed); throw 'At least one 10-second rolling limit test failed.' }
Write-Output 'T09_RESULT: SUCCESS'

}

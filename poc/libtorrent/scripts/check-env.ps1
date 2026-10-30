# Read-only environment diagnostics for ANON Torrent T0.1.
# Does not download, install, configure, or modify toolchains.
$ErrorActionPreference = 'Continue'
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
    $OutputEncoding = [Console]::OutputEncoding
} catch {}

function Get-Exe([string]$Name) {
    $c = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $c) { return $c.Source }
    return $null
}
function Show-Exe([string]$Label, [string]$Exe, [string[]]$ArgsList) {
    Write-Output ('--- {0} ---' -f $Label)
    if (-not $Exe -or -not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
        Write-Output 'NOT_FOUND_IN_CHECKED_PATHS'
        return
    }
    Write-Output ('PATH: {0}' -f $Exe)
    & $Exe @ArgsList 2>&1 | ForEach-Object { [string]$_ }
    Write-Output ('EXIT_CODE: {0}' -f $LASTEXITCODE)
}

Write-Output '=== T0.1: Windows environment (read-only) ==='
Write-Output ('OS: {0}; 64-bit: {1}' -f [Environment]::OSVersion.VersionString, [Environment]::Is64BitOperatingSystem)
Write-Output ('POWERSHELL: {0}' -f $PSVersionTable.PSVersion)
Write-Output ('WORKING_DIRECTORY: {0}' -f (Get-Location).Path)

# rustup toolchain list is local; do not invoke a missing toolchain, which might trigger installation.
$rustStable = $false
$rustup = Get-Exe 'rustup.exe'
if ($rustup) {
    Show-Exe -Label 'rustup' -Exe $rustup -ArgsList @('--version')
    Write-Output '--- installed rustup toolchains ---'
    $toolchains = @(& $rustup toolchain list 2>&1 | ForEach-Object { [string]$_ })
    $toolchainExit = $LASTEXITCODE
    $toolchains | ForEach-Object { Write-Output $_ }
    Write-Output ('EXIT_CODE: {0}' -f $toolchainExit)
    $stable = $toolchains | Where-Object { $_ -match '^stable(?:-|\s|$)' } | Select-Object -First 1
    if ($stable) {
        $toolchainName = ($stable -split '\s+')[0]
        Show-Exe -Label 'installed stable rustc' -Exe $rustup -ArgsList @('run', $toolchainName, 'rustc', '--version', '--verbose')
        $rustcExit = $LASTEXITCODE
        Show-Exe -Label 'installed stable cargo' -Exe $rustup -ArgsList @('run', $toolchainName, 'cargo', '--version')
        $cargoExit = $LASTEXITCODE
        $rustStable = ($rustcExit -eq 0 -and $cargoExit -eq 0)
    } else {
        Write-Output 'RUST_STABLE: NOT_FOUND_IN_RUSTUP_LIST; no installation attempted'
    }
} else {
    Write-Output 'RUSTUP: NOT_FOUND_IN_PATH; standalone Rust channel requires manual verification'
    Show-Exe -Label 'standalone rustc' -Exe (Get-Exe 'rustc.exe') -ArgsList @('--version', '--verbose')
    Show-Exe -Label 'standalone cargo' -Exe (Get-Exe 'cargo.exe') -ArgsList @('--version')
}

Show-Exe -Label 'git' -Exe (Get-Exe 'git.exe') -ArgsList @('--version')

Write-Output '--- Visual Studio / MSVC ---'
$instances = @()
$pf86 = ${env:ProgramFiles(x86)}
$vswhere = if ($pf86) { Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe' } else { $null }
if ($vswhere -and (Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    Write-Output ('VSWHERE: {0}' -f $vswhere)
    try {
        $raw = @(& $vswhere -all -products '*' -format json -utf8 2>&1 | ForEach-Object { [string]$_ })
        $parsed = ($raw -join "`n") | ConvertFrom-Json
        if ($parsed) { $instances = @($parsed) }
    } catch {
        Write-Output ('VSWHERE_PARSE_ERROR: {0}' -f $_.Exception.Message)
    }
} else {
    Write-Output 'VSWHERE: NOT_FOUND_IN_STANDARD_PATH'
}
$clPaths = @()
$clInPath = Get-Exe 'cl.exe'
if ($clInPath) { $clPaths += $clInPath }
foreach ($instance in $instances) {
    Write-Output ('VS: {0}; version={1}; path={2}' -f $instance.displayName, $instance.installationVersion, $instance.installationPath)
    $devcmd = Join-Path $instance.installationPath 'Common7\Tools\VsDevCmd.bat'
    Write-Output ('VS_DEVCMD: {0}; exists={1}' -f $devcmd, (Test-Path -LiteralPath $devcmd -PathType Leaf))
    $msvc = Join-Path $instance.installationPath 'VC\Tools\MSVC'
    $pattern = Join-Path $msvc '*\bin\Host*\*\cl.exe'
    $clPaths += @(Get-ChildItem -Path $pattern -File -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
}
$clPaths = @($clPaths | Where-Object { $_ } | Select-Object -Unique)
if ($clPaths.Count -eq 0) { Write-Output 'MSVC_CL: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($cl in $clPaths) {
    $v = (Get-Item -LiteralPath $cl).VersionInfo
    Write-Output ('MSVC_CL: {0}; file_version={1}; product_version={2}' -f $cl, $v.FileVersion, $v.ProductVersion)
}

Write-Output '--- CMake ---'
$cmakes = @((Get-Exe 'cmake.exe'))
if ($env:ProgramFiles) { $cmakes += (Join-Path $env:ProgramFiles 'CMake\bin\cmake.exe') }
foreach ($instance in $instances) {
    $cmakes += (Join-Path $instance.installationPath 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe')
}
$cmakes = @($cmakes | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
$cmakeOk = $false
if ($cmakes.Count -eq 0) { Write-Output 'CMAKE: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($exe in $cmakes) {
    Write-Output ('CMAKE_PATH: {0}' -f $exe)
    $lines = @(& $exe --version 2>&1 | ForEach-Object { [string]$_ })
    $cmakeExit = $LASTEXITCODE
    $lines | ForEach-Object { Write-Output $_ }
    Write-Output ('EXIT_CODE: {0}' -f $cmakeExit)
    if ($lines.Count -gt 0) {
        $match = [regex]::Match($lines[0], 'cmake version ([0-9.]+)')
        if ($match.Success) {
            try { if ([version]$match.Groups[1].Value -ge [version]'3.25.0') { $cmakeOk = $true } } catch {}
        }
    }
}

Write-Output '--- Boost ---'
$boostRoots = @($env:BOOST_ROOT, $env:BOOST_INCLUDEDIR)
if (Test-Path -LiteralPath 'C:\local') {
    $boostRoots += @(Get-ChildItem -LiteralPath 'C:\local' -Directory -Filter 'boost*' -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName })
}
$vcpkgRoots = @($env:VCPKG_ROOT, 'C:\vcpkg', (Join-Path $env:USERPROFILE 'vcpkg')) | Where-Object { $_ } | Select-Object -Unique
foreach ($root in $vcpkgRoots) {
    foreach ($triplet in @('x64-windows', 'x64-windows-static')) {
        $boostRoots += (Join-Path $root ('installed\{0}\include' -f $triplet))
    }
}
$boostHeaders = @()
foreach ($root in ($boostRoots | Where-Object { $_ } | Select-Object -Unique)) {
    $boostHeaders += (Join-Path $root 'boost\version.hpp')
    $boostHeaders += (Join-Path $root 'include\boost\version.hpp')
}
$boostHeaders = @($boostHeaders | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -Unique)
if ($boostHeaders.Count -eq 0) { Write-Output 'BOOST_HEADER: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($header in $boostHeaders) {
    Write-Output ('BOOST_HEADER: {0}' -f $header)
    Get-Content -LiteralPath $header | Select-String -Pattern '^\s*#\s*define\s+BOOST_LIB_VERSION\s+' | ForEach-Object { Write-Output $_.Line.Trim() }
}

Write-Output '--- OpenSSL ---'
$opensslExes = @((Get-Exe 'openssl.exe'))
$opensslRoots = @($env:OPENSSL_DIR, $env:OPENSSL_ROOT_DIR)
if ($env:ProgramFiles) { $opensslRoots += (Join-Path $env:ProgramFiles 'OpenSSL-Win64') }
foreach ($root in $vcpkgRoots) {
    foreach ($triplet in @('x64-windows', 'x64-windows-static')) {
        $opensslRoots += (Join-Path $root ('installed\{0}' -f $triplet))
        $opensslExes += (Join-Path $root ('installed\{0}\tools\openssl\openssl.exe' -f $triplet))
    }
}
foreach ($root in ($opensslRoots | Where-Object { $_ } | Select-Object -Unique)) {
    $opensslExes += (Join-Path $root 'bin\openssl.exe')
}
$opensslExes = @($opensslExes | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
if ($opensslExes.Count -eq 0) { Write-Output 'OPENSSL_EXE: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($exe in $opensslExes) { Show-Exe -Label 'openssl version' -Exe $exe -ArgsList @('version', '-a') }
$opensslHeaders = @(); $opensslLibs = @()
foreach ($root in ($opensslRoots | Where-Object { $_ } | Select-Object -Unique)) {
    $opensslHeaders += (Join-Path $root 'include\openssl\opensslv.h')
    $opensslLibs += (Join-Path $root 'lib\libssl.lib')
    $opensslLibs += (Join-Path $root 'lib\libssl_static.lib')
}
$opensslHeaders = @($opensslHeaders | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -Unique)
$opensslLibs = @($opensslLibs | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -Unique)
if ($opensslHeaders.Count -eq 0) { Write-Output 'OPENSSL_HEADERS: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($header in $opensslHeaders) {
    Write-Output ('OPENSSL_HEADER: {0}' -f $header)
    Get-Content -LiteralPath $header | Select-String -Pattern '^\s*#\s*define\s+OPENSSL_VERSION_(MAJOR|MINOR|PATCH|TEXT)\b' | ForEach-Object { Write-Output $_.Line.Trim() }
}
if ($opensslLibs.Count -eq 0) { Write-Output 'OPENSSL_LIBS: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($lib in $opensslLibs) { Write-Output ('OPENSSL_LIB: {0}' -f $lib) }

Write-Output '--- LLVM / libclang ---'
$clangPaths = @((Get-Exe 'clang.exe'))
$llvmConfigPaths = @((Get-Exe 'llvm-config.exe'))
$libclangPaths = @()
if ($env:ProgramFiles) {
    $clangPaths += (Join-Path $env:ProgramFiles 'LLVM\bin\clang.exe')
    $llvmConfigPaths += (Join-Path $env:ProgramFiles 'LLVM\bin\llvm-config.exe')
    $libclangPaths += (Join-Path $env:ProgramFiles 'LLVM\bin\libclang.dll')
    $libclangPaths += (Join-Path $env:ProgramFiles 'LLVM\lib\libclang.dll')
}
if ($env:LIBCLANG_PATH) {
    $libclangPaths += $env:LIBCLANG_PATH
    $libclangPaths += (Join-Path $env:LIBCLANG_PATH 'libclang.dll')
}
$clangPaths = @($clangPaths | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
if ($clangPaths.Count -eq 0) { Write-Output 'CLANG: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($exe in $clangPaths) {
    Show-Exe -Label 'clang' -Exe $exe -ArgsList @('--version')
    $libclangPaths += (Join-Path (Split-Path -Parent $exe) 'libclang.dll')
}
$llvmConfigPaths = @($llvmConfigPaths | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
if ($llvmConfigPaths.Count -eq 0) { Write-Output 'LLVM_CONFIG: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($exe in $llvmConfigPaths) { Show-Exe -Label 'llvm-config' -Exe $exe -ArgsList @('--version') }
foreach ($root in $vcpkgRoots) { $libclangPaths += (Join-Path $root 'installed\x64-windows\bin\libclang.dll') }
$libclangPaths = @($libclangPaths | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -Unique)
if ($libclangPaths.Count -eq 0) { Write-Output 'LIBCLANG_DLL: NOT_FOUND_IN_CHECKED_PATHS' }
foreach ($lib in $libclangPaths) {
    $v = (Get-Item -LiteralPath $lib).VersionInfo
    Write-Output ('LIBCLANG_DLL: {0}; file_version={1}; product_version={2}' -f $lib, $v.FileVersion, $v.ProductVersion)
}

Show-Exe -Label 'ninja (auxiliary)' -Exe (Get-Exe 'ninja.exe') -ArgsList @('--version')
Show-Exe -Label 'nasm (auxiliary)' -Exe (Get-Exe 'nasm.exe') -ArgsList @('--version')
Show-Exe -Label 'perl (auxiliary)' -Exe (Get-Exe 'perl.exe') -ArgsList @('--version')

Write-Output '=== SUMMARY ==='
Write-Output ('RUST_STABLE_EXECUTED: {0}' -f $rustStable)
Write-Output ('MSVC_CL_FOUND: {0}' -f ($clPaths.Count -gt 0))
Write-Output ('CMAKE_GE_3_25_FOUND: {0}' -f $cmakeOk)
Write-Output ('BOOST_HEADER_FOUND: {0}' -f ($boostHeaders.Count -gt 0))
Write-Output ('OPENSSL_EXE_FOUND: {0}' -f ($opensslExes.Count -gt 0))
Write-Output ('OPENSSL_HEADER_FOUND: {0}' -f ($opensslHeaders.Count -gt 0))
Write-Output ('OPENSSL_LIB_FOUND: {0}' -f ($opensslLibs.Count -gt 0))
Write-Output ('LIBCLANG_DLL_FOUND: {0}' -f ($libclangPaths.Count -gt 0))
Write-Output 'NOTE: NOT_FOUND_IN_CHECKED_PATHS does not rule out installation elsewhere. No tools were installed.'

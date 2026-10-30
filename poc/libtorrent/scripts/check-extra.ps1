# Read-only supplementary T0.1 search in installed Visual Studio and Git directories.
$ErrorActionPreference = 'Continue'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
function Report-Exe([string]$Label, [string]$Path, [string[]]$ArgsList) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Write-Output ('{0}: NOT_FOUND {1}' -f $Label, $Path); return }
    Write-Output ('{0}: FOUND {1}' -f $Label, $Path)
    & $Path @ArgsList 2>&1 | ForEach-Object { [string]$_ }
    Write-Output ('EXIT_CODE: {0}' -f $LASTEXITCODE)
}
function Report-File([string]$Label, [string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Write-Output ('{0}: NOT_FOUND {1}' -f $Label, $Path); return }
    Write-Output ('{0}: FOUND {1}' -f $Label, $Path)
    if ($Path -like '*boost\version.hpp') {
        Get-Content -LiteralPath $Path | Select-String -Pattern '^\s*#\s*define\s+BOOST_LIB_VERSION\s+' | ForEach-Object { Write-Output $_.Line.Trim() }
    } elseif ($Path -like '*openssl\opensslv.h') {
        Get-Content -LiteralPath $Path | Select-String -Pattern '^\s*#\s*define\s+OPENSSL_VERSION_(MAJOR|MINOR|PATCH|TEXT)\b' | ForEach-Object { Write-Output $_.Line.Trim() }
    } elseif ($Path -like '*.dll') {
        $v = (Get-Item -LiteralPath $Path).VersionInfo
        Write-Output ('FILE_VERSION: {0}; PRODUCT_VERSION: {1}' -f $v.FileVersion, $v.ProductVersion)
    }
}
Write-Output '=== T0.1: supplementary standard paths (read-only) ==='
$git = Get-Command git.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($git) {
    $root = Split-Path -Parent (Split-Path -Parent $git.Source)
    Write-Output ('GIT_ROOT: {0}' -f $root)
    Report-Exe -Label 'GIT_OPENSSL_USR' -Path (Join-Path $root 'usr\bin\openssl.exe') -ArgsList @('version', '-a')
    Report-Exe -Label 'GIT_OPENSSL_MINGW' -Path (Join-Path $root 'mingw64\bin\openssl.exe') -ArgsList @('version', '-a')
    Report-Exe -Label 'GIT_PERL' -Path (Join-Path $root 'usr\bin\perl.exe') -ArgsList @('--version')
    Report-Exe -Label 'GIT_NASM' -Path (Join-Path $root 'usr\bin\nasm.exe') -ArgsList @('--version')
    Report-File -Label 'GIT_BOOST_HEADER' -Path (Join-Path $root 'mingw64\include\boost\version.hpp')
    Report-File -Label 'GIT_OPENSSL_HEADER' -Path (Join-Path $root 'mingw64\include\openssl\opensslv.h')
    Report-File -Label 'GIT_OPENSSL_MSVC_LIB' -Path (Join-Path $root 'mingw64\lib\libssl.lib')
} else { Write-Output 'GIT_ROOT: NOT_FOUND' }
$pf86 = ${env:ProgramFiles(x86)}
$vswhere = if ($pf86) { Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe' } else { $null }
$instances = @()
if ($vswhere -and (Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    try {
        $json = @(& $vswhere -all -products '*' -format json -utf8 2>&1 | ForEach-Object { [string]$_ }) -join "`n"
        $parsed = $json | ConvertFrom-Json
        if ($parsed) { $instances = @($parsed) }
    } catch { Write-Output ('VSWHERE_PARSE_ERROR: {0}' -f $_.Exception.Message) }
}
foreach ($instance in $instances) {
    $root = $instance.installationPath
    Write-Output ('VS_ROOT: {0}' -f $root)
    Report-Exe -Label 'VS_LLVM_CLANG' -Path (Join-Path $root 'VC\Tools\Llvm\bin\clang.exe') -ArgsList @('--version')
    Report-Exe -Label 'VS_LLVM_X64_CLANG' -Path (Join-Path $root 'VC\Tools\Llvm\x64\bin\clang.exe') -ArgsList @('--version')
    Report-File -Label 'VS_LIBCLANG' -Path (Join-Path $root 'VC\Tools\Llvm\bin\libclang.dll')
    Report-File -Label 'VS_X64_LIBCLANG' -Path (Join-Path $root 'VC\Tools\Llvm\x64\bin\libclang.dll')
    Report-Exe -Label 'VS_NINJA' -Path (Join-Path $root 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe') -ArgsList @('--version')
    foreach ($triplet in @('x64-windows', 'x64-windows-static')) {
        $inc = Join-Path $root ('VC\vcpkg\installed\{0}\include' -f $triplet)
        Report-File -Label ('VS_VCPKG_BOOST_' + $triplet) -Path (Join-Path $inc 'boost\version.hpp')
        Report-File -Label ('VS_VCPKG_OPENSSL_' + $triplet) -Path (Join-Path $inc 'openssl\opensslv.h')
    }
}
Write-Output 'NOTE: Paths not found here may still exist elsewhere; no tools were installed.'

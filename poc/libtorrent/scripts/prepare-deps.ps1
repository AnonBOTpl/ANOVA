param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('bootstrap', 'install')]
    [string]$Step
)
$PocRoot = Split-Path -Parent $PSScriptRoot
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}

$deps = Join-Path $PocRoot 'deps'
$vcpkg = Join-Path $deps 'vcpkg'
$downloads = Join-Path $deps 'downloads'
$cache = Join-Path $deps 'binary-cache'
$tmp = Join-Path $deps 'tmp'
foreach ($dir in @($deps, $downloads, $cache, $tmp)) {
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
}
$env:VCPKG_ROOT = $vcpkg
$env:VCPKG_DOWNLOADS = $downloads
$env:VCPKG_DEFAULT_BINARY_CACHE = $cache
$env:VCPKG_DISABLE_METRICS = '1'
$env:GIT_TERMINAL_PROMPT = '0'
$env:TEMP = $tmp
$env:TMP = $tmp

# Process-local PATH only; no setx, registry updates, or system installation.
$pf86 = ${env:ProgramFiles(x86)}
$vswhere = Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe'
if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
    $json = @(& $vswhere -all -products '*' -format json -utf8 2>&1 | ForEach-Object { [string]$_ }) -join "`n"
    $instances = @($json | ConvertFrom-Json)
    foreach ($instance in $instances) {
        $cmakeDir = Join-Path $instance.installationPath 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin'
        $ninjaDir = Join-Path $instance.installationPath 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja'
        foreach ($dir in @($cmakeDir, $ninjaDir)) {
            if (Test-Path -LiteralPath $dir -PathType Container) { $env:PATH = $dir + ';' + $env:PATH }
        }
    }
}

$commit = '9eec002df1cd109f8f104cd966a763daf9751489'
$tag = '2026.10.16'
$wheelName = 'libclang-18.1.1-py2.py3-none-win_amd64.whl'
$wheelUrl = 'https://files.pythonhosted.org/packages/0b/2d/3f480b1e1d31eb3d6de5e3ef641954e5c67430d5ac93b7fa7e07589576c7/' + $wheelName
$wheelHash = '4dd2d3b82fab35e2bf9ca717d7b63ac990a3519c7e312f19fa8e86dcc712f7fb'
$wheel = Join-Path $downloads $wheelName
$wheelExtract = Join-Path $deps 'libclang-18.1.1'
$git = (Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source

Write-Output ('STEP: {0}' -f $Step)
Write-Output ('DEPS: {0}' -f $deps)
Write-Output ('TEMP: {0}' -f $env:TEMP)
Write-Output ('VCPKG_DOWNLOADS: {0}' -f $env:VCPKG_DOWNLOADS)
Write-Output ('VCPKG_DEFAULT_BINARY_CACHE: {0}' -f $env:VCPKG_DEFAULT_BINARY_CACHE)
Write-Output 'PATH scope: current process and children only'

if ($Step -eq 'bootstrap') {
    if (-not (Test-Path -LiteralPath $vcpkg)) {
        Write-Output ('COMMAND: git clone --depth 1 --branch {0} https://github.com/microsoft/vcpkg.git {1}' -f $tag, $vcpkg)
        & $git clone --depth 1 --branch $tag 'https://github.com/microsoft/vcpkg.git' $vcpkg
        if ($LASTEXITCODE -ne 0) { throw ('git clone failed, exit {0}' -f $LASTEXITCODE) }
    } elseif (-not (Test-Path -LiteralPath (Join-Path $vcpkg '.git'))) {
        throw 'Local vcpkg directory already exists without .git; refusing to overwrite or delete it.'
    }
    $head = (& $git -C $vcpkg rev-parse HEAD | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $head -ne $commit) { throw ('Unexpected vcpkg commit: {0}' -f $head) }
    Write-Output ('VCPKG_HEAD: {0}' -f $head)
    $bootstrap = Join-Path $vcpkg 'bootstrap-vcpkg.bat'
    Write-Output 'COMMAND: bootstrap-vcpkg.bat -disableMetrics'
    & $bootstrap -disableMetrics
    if ($LASTEXITCODE -ne 0) { throw ('vcpkg bootstrap failed, exit {0}' -f $LASTEXITCODE) }
    $vcpkgExe = Join-Path $vcpkg 'vcpkg.exe'
    & $vcpkgExe version --disable-metrics
    if ($LASTEXITCODE -ne 0) { throw ('vcpkg version failed, exit {0}' -f $LASTEXITCODE) }

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    if (-not (Test-Path -LiteralPath $wheel -PathType Leaf)) {
        Write-Output ('DOWNLOAD: {0}' -f $wheelUrl)
        Invoke-WebRequest -UseBasicParsing -Uri $wheelUrl -OutFile $wheel
    }
    $actual = (Get-FileHash -LiteralPath $wheel -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output ('WHEEL_SHA256: {0}' -f $actual)
    if ($actual -ne $wheelHash) { throw 'libclang wheel SHA-256 mismatch; refusing to extract or delete it.' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    if (-not (Test-Path -LiteralPath $wheelExtract)) {
        [System.IO.Compression.ZipFile]::ExtractToDirectory($wheel, $wheelExtract)
    }
    $dlls = @(Get-ChildItem -LiteralPath $wheelExtract -Filter libclang.dll -File -Recurse)
    if ($dlls.Count -ne 1) { throw ('Expected one libclang.dll; found {0}' -f $dlls.Count) }
    foreach ($dll in $dlls) {
        Write-Output ('LIBCLANG_DLL: {0}; file_version={1}' -f $dll.FullName, $dll.VersionInfo.FileVersion)
    }
    Write-Output 'BOOTSTRAP_RESULT: SUCCESS'
} else {
    $vcpkgExe = Join-Path $vcpkg 'vcpkg.exe'
    if (-not (Test-Path -LiteralPath $vcpkgExe -PathType Leaf)) { throw 'vcpkg.exe missing; complete bootstrap first.' }
    $head = (& $git -C $vcpkg rev-parse HEAD | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $head -ne $commit) { throw ('Unexpected vcpkg commit: {0}' -f $head) }
    Write-Output ('VCPKG_HEAD: {0}' -f $head)
    Write-Output 'COMMAND: vcpkg install libtorrent[core]:x64-windows-static-md --disable-metrics'
    Push-Location $vcpkg
    try {
        & $vcpkgExe install 'libtorrent[core]:x64-windows-static-md' --disable-metrics
        if ($LASTEXITCODE -ne 0) { throw ('vcpkg install failed, exit {0}' -f $LASTEXITCODE) }
        Write-Output 'COMMAND: vcpkg list --disable-metrics'
        & $vcpkgExe list --disable-metrics
        if ($LASTEXITCODE -ne 0) { throw ('vcpkg list failed, exit {0}' -f $LASTEXITCODE) }
    } finally { Pop-Location }
    Write-Output 'VCPKG_INSTALL_RESULT: SUCCESS'
}

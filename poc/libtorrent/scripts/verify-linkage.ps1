$PocRoot = Split-Path -Parent $PSScriptRoot
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
$exe = Join-Path $PocRoot 'deps\cargo-target\release\poc-libtorrent.exe'
$pocLock = Join-Path $PocRoot 'Cargo.lock'
$upstreamLock = Join-Path $PocRoot 'deps\rsbtd\Cargo.lock'
$buildRoot = Join-Path $PocRoot 'deps\cargo-target\release\build'
foreach ($f in @($exe, $pocLock, $upstreamLock)) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw ('Required file missing: {0}' -f $f) }
}
$dumpbin = (Get-Command dumpbin.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
Write-Output ('DUMPBIN: {0}' -f $dumpbin)
Write-Output ('COMMAND: dumpbin /nologo /dependents "{0}"' -f $exe)
& $dumpbin /nologo /dependents $exe
if ($LASTEXITCODE -ne 0) { throw ('dumpbin failed, exit {0}' -f $LASTEXITCODE) }
foreach ($item in @(
    @{ Name = 'POC_EXE_SHA256'; Path = $exe },
    @{ Name = 'POC_CARGO_LOCK_SHA256'; Path = $pocLock },
    @{ Name = 'UPSTREAM_CARGO_LOCK_SHA256'; Path = $upstreamLock }
)) {
    $digest = (Get-FileHash -LiteralPath $item.Path -Algorithm SHA256).Hash
    Write-Output ('{0}: {1}' -f $item.Name, $digest)
    Write-Output ('{0}_PATH: {1}' -f $item.Name, $item.Path)
}
$seen = 0
foreach ($dir in Get-ChildItem -LiteralPath $buildRoot -Directory -Filter 'libctorrent-sys-*') {
    $file = Join-Path $dir.FullName 'out\ctorrent\build\compile_commands.json'
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { continue }
    $commands = @()
    foreach ($entry in (Get-Content -LiteralPath $file -Raw | ConvertFrom-Json)) { $commands += $entry }
    $md = @($commands | Where-Object { $_.command -match '(?i)(^|\s)[/-]MD(\s|$)' }).Count
    $mt = @($commands | Where-Object { $_.command -match '(?i)(^|\s)[/-]MT(\s|$)' }).Count
    Write-Output ('SHIM_COMPILE_COMMANDS: {0}' -f $file)
    Write-Output ('SHIM_COUNTS: total={0}; MD={1}; MT={2}' -f $commands.Count, $md, $mt)
    if ($commands.Count -ne 16 -or $md -ne $commands.Count -or $mt -ne 0) { throw ('Unexpected shim CRT configuration in {0}' -f $file) }
    $seen++
}
if ($seen -lt 2) { throw ('Expected upstream and PoC shim compile commands; found {0}' -f $seen) }
Write-Output 'LINKAGE_INSPECTION_RESULT: SUCCESS'

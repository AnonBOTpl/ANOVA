$PocRoot = Split-Path -Parent $PSScriptRoot
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
$repo = Join-Path $PocRoot 'deps\rsbtd'
$pin = '78276783364f004182f50db6a5ec6115f5ebcb8b'
$git = (Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$env:GIT_TERMINAL_PROMPT = '0'
$env:TEMP = Join-Path $PocRoot 'deps\tmp'
$env:TMP = $env:TEMP
if (-not (Test-Path -LiteralPath $repo)) {
    Write-Output ('COMMAND: git clone --filter=blob:none --no-checkout https://github.com/namazso/rsbtd.git {0}' -f $repo)
    & $git clone --filter=blob:none --no-checkout 'https://github.com/namazso/rsbtd.git' $repo
    if ($LASTEXITCODE -ne 0) { throw ('git clone failed, exit {0}' -f $LASTEXITCODE) }
    Write-Output ('COMMAND: git -C {0} checkout --detach {1}' -f $repo, $pin)
    & $git -C $repo checkout --detach $pin
    if ($LASTEXITCODE -ne 0) { throw ('git checkout failed, exit {0}' -f $LASTEXITCODE) }
} elseif (-not (Test-Path -LiteralPath (Join-Path $repo '.git'))) {
    throw 'Repository destination already exists without .git; refusing to overwrite or delete it.'
}
$head = (& $git -C $repo rev-parse HEAD | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $head -ne $pin) { throw ('Unexpected rsbtd HEAD: {0}' -f $head) }
Write-Output ('RSBTD_HEAD: {0}' -f $head)
Write-Output 'COMMAND: git submodule status vendor/libtorrent (read-only; no submodule update)'
& $git -C $repo submodule status 'vendor/libtorrent'
if ($LASTEXITCODE -ne 0) { throw ('git submodule status failed, exit {0}' -f $LASTEXITCODE) }
Write-Output 'CLONE_RESULT: SUCCESS'

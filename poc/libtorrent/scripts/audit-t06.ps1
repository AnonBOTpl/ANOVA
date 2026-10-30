$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}
$base = Split-Path -Parent $PSScriptRoot
$repo = Join-Path $base 'deps\rsbtd'
$patch = Join-Path $base 'patches\rsbtd-peer-class-filter.patch'
$prefix = Join-Path $base 'deps\vcpkg\installed\x64-windows-static-md'
$git = (Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
Write-Output 'COMMAND: git -C deps\rsbtd rev-parse HEAD'
$head = (& $git -C $repo rev-parse HEAD | Out-String).Trim()
if ($LASTEXITCODE -ne 0) { throw 'git rev-parse failed' }
Write-Output ('T06_RSB_H EAD: {0}' -f $head).Replace('H EAD','HEAD')
if ($head -ne '78276783364f004182f50db6a5ec6115f5ebcb8b') { throw 'Unexpected rsbtd commit' }
Write-Output 'COMMAND: git show HEAD:rbtorrent/src/session.rs | Select-String set_peer_class_filter'
$source = & $git -C $repo show HEAD:rbtorrent/src/session.rs
if ($LASTEXITCODE -ne 0) { throw 'git show session.rs failed' }
$matches = @($source | Select-String -SimpleMatch 'set_peer_class_filter')
Write-Output ('T06_UPSTREAM_RUST_PEER_CLASS_FILTER_MATCHES: {0}' -f $matches.Count)
if ($matches.Count -ne 0) { throw 'Pinned upstream unexpectedly has Rust peer-class setter' }
Write-Output 'COMMAND: Select-String ct_session.h ct_session_set_peer_class_filter'
$shim = Select-String -LiteralPath (Join-Path $repo 'libctorrent\include\ctorrent\ct_session.h') -Pattern 'void ct_session_set_peer_class_filter' -SimpleMatch
if ($null -eq $shim) { throw 'Expected C shim not found' }
Write-Output ('T06_C_SHIM: line={0}; {1}' -f $shim.LineNumber, $shim.Line.Trim())
Write-Output 'COMMAND: Select-String patched session.rs pub fn set_peer_class_filter'
$patched = Select-String -LiteralPath (Join-Path $repo 'rbtorrent\src\session.rs') -Pattern 'pub fn set_peer_class_filter' -SimpleMatch
if ($null -eq $patched) { throw 'Local Rust wrapper missing' }
Write-Output ('T06_LOCAL_RUST_WRAPPER: line={0}; {1}' -f $patched.LineNumber, $patched.Line.Trim())
Write-Output 'COMMAND: git status --porcelain -- rbtorrent/src/session.rs'
$status = (& $git -C $repo status --porcelain -- rbtorrent/src/session.rs | Out-String).TrimEnd()
if ($LASTEXITCODE -ne 0) { throw 'git status failed' }
Write-Output ('T06_GIT_STATUS: {0}' -f $status)
if ($status -notmatch 'M\s+rbtorrent/src/session\.rs') { throw 'Expected local Git modification not visible' }
Write-Output 'COMMAND: git apply --reverse --check patches\rsbtd-peer-class-filter.patch'
& $git -C $repo apply --reverse --check $patch
$code = $LASTEXITCODE
Write-Output ('T06_PATCH_REVERSE_CHECK_EXIT: {0}' -f $code)
if ($code -ne 0) { throw 'Patch reverse check failed' }
Write-Output 'COMMAND: git show HEAD:rbtorrent/src/alerts/mod.rs and generated.rs | Select-String MetadataReceived'
$typed = & $git -C $repo show HEAD:rbtorrent/src/alerts/mod.rs
if ($LASTEXITCODE -ne 0) { throw 'git show alerts/mod.rs failed' }
$typedMatches = @($typed | Select-String -Pattern '^\s*MetadataReceived\s*[\(\{,]')
$generated = & $git -C $repo show HEAD:rbtorrent/src/alerts/generated.rs
if ($LASTEXITCODE -ne 0) { throw 'git show alerts/generated.rs failed' }
$typeMatches = @($generated | Select-String -SimpleMatch 'MetadataReceived =')
Write-Output ('T06_METADATA_RECEIVED_TYPED_VARIANT_MATCHES: {0}' -f $typedMatches.Count)
Write-Output ('T06_METADATA_RECEIVED_ALERTTYPE_MATCHES: {0}' -f $typeMatches.Count)
if ($typedMatches.Count -ne 0 -or $typeMatches.Count -lt 1) { throw 'Metadata alert source inspection differs from expectation' }
Write-Output 'COMMAND: Select-String deps\rsbtd\Cargo.toml license'
$license = Select-String -LiteralPath (Join-Path $repo 'Cargo.toml') -Pattern '^license = "MPL-2\.0"$'
if ($null -eq $license) { throw 'Expected MPL license declaration missing' }
Write-Output ('T06_RSB_LICENSE: {0}' -f $license.Line.Trim())
Write-Output 'COMMAND: Select-String installed\share\libtorrent\copyright redistribution'
$copyright = Select-String -LiteralPath (Join-Path $prefix 'share\libtorrent\copyright') -Pattern 'Neither the name of the author nor the names of its' -SimpleMatch
if ($null -eq $copyright) { throw 'Expected libtorrent license clause missing' }
Write-Output ('T06_LIBTORRENT_LICENSE_CLAUSE: {0}' -f $copyright.Line.Trim())
foreach ($rel in @('Cargo.lock', 'locks\Cargo.t0.2.lock', 'patches\rsbtd-peer-class-filter.patch')) {
    $path = Join-Path $base $rel
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    Write-Output ('T06_SHA256: file={0}; hash={1}' -f $rel, $hash)
}
Write-Output 'T06_AUDIT_RESULT: SUCCESS'

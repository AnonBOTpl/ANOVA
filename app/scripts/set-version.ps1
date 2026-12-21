# Sets the ANOVA version in every file that carries it, so a release bump
# cannot leave them out of sync. The version lives in:
#   app/src-tauri/tauri.conf.json  (installer / window metadata)
#   app/package.json               (frontend; the UI reads it from here)
#   app/package-lock.json          (project version, two fields)
#   app/Cargo.toml                 ([workspace.package], crates inherit it)
#   app/Cargo.lock                 (workspace crate entries; cargo runs --locked)
# Usage: .\app\scripts\set-version.ps1 0.9.0
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Version
)
$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $OutputEncoding = [Console]::OutputEncoding } catch {}

if ($Version -notmatch '^\d+\.\d+\.\d+$') {
    throw ('Version must be X.Y.Z (Semantic Versioning), got: {0}' -f $Version)
}

$AppRoot = Split-Path -Parent $PSScriptRoot

# Replaces the first match of $Pattern in $Path, keeping the surrounding
# text from the capture groups, and reports old -> new.
function Update-VersionField {
    param([string]$Path, [string]$Pattern, [string]$Label, [switch]$All)
    $text = [System.IO.File]::ReadAllText($Path)
    $match = [regex]::Match($text, $Pattern)
    if (-not $match.Success) { throw ('Version field not found in {0}' -f $Path) }
    $old = $match.Groups[2].Value
    $replacement = '${1}' + $Version + '${3}'
    $updated = if ($All) { [regex]::Replace($text, $Pattern, $replacement) }
               else { [regex]::Replace($text, $Pattern, $replacement, 1) }
    if ($updated -ne $text) {
        [System.IO.File]::WriteAllText($Path, $updated, [System.Text.UTF8Encoding]::new($false))
    }
    Write-Host ('{0}: {1} -> {2}' -f $Label, $old, $Version)
}

$jsonVersion = '("version"\s*:\s*")([^"]+)(")'
Update-VersionField (Join-Path $AppRoot 'src-tauri\tauri.conf.json') $jsonVersion 'tauri.conf.json'
Update-VersionField (Join-Path $AppRoot 'package.json') $jsonVersion 'package.json'
# package-lock.json carries the project version twice: top level and the
# root package entry. Both sit next to the project name.
Update-VersionField (Join-Path $AppRoot 'package-lock.json') '("name"\s*:\s*"anova",\s*"version"\s*:\s*")([^"]+)(")' 'package-lock.json (both fields)' -All
Update-VersionField (Join-Path $AppRoot 'Cargo.toml') '(?m)^(version\s*=\s*")([^"]+)(")' 'Cargo.toml [workspace.package]'
# Cargo.lock lists each workspace crate with its version; cargo is always
# invoked with --locked here, so the lock must move with the bump.
Update-VersionField (Join-Path $AppRoot 'Cargo.lock') '(?m)(name = "(?:anon-engine-core|anon-engine-libtorrent|anova)"\r?\nversion = ")([^"]+)(")' 'Cargo.lock (workspace crates)' -All

Write-Host ('ANOVA version set to {0}. Remember CHANGELOG.md and the git tag v{0}.' -f $Version)

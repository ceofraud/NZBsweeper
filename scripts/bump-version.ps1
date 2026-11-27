# Raises the patch number of the app version by one (0.1.4 -> 0.1.5) in the working tree, as
# scripts/bump-version.sh does for deploy.sh: Cargo.toml ([workspace.package]), the workspace crates in
# Cargo.lock, and the release in the Linux AppStream metadata (with today's date). Returns the new version.
# Used by deploy.ps1, which needs nothing but Podman, so it doesn't call the bash script.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$utf8 = New-Object System.Text.UTF8Encoding $false

function Edit-File([string]$Path, [scriptblock]$Change) {
    $full = Join-Path $root $Path
    $text = [IO.File]::ReadAllText($full, $utf8)
    [IO.File]::WriteAllText($full, (& $Change $text), $utf8)
}

$toml = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'), $utf8)
$m = [regex]::Match($toml, '(?m)^version = "(\d+)\.(\d+)\.(\d+)"')
if (-not $m.Success) { throw 'bump-version: no x.y.z version in Cargo.toml' }
$old = "$($m.Groups[1].Value).$($m.Groups[2].Value).$($m.Groups[3].Value)"
$new = "$($m.Groups[1].Value).$($m.Groups[2].Value).$([int]$m.Groups[3].Value + 1)"
$oldPattern = [regex]::Escape($old)

# Only the version text changes, so CRLF line endings stay as they are.
Edit-File 'Cargo.toml' { param($t) ([regex]"(?m)^version = `"$oldPattern`"").Replace($t, "version = `"$new`"", 1) }
Edit-File 'Cargo.lock' { param($t) [regex]::Replace($t, "(?m)(^name = `"sweeper-[^`"]*`"\r?\nversion = `")$oldPattern`"", "`${1}$new`"") }
$today = Get-Date -Format 'yyyy-MM-dd'
Edit-File 'packaging\linux\com.ceofraud.nzbsweeper.metainfo.xml' {
    param($t) ([regex]'<release version="[^"]*" date="[^"]*"').Replace($t, "<release version=`"$new`" date=`"$today`"", 1)
}
$new

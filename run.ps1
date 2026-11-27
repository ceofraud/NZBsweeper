# Compiles the egui app in a Podman container (cross-compiled to Windows with MinGW-w64, see
# scripts\container.ps1), unpacks it into build\NZBsweeper and launches it, quitting any running
# instance first. The build is the portable package, so par2 and 7-Zip are bundled next to the exe.
# Extra arguments are passed to the app, e.g. .\run.ps1 some.nzb
# The SwiftUI app is macOS only (./run.sh -swift), so there is no -swift switch here.
# Run with: powershell -ExecutionPolicy Bypass -File .\run.ps1 [file.nzb | link ...]
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
. "$PSScriptRoot\scripts\container.ps1"

$Work = Join-Path $PSScriptRoot 'build'
$App = Join-Path $Work 'NZBsweeper'
$Packages = Join-Path $Work 'packages'
$exe = Join-Path $App 'nzbsweeper.exe'

# Quit a running instance first: it holds a lock on the exe that is replaced below.
$running = @(Get-Process -Name nzbsweeper -ErrorAction SilentlyContinue)
if ($running) {
    Write-Host 'Quitting running NZBsweeper...'
    foreach ($p in $running) { [void]$p.CloseMainWindow() }
    $running | Wait-Process -Timeout 5 -ErrorAction SilentlyContinue
    Get-Process -Name nzbsweeper -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 300
}

Remove-Item -Recurse -Force $Packages -ErrorAction SilentlyContinue
Invoke-InContainer 'windows' './scripts/package-windows-cross.sh' $Packages

$zip = Get-ChildItem $Packages -Filter '*-windows-x64-portable.zip' | Select-Object -First 1
if (-not $zip) { throw 'the container build left no portable zip' }
Remove-Item -Recurse -Force $App -ErrorAction SilentlyContinue
Expand-Archive $zip.FullName $App

# Files are resolved to absolute paths; links (scheme://...) pass through as they are.
$appArgs = foreach ($a in $args) {
    if ($a -match '://') { $a }
    elseif (Test-Path -LiteralPath $a) { (Resolve-Path -LiteralPath $a).Path }
    else { $a }
}

if ($appArgs) { Start-Process -FilePath $exe -ArgumentList $appArgs } else { Start-Process -FilePath $exe }
Write-Host "Launched $exe"

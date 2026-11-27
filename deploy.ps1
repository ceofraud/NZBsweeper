# Builds the release packages into dist\, compiling in a Podman container (nothing but Podman is needed
# on this machine; see scripts\container.ps1).
#   windows  NZBsweeper-<v>-windows-x64-portable.zip, cross-compiled with MinGW-w64 in the container
#            (scripts/package-windows-cross.sh). The Inno Setup installer needs Windows tools and is not built.
#   linux    nzbsweeper_<v>-1_<arch>.deb and NZBsweeper-<v>-<arch>.AppImage per architecture via
#            scripts/package-linux.sh, in the container on this machine's architecture;
#            the other architecture is cross-compiled.
#   macos    needs a Mac: skipped here (run ./deploy.sh macos there).
#
# Every deploy first raises the patch version by one (scripts\bump-version.ps1: 0.1.4 -> 0.1.5); the next
# commit takes that version instead of raising it again (.githooks/pre-commit).
#
# Usage: .\deploy.ps1 [macos] [linux] [windows]      (no arguments: windows and linux)
# Environment:
#   LINUX_ARCHS   Linux architectures (default "arm64 amd64")
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
. "$PSScriptRoot\scripts\container.ps1"

$Dist = Join-Path $PSScriptRoot 'dist'

function Write-Step([string]$Text) { Write-Host "`n==> $Text" }

function Build-Macos {
    Write-Step 'macOS: skipped (needs a Mac)'
}

function Build-Linux {
    $native = Get-NativeArch
    $archs = if ($env:LINUX_ARCHS) { $env:LINUX_ARCHS } else { 'arm64 amd64' }
    foreach ($arch in $archs -split '\s+' | Where-Object { $_ }) {
        switch ($arch) {
            { $_ -in 'arm64', 'aarch64' } { $arch = 'aarch64' }
            { $_ -in 'amd64', 'x86_64' } { $arch = 'x86_64' }
            default { throw "unknown Linux architecture '$arch' (use arm64 or amd64)" }
        }
        $note = if ($arch -eq $native) { '' } else { ', cross-compiled' }
        Write-Step "Linux ($arch, in podman$note)"
        Invoke-InContainer "linux-$arch" "LINUX_ARCH=$arch ./scripts/package-linux.sh" $Dist
    }
}

function Build-Windows {
    Write-Step 'Windows (cross-compiled in podman)'
    Invoke-InContainer 'windows' './scripts/package-windows-cross.sh' $Dist
}

$targets = @($args)
if (-not $targets) { $targets = 'windows', 'linux' }
foreach ($t in $targets) {
    if ($t -notin 'macos', 'linux', 'windows') { throw "unknown platform '$t' (use macos, linux or windows)" }
}

Write-Step "Version $(& "$PSScriptRoot\scripts\bump-version.ps1")"
New-Item -ItemType Directory -Force $Dist | Out-Null
foreach ($t in $targets) { & "Build-$((Get-Culture).TextInfo.ToTitleCase($t))" }

Write-Step "Packages in ${Dist}:"
Get-ChildItem $Dist | Format-Table Name, @{ n = 'Size'; e = { '{0:N1} MB' -f ($_.Length / 1MB) } } -AutoSize

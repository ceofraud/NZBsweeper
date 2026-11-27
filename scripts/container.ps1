# Shared by deploy.ps1 and run.ps1 (dot-sourced): compiles in a Podman container, so the only tools
# needed on the Windows machine are Podman and PowerShell.

$script:Image = 'nzbsweeper-build'
$script:RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

# The machine's own architecture as Linux names it. The container runs on it, because rustc crashes
# under QEMU's x86-64 emulation; other targets are cross-compiled.
function Get-NativeArch {
    switch ($env:PROCESSOR_ARCHITECTURE) {
        'AMD64' { return 'x86_64' }
        'ARM64' { return 'aarch64' }
        default { throw "unsupported machine $($env:PROCESSOR_ARCHITECTURE)" }
    }
}

# How Podman is reached: 'windows' (podman.exe talking to its machine) or 'wsl' (the Linux podman inside
# the machine's WSL distro, run as root). Set by Assert-Podman.
$script:PodmanMode = $null
$script:WslDistro = 'podman-machine-default'

# Uses podman.exe when it runs and reaches its Linux VM. When Windows will not start podman.exe (Smart App
# Control blocks unsigned programs, such as the one from Chocolatey's podman-cli package) or it is not
# installed, falls back to the podman inside the Podman machine's WSL distro, which Smart App Control does
# not check. As root there: the rootless user's runtime folder only exists after podman machine start.
# Root has its own images and volumes, so the first build that way starts from scratch.
function Assert-Podman {
    if ($script:PodmanMode) { return }
    $reason = 'Podman is not installed'
    if (Get-Command podman -ErrorAction SilentlyContinue) {
        $blocked = $false
        try { podman info *> $null } catch { $blocked = $true }
        if (-not $blocked) {
            if ($LASTEXITCODE -ne 0) {
                throw 'Podman cannot reach its Linux VM. Run: podman machine init (once), then: podman machine start'
            }
            $script:PodmanMode = 'windows'
            return
        }
        $reason = "Windows would not start $((Get-Command podman).Source) (most likely Smart App Control blocking an unsigned program)"
    }
    if (Get-Command wsl.exe -ErrorAction SilentlyContinue) {
        try { wsl.exe -d $script:WslDistro -u root --exec podman info *> $null } catch {}
        if ($LASTEXITCODE -eq 0) {
            Write-Host "$reason; using the podman inside the WSL distro $script:WslDistro instead."
            $script:PodmanMode = 'wsl'
            return
        }
    }
    throw "$reason, and there is no WSL distro $script:WslDistro with podman to fall back to. " +
        'Install the signed Podman: winget install RedHat.Podman, then: podman machine init'
}

# Runs podman the way Assert-Podman chose. The callers check $LASTEXITCODE: with the scripts' 'Stop',
# Windows PowerShell would turn podman's progress on stderr into an error once it is redirected.
function Invoke-Podman([string[]]$Arguments) {
    $ErrorActionPreference = 'Continue'
    if ($script:PodmanMode -eq 'wsl') {
        & wsl.exe -d $script:WslDistro -u root --exec podman @Arguments
    } else {
        & podman @Arguments
    }
}

# A Windows path as podman sees it: unchanged for podman.exe, C:\a\b as /mnt/c/a/b inside WSL.
function ConvertTo-PodmanPath([string]$Path) {
    if ($script:PodmanMode -ne 'wsl') { return $Path }
    if ($Path -notmatch '^([A-Za-z]):\\?(.*)$') { throw "cannot reach $Path from WSL" }
    return "/mnt/$($Matches[1].ToLower())/$($Matches[2].TrimEnd('\') -replace '\\', '/')"
}

# Invoke-InContainer <name> <command> <outDir>: runs <command> in the build image on a copy of the
# sources (mounted read-only, so the host's target\ and dist\ stay untouched) and copies the files the
# command leaves in dist/ to <outDir>. The target folder and cargo's registry are named volumes, so
# later runs are incremental.
function Invoke-InContainer([string]$Name, [string]$Command, [string]$OutDir) {
    Assert-Podman
    $platform = if ((Get-NativeArch) -eq 'aarch64') { 'linux/arm64' } else { 'linux/amd64' }
    New-Item -ItemType Directory -Force $OutDir | Out-Null
    $tmp = Join-Path ([IO.Path]::GetTempPath()) "nzbsweeper-$Name-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    try {
        # The image build's log is only shown when it fails.
        $scripts = Join-Path $script:RepoRoot 'scripts'
        $log = Invoke-Podman @('build', '--platform', $platform, '-t', $script:Image,
            '-f', (ConvertTo-PodmanPath (Join-Path $scripts 'build-linux.Containerfile')), (ConvertTo-PodmanPath $scripts)) 2>&1
        if ($LASTEXITCODE -ne 0) { $log | ForEach-Object { "$_" } | Out-Host; throw "building the $script:Image image failed" }

        # Git for Windows may have checked the scripts out with CRLF; strip them in the container's copy.
        $inner = @"
set -euo pipefail
tar -C /src --exclude=./target --exclude=./dist --exclude=./build --exclude=./.build --exclude=./re --exclude=./temp --exclude=./.git -cf - . | tar -C /work -xf -
cd /work && rm -rf dist
find scripts packaging -type f \( -name '*.sh' -o -name '*.desktop' \) -exec sed -i 's/\r$//' {} +
$Command
cp dist/* /out/
"@ -replace "`r`n", "`n"
        # The sources are copied without .git, so the host's commit goes in for the about dialog.
        $commit = git -C $script:RepoRoot rev-parse --short HEAD 2>$null
        if (-not $commit) { $commit = 'unknown' }
        $src = ConvertTo-PodmanPath $script:RepoRoot
        $out = ConvertTo-PodmanPath $tmp
        Invoke-Podman @('run', '--rm', '--platform', $platform, '-e', "NZBSWEEPER_COMMIT=$commit",
            '-v', "${src}:/src:ro", '-v', "${out}:/out",
            '-v', "nzbsweeper-target-${Name}:/work/target", '-v', 'nzbsweeper-cargo-registry:/usr/local/cargo/registry',
            $script:Image, 'bash', '-c', $inner)
        if ($LASTEXITCODE -ne 0) { throw "the build in the container failed with exit code $LASTEXITCODE" }
        Copy-Item (Join-Path $tmp '*') $OutDir -Force
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
}

# Builds the Windows installer and a portable zip into dist\:
#   NZBsweeper-<version>-windows-x64-setup.exe  (Inno Setup 6; bundles par2cmdline-turbo and 7-Zip)
#   NZBsweeper-<version>-windows-x64-portable.zip
# Needs Rust (MSVC) and Inno Setup 6 (winget install JRSoftware.InnoSetup, or choco install innosetup).
# Downloads are checked against pinned SHA-256 sums and cached in target\packaging\downloads.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Set-Location (Join-Path $PSScriptRoot '..')
$Root = (Get-Location).Path

$Version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$Tools = @{
    Par2       = @{ Url = 'https://github.com/animetosho/par2cmdline-turbo/releases/download/v1.5.0/par2cmdline-turbo-1.5.0-win-x64.zip'
                    Sha = '873a6f25822415f432224cc6f734407ca2732004184e002960fc68ed1e99c5d7' }
    Par2Copying = @{ Url = 'https://raw.githubusercontent.com/animetosho/par2cmdline-turbo/v1.5.0/COPYING'
                    Sha = 'edaef632cbb643e4e7a221717a6c441a4c1a7c918e6e4d56debc3d8739b233f6' }
    SevenZip   = @{ Url = 'https://github.com/ip7z/7zip/releases/download/26.05/7z2605-x64.exe'
                    Sha = 'fd99e86f57d8f429ef5ed045bf98315af962e2309b0f1ba87a147a44c71647d0' }
    SevenZipR  = @{ Url = 'https://github.com/ip7z/7zip/releases/download/26.05/7zr.exe'
                    Sha = '9bf582b894dfa665f852d7e9112b02290a1c303c2d95a21fcdc41ffcb03143b7' }
}

$Work = Join-Path $Root 'target\packaging\windows'
$Downloads = Join-Path $Root 'target\packaging\downloads'
$Stage = Join-Path $Work 'stage'
$Dist = Join-Path $Root 'dist'
New-Item -ItemType Directory -Force $Work, $Downloads, $Dist | Out-Null

function Invoke-Checked([string]$File, [string[]]$Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File $Arguments failed with exit code $LASTEXITCODE" }
}

# Downloads once into $Downloads, verifies the SHA-256 and returns the path.
function Get-Pinned($Tool) {
    $file = Join-Path $Downloads ([IO.Path]::GetFileName($Tool.Url))
    if (-not (Test-Path $file) -or (Get-FileHash $file -Algorithm SHA256).Hash -ne $Tool.Sha) {
        Invoke-WebRequest -Uri $Tool.Url -OutFile "$file.part"
        $hash = (Get-FileHash "$file.part" -Algorithm SHA256).Hash
        if ($hash -ne $Tool.Sha) { throw "checksum mismatch for $($Tool.Url): $hash" }
        Move-Item -Force "$file.part" $file
    }
    return $file
}

Write-Host "==> Building nzbsweeper $Version"
Invoke-Checked cargo @('build', '--release', '--locked', '-p', 'sweeper-desktop')
$TargetDir = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory

Write-Host '==> Staging'
Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$Stage\tools", "$Stage\licenses" | Out-Null
Copy-Item (Join-Path $TargetDir 'release\nzbsweeper.exe') $Stage

$par2Dir = Join-Path $Work 'par2'
Remove-Item -Recurse -Force $par2Dir -ErrorAction SilentlyContinue
Expand-Archive (Get-Pinned $Tools.Par2) $par2Dir
Copy-Item "$par2Dir\par2.exe" "$Stage\tools\"
Copy-Item (Get-Pinned $Tools.Par2Copying) "$Stage\licenses\par2cmdline-turbo-COPYING.txt"

# The 7-Zip installer is a 7z self-extracting archive; 7zr.exe unpacks the console version from it.
# 7z.exe needs 7z.dll for RAR and most other formats (the standalone 7za.exe has no RAR support).
$sevenDir = Join-Path $Work '7zip'
Remove-Item -Recurse -Force $sevenDir -ErrorAction SilentlyContinue
Invoke-Checked (Get-Pinned $Tools.SevenZipR) @('x', '-y', "-o$sevenDir", (Get-Pinned $Tools.SevenZip), '7z.exe', '7z.dll', 'License.txt') | Out-Null
Copy-Item "$sevenDir\7z.exe", "$sevenDir\7z.dll" "$Stage\tools\"
Copy-Item "$sevenDir\License.txt" "$Stage\licenses\7-Zip-License.txt"

@"
NZBsweeper bundles these tools in the tools folder:
- par2cmdline-turbo 1.5.0 (GPL-2.0-or-later), source: https://github.com/animetosho/par2cmdline-turbo/tree/v1.5.0
- 7-Zip 26.05 (GNU LGPL with the unRAR restriction), source: https://github.com/ip7z/7zip/releases/tag/26.05
"@ | Set-Content -Encoding utf8 "$Stage\licenses\README.txt"

Write-Host '==> Checking that the app finds its bundled tools'
# The release build is a GUI app without a console: read --version from a redirected stdout.
$versionFile = Join-Path $Work 'version.txt'
Start-Process -FilePath "$Stage\nzbsweeper.exe" -ArgumentList '--version' -Wait -NoNewWindow -RedirectStandardOutput $versionFile
$versionText = Get-Content -Raw $versionFile
Write-Host $versionText
if ($versionText -notmatch 'par2: .*\\tools\\par2\.exe' -or $versionText -notmatch '7-Zip: .*\\tools\\7z\.exe') {
    throw 'nzbsweeper.exe does not find the bundled tools'
}

Write-Host '==> Installer'
$iscc = @(
    (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source,
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found: winget install JRSoftware.InnoSetup (or choco install innosetup)' }
Invoke-Checked $iscc @('/Q', "/DAppVersion=$Version", "/DSourceDir=$Stage", "/DOutputDir=$Dist", 'packaging\windows\nzbsweeper.iss')

Write-Host '==> Portable zip'
$zip = Join-Path $Dist "NZBsweeper-$Version-windows-x64-portable.zip"
Remove-Item -Force $zip -ErrorAction SilentlyContinue
Compress-Archive -Path "$Stage\*" -DestinationPath $zip

Write-Host 'Built:'
Get-ChildItem $Dist | ForEach-Object { Write-Host "  $($_.Name)" }

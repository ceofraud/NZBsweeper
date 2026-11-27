#!/usr/bin/env bash
# Cross-compiles nzbsweeper.exe on Linux with MinGW-w64 (x86_64-pc-windows-gnu) and builds
#   dist/NZBsweeper-<version>-windows-x64-portable.zip   (bundles par2cmdline-turbo and 7-Zip)
# the same layout as scripts/package-windows.ps1. The Inno Setup installer needs Windows; build it there.
# Needs: rustup target add x86_64-pc-windows-gnu, mingw-w64, zip. deploy.sh runs this in a container.
# Downloads are checked against pinned SHA-256 sums (as in package-windows.ps1) and cached in
# target/packaging/downloads.
set -euo pipefail
cd "$(dirname "$0")/.."

# Only up to the closing quote: a Windows checkout has CRLF line endings, and a trailing \r would end up in
# the file names.
VERSION="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
TARGET=x86_64-pc-windows-gnu
PAR2_URL=https://github.com/animetosho/par2cmdline-turbo/releases/download/v1.5.0/par2cmdline-turbo-1.5.0-win-x64.zip
PAR2_SHA=873a6f25822415f432224cc6f734407ca2732004184e002960fc68ed1e99c5d7
PAR2_COPYING_URL=https://raw.githubusercontent.com/animetosho/par2cmdline-turbo/v1.5.0/COPYING
PAR2_COPYING_SHA=edaef632cbb643e4e7a221717a6c441a4c1a7c918e6e4d56debc3d8739b233f6
SEVENZIP_URL=https://github.com/ip7z/7zip/releases/download/26.05/7z2605-x64.exe
SEVENZIP_SHA=fd99e86f57d8f429ef5ed045bf98315af962e2309b0f1ba87a147a44c71647d0
# A Linux 7zz for this machine, to unpack the Windows 7-Zip installer (a 7z self-extracting archive).
case "$(uname -m)" in
  x86_64)  SEVENZIP_HOST=7z2605-linux-x64.tar.xz
           SEVENZIP_HOST_SHA=22cf82fcc6eb7474f1d5bb4f02c0f8ebd573a718089d6833dc30f8350a3b232e ;;
  aarch64) SEVENZIP_HOST=7z2605-linux-arm64.tar.xz
           SEVENZIP_HOST_SHA=0b71f6cfc34669b3bf69f2347efd3429f77020665003a13b9cdc53b784270421 ;;
  *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

WORK="target/packaging/windows-cross"
DOWNLOADS="target/packaging/downloads"
DIST="dist"
STAGE="$WORK/stage"
mkdir -p "$WORK" "$DOWNLOADS" "$DIST"

# fetch <url> <sha256>: downloads once into $DOWNLOADS and prints the path.
fetch() {
  local file="$DOWNLOADS/$(basename "$1")"
  if [[ ! -f "$file" ]] || ! echo "$2  $file" | sha256sum --check --status; then
    curl -fsSL --retry 3 -o "$file.part" "$1"
    echo "$2  $file.part" | sha256sum --check --quiet || { echo "checksum mismatch: $1" >&2; exit 1; }
    mv "$file.part" "$file"
  fi
  echo "$file"
}

echo "==> Building nzbsweeper.exe $VERSION ($TARGET)"
cargo build --release --locked -p sweeper-desktop --target "$TARGET"
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
EXE="$TARGET_DIR/$TARGET/release/nzbsweeper.exe"

echo "==> Staging"
rm -rf "$STAGE" "$WORK/par2" "$WORK/7zip" "$WORK/7zip-host"
mkdir -p "$STAGE/tools" "$STAGE/licenses" "$WORK/7zip" "$WORK/7zip-host"
# MinGW keeps the debug info in the .exe (MSVC puts it in a .pdb next to it).
x86_64-w64-mingw32-strip -o "$STAGE/nzbsweeper.exe" "$EXE"

echo "==> Checking the executable"
# Captured first: with pipefail, grep -q exiting early would fail objdump with SIGPIPE.
headers="$(x86_64-w64-mingw32-objdump -h "$STAGE/nzbsweeper.exe")"
imports="$(x86_64-w64-mingw32-objdump -p "$STAGE/nzbsweeper.exe")"
# The icon and version resource (build.rs, via windres); build.rs only warns when it is missing.
grep -q '\.rsrc' <<<"$headers" || { echo "nzbsweeper.exe has no resources (icon)" >&2; exit 1; }
# A GUI app (subsystem 2), so no console window opens with it.
grep -Eq '^Subsystem[[:space:]]+0*2[[:space:]]' <<<"$imports" || { echo "nzbsweeper.exe is not a GUI app" >&2; exit 1; }
# Only DLLs that ship with Windows: no MinGW runtime (libgcc_s, libwinpthread, libstdc++) next to the app.
dlls="$(sed -n 's/^[[:space:]]*DLL Name: //p' <<<"$imports" | sort -u)"
sed 's/^/  imports /' <<<"$dlls"
if grep -Eiq '^(libgcc|libwinpthread|libstdc|libssl|libcrypto)' <<<"$dlls"; then
  echo "nzbsweeper.exe needs MinGW or OpenSSL DLLs" >&2; exit 1
fi

unzip -o -q "$(fetch "$PAR2_URL" "$PAR2_SHA")" par2.exe -d "$WORK/par2"
cp "$WORK/par2/par2.exe" "$STAGE/tools/"
cp "$(fetch "$PAR2_COPYING_URL" "$PAR2_COPYING_SHA")" "$STAGE/licenses/par2cmdline-turbo-COPYING.txt"

# 7z.exe needs 7z.dll for RAR and most other formats (the standalone 7za.exe has no RAR support).
tar -xJf "$(fetch "https://github.com/ip7z/7zip/releases/download/26.05/$SEVENZIP_HOST" "$SEVENZIP_HOST_SHA")" \
  -C "$WORK/7zip-host" 7zz
"$WORK/7zip-host/7zz" x -y -o"$WORK/7zip" "$(fetch "$SEVENZIP_URL" "$SEVENZIP_SHA")" 7z.exe 7z.dll License.txt >/dev/null
cp "$WORK/7zip/7z.exe" "$WORK/7zip/7z.dll" "$STAGE/tools/"
cp "$WORK/7zip/License.txt" "$STAGE/licenses/7-Zip-License.txt"

cat > "$STAGE/licenses/README.txt" <<TXT
NZBsweeper bundles these tools in the tools folder:
- par2cmdline-turbo 1.5.0 (GPL-2.0-or-later), source: https://github.com/animetosho/par2cmdline-turbo/tree/v1.5.0
- 7-Zip 26.05 (GNU LGPL with the unRAR restriction), source: https://github.com/ip7z/7zip/releases/tag/26.05
TXT

echo "==> Portable zip"
ZIP="$PWD/$DIST/NZBsweeper-$VERSION-windows-x64-portable.zip"
rm -f "$ZIP"
(cd "$STAGE" && zip -q -r -X "$ZIP" .)
unzip -l "$ZIP"
echo "Built $ZIP"

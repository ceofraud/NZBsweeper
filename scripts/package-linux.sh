#!/usr/bin/env bash
# Builds the Linux packages into dist/:
#   nzbsweeper_<version>_<arch>.deb     (needs cargo-deb; par2 and 7-Zip come from the distribution)
#   NZBsweeper-<version>-<arch>.AppImage (bundles par2cmdline-turbo and 7-Zip)
# Runs on x86_64 and aarch64. Build on the oldest distribution you support: the binary needs its glibc.
# LINUX_ARCH=x86_64|aarch64 cross-compiles for the other architecture (needs its rustup target and
# the distribution's cross gcc, e.g. gcc-x86-64-linux-gnu); deploy.sh does that in a container.
# Downloads are checked against pinned SHA-256 sums and cached in target/packaging/downloads.
set -euo pipefail
cd "$(dirname "$0")/.."

# Only up to the closing quote: a Windows checkout has CRLF line endings, and a trailing \r would end up in
# the file names.
VERSION="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
HOST_ARCH="$(uname -m)"
ARCH="${LINUX_ARCH:-$HOST_ARCH}"
case "$ARCH" in
  x86_64)
    PAR2_ASSET=par2cmdline-turbo-1.5.0-linux-amd64.zip
    PAR2_SHA=5a9f64386813456693c2ea1fb7649436fe7544bbdf97fd73b3483dfcc8aca464
    SEVENZIP_ASSET=7z2605-linux-x64.tar.xz
    SEVENZIP_SHA=22cf82fcc6eb7474f1d5bb4f02c0f8ebd573a718089d6833dc30f8350a3b232e
    ;;
  aarch64)
    PAR2_ASSET=par2cmdline-turbo-1.5.0-linux-arm64.zip
    PAR2_SHA=3afb2f0b319fc4e6353c6d4261994757cbe3189f968a72420b4ba1d63f9c9a70
    SEVENZIP_ASSET=7z2605-linux-arm64.tar.xz
    SEVENZIP_SHA=0b71f6cfc34669b3bf69f2347efd3429f77020665003a13b9cdc53b784270421
    ;;
  *) echo "unsupported architecture: $ARCH" >&2; exit 1 ;;
esac
# appimagetool runs on this machine and builds an AppImage for $ARCH.
case "$HOST_ARCH" in
  x86_64)  APPIMAGETOOL_SHA=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
  aarch64) APPIMAGETOOL_SHA=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
  *) echo "unsupported architecture: $HOST_ARCH" >&2; exit 1 ;;
esac
PAR2_URL="https://github.com/animetosho/par2cmdline-turbo/releases/download/v1.5.0/$PAR2_ASSET"
PAR2_COPYING_URL="https://raw.githubusercontent.com/animetosho/par2cmdline-turbo/v1.5.0/COPYING"
PAR2_COPYING_SHA=edaef632cbb643e4e7a221717a6c441a4c1a7c918e6e4d56debc3d8739b233f6
SEVENZIP_URL="https://github.com/ip7z/7zip/releases/download/26.05/$SEVENZIP_ASSET"
APPIMAGETOOL_URL="https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$HOST_ARCH.AppImage"

WORK="target/packaging/linux"
DOWNLOADS="target/packaging/downloads"
DIST="dist"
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

TRIPLE=""
TARGET_ARGS=()
if [[ "$ARCH" != "$HOST_ARCH" ]]; then
  TRIPLE="$ARCH-unknown-linux-gnu"
  TARGET_ARGS=(--target "$TRIPLE")
  triple_env="${TRIPLE//-/_}"
  export "CC_$triple_env=$ARCH-linux-gnu-gcc" "AR_$triple_env=$ARCH-linux-gnu-ar"
  export "CARGO_TARGET_${triple_env^^}_LINKER=$ARCH-linux-gnu-gcc"
fi

echo "==> Building nzbsweeper $VERSION ($ARCH)"
cargo build --release --locked -p sweeper-desktop "${TARGET_ARGS[@]}"
TARGET_DIR="$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
BIN="$TARGET_DIR/${TRIPLE:+$TRIPLE/}release/nzbsweeper"

if [[ "${SKIP_DEB:-0}" != 1 ]]; then
  echo "==> .deb"
  cargo deb -p sweeper-desktop --no-build "${TARGET_ARGS[@]}" --output "$DIST/"
fi

echo "==> AppImage"
APPDIR="$WORK/NZBsweeper.AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin/tools" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/mime/packages" "$APPDIR/usr/share/doc/nzbsweeper/third-party"
install -m 755 "$BIN" "$APPDIR/usr/bin/nzbsweeper"

# Bundled tools go to usr/bin/tools, where the engine looks first (next to the executable).
unzip -o -q "$(fetch "$PAR2_URL" "$PAR2_SHA")" par2 -d "$WORK/par2"
install -m 755 "$WORK/par2/par2" "$APPDIR/usr/bin/tools/par2"
rm -rf "$WORK/7zip" && mkdir -p "$WORK/7zip"
tar -xJf "$(fetch "$SEVENZIP_URL" "$SEVENZIP_SHA")" -C "$WORK/7zip" 7zz License.txt readme.txt
install -m 755 "$WORK/7zip/7zz" "$APPDIR/usr/bin/tools/7zz"
cp "$WORK/7zip/License.txt" "$APPDIR/usr/share/doc/nzbsweeper/third-party/7-Zip-License.txt"
cp "$(fetch "$PAR2_COPYING_URL" "$PAR2_COPYING_SHA")" "$APPDIR/usr/share/doc/nzbsweeper/third-party/par2cmdline-turbo-COPYING.txt"
cat > "$APPDIR/usr/share/doc/nzbsweeper/third-party/README.txt" <<TXT
This AppImage bundles:
- par2cmdline-turbo 1.5.0 (GPL-2.0-or-later), source: https://github.com/animetosho/par2cmdline-turbo/tree/v1.5.0
- 7-Zip 26.05 (7zz; GNU LGPL with the unRAR restriction), source: https://github.com/ip7z/7zip/releases/tag/26.05
TXT

cp packaging/linux/com.ceofraud.nzbsweeper.desktop "$APPDIR/usr/share/applications/"
cp packaging/linux/com.ceofraud.nzbsweeper.desktop "$APPDIR/"
cp packaging/linux/com.ceofraud.nzbsweeper.metainfo.xml "$APPDIR/usr/share/metainfo/"
cp packaging/linux/com.ceofraud.nzbsweeper.mime.xml "$APPDIR/usr/share/mime/packages/com.ceofraud.nzbsweeper.xml"
for size in 16 32 48 64 128 256 512; do
  dir="$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps"
  mkdir -p "$dir"
  cp "packaging/icons/nzbsweeper-$size.png" "$dir/com.ceofraud.nzbsweeper.png"
done
cp packaging/icons/nzbsweeper-256.png "$APPDIR/com.ceofraud.nzbsweeper.png"
ln -sf com.ceofraud.nzbsweeper.png "$APPDIR/.DirIcon"
ln -sf usr/bin/nzbsweeper "$APPDIR/AppRun"

APPIMAGETOOL="$(fetch "$APPIMAGETOOL_URL" "$APPIMAGETOOL_SHA")"
chmod +x "$APPIMAGETOOL"
APPIMAGE="$DIST/NZBsweeper-$VERSION-$ARCH.AppImage"
# Extract-and-run: no FUSE needed (containers, CI).
APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$ARCH" VERSION="$VERSION" "$APPIMAGETOOL" --no-appstream "$APPDIR" "$APPIMAGE"

echo "==> Checking that the AppImage finds its bundled tools"
if [[ -z "$TRIPLE" ]]; then
  "$APPIMAGE" --appimage-extract-and-run --version | tee "$WORK/version.txt"
else
  # A cross build runs where the kernel emulates $ARCH (binfmt_misc with QEMU, as in podman's VM), with
  # the cross libc as its loader. QEMU's binfmt rule doesn't match an AppImage's marked ELF header, so
  # this runs the AppDir that went into it.
  [[ -d "/usr/$ARCH-linux-gnu" ]] && export QEMU_LD_PREFIX="/usr/$ARCH-linux-gnu"
  if ! "$APPDIR/AppRun" --version > "$WORK/version.txt" 2>&1; then
    cat "$WORK/version.txt"
    echo "skipped: this machine can't run $ARCH binaries"
    echo "Built:"; ls -1 "$DIST"; exit 0
  fi
  cat "$WORK/version.txt"
fi
grep -q "par2: .*/usr/bin/tools/par2" "$WORK/version.txt"
grep -q "7-Zip: .*/usr/bin/tools/7zz" "$WORK/version.txt"

echo "Built:"
ls -1 "$DIST"

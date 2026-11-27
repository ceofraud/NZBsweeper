#!/bin/zsh
# Builds dist/NZBsweeper-<version>-macos.dmg: the universal egui app with par2cmdline-turbo and
# 7-Zip in Contents/Resources/tools, signed and, when credentials are set, notarized and stapled.
#
#   UI=swift             package the SwiftUI app instead of the egui app
#   MACOS_SIGN_IDENTITY  "Developer ID Application: Name (TEAMID)"; unset = ad-hoc (local testing only,
#                        Gatekeeper blocks ad-hoc apps downloaded from the internet)
#   Notarization (needs MACOS_SIGN_IDENTITY), one of:
#     NOTARY_PROFILE                         a profile saved with `xcrun notarytool store-credentials`
#     NOTARY_KEY, NOTARY_KEY_ID, NOTARY_ISSUER   App Store Connect API key (.p8 path), key id, issuer id
#     NOTARY_APPLE_ID, NOTARY_PASSWORD, NOTARY_TEAM_ID   Apple ID with an app-specific password
#   UNIVERSAL=0          build for this Mac's architecture only
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
IDENTITY="${MACOS_SIGN_IDENTITY:--}"
APP="build/NZBsweeper.app"
WORK="target/packaging/macos"
DOWNLOADS="target/packaging/downloads"
DIST="dist"
DMG="$DIST/NZBsweeper-$VERSION-macos.dmg"
mkdir -p "$WORK" "$DOWNLOADS" "$DIST"

PAR2_URL=https://github.com/animetosho/par2cmdline-turbo/releases/download/v1.5.0/par2cmdline-turbo-1.5.0-macos-universal.zip
PAR2_SHA=dcd32f194a4f7144e9a2c58069476cc954c90625b266d57fa012218673b8bd34
PAR2_COPYING_URL=https://raw.githubusercontent.com/animetosho/par2cmdline-turbo/v1.5.0/COPYING
PAR2_COPYING_SHA=edaef632cbb643e4e7a221717a6c441a4c1a7c918e6e4d56debc3d8739b233f6
SEVENZIP_URL=https://github.com/ip7z/7zip/releases/download/26.05/7z2605-mac.tar.xz
SEVENZIP_SHA=12ef6830317743cfd3f0ab1724bde43fcc270d8b6d8564f8c12c2a2b7f993570

# fetch <url> <sha256>: downloads once into $DOWNLOADS and prints the path.
fetch() {
  local file="$DOWNLOADS/${1:t}"
  if [[ ! -f "$file" ]] || ! echo "$2  $file" | shasum -a 256 --check --status; then
    curl -fsSL --retry 3 -o "$file.part" "$1"
    echo "$2  $file.part" | shasum -a 256 --check --quiet || { echo "checksum mismatch: $1" >&2; exit 1; }
    mv "$file.part" "$file"
  fi
  echo "$file"
}

echo "==> Building NZBsweeper.app $VERSION"
UI="${UI:-egui}" UNIVERSAL="${UNIVERSAL:-1}" ./scripts/bundle.sh

echo "==> Bundling par2 and 7-Zip"
TOOLS="$APP/Contents/Resources/tools"
LICENSES="$APP/Contents/Resources/licenses"
mkdir -p "$TOOLS" "$LICENSES"
rm -rf "$WORK/par2" "$WORK/7zip" && mkdir -p "$WORK/7zip"
unzip -q -o "$(fetch $PAR2_URL $PAR2_SHA)" par2 -d "$WORK/par2"
tar -xJf "$(fetch $SEVENZIP_URL $SEVENZIP_SHA)" -C "$WORK/7zip" 7zz License.txt
install -m 755 "$WORK/par2/par2" "$TOOLS/par2"
install -m 755 "$WORK/7zip/7zz" "$TOOLS/7zz"
cp "$WORK/7zip/License.txt" "$LICENSES/7-Zip-License.txt"
cp "$(fetch $PAR2_COPYING_URL $PAR2_COPYING_SHA)" "$LICENSES/par2cmdline-turbo-COPYING.txt"
cat > "$LICENSES/README.txt" <<TXT
NZBsweeper bundles these tools in Contents/Resources/tools:
- par2cmdline-turbo 1.5.0 (GPL-2.0-or-later), source: https://github.com/animetosho/par2cmdline-turbo/tree/v1.5.0
- 7-Zip 26.05 (7zz; GNU LGPL with the unRAR restriction), source: https://github.com/ip7z/7zip/releases/tag/26.05
TXT
lipo -info "$TOOLS/par2" "$TOOLS/7zz" "$APP/Contents/MacOS/NZBsweeper"

echo "==> Signing ($IDENTITY)"
if [[ "$IDENTITY" == "-" ]]; then
  sign=(codesign --force --sign -)
else
  # Hardened runtime and a secure timestamp are required for notarization. Inside out: tools first.
  sign=(codesign --force --options runtime --timestamp --sign "$IDENTITY")
fi
$sign "$TOOLS/par2" "$TOOLS/7zz"
$sign --identifier com.ceofraud.nzbsweeper "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

echo "==> Disk image"
STAGE="$WORK/dmg"
rm -rf "$STAGE" "$DMG" && mkdir -p "$STAGE"
ditto "$APP" "$STAGE/NZBsweeper.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "NZBsweeper $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG"
if [[ "$IDENTITY" != "-" ]]; then
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
fi

notary=()
if [[ -n "${NOTARY_PROFILE:-}" ]]; then
  notary=(--keychain-profile "$NOTARY_PROFILE")
elif [[ -n "${NOTARY_KEY:-}" ]]; then
  notary=(--key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER")
elif [[ -n "${NOTARY_APPLE_ID:-}" ]]; then
  notary=(--apple-id "$NOTARY_APPLE_ID" --password "$NOTARY_PASSWORD" --team-id "$NOTARY_TEAM_ID")
fi
if (( ${#notary} )) && [[ "$IDENTITY" != "-" ]]; then
  echo "==> Notarizing"
  xcrun notarytool submit "$DMG" $notary --wait
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
else
  echo "==> Not notarized (set MACOS_SIGN_IDENTITY and NOTARY_* to notarize)"
fi

echo "Built $DMG"

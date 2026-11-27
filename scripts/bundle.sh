#!/bin/zsh
# Builds a release binary and wraps it in build/NZBsweeper.app (ad-hoc signed).
# UI=swift (the default) builds the SwiftUI app on the Rust engine; UI=egui builds the egui app
# (crates/sweeper-desktop). Both use the same bundle, so one replaces the other.
# UNIVERSAL=1 builds for arm64 and x86_64 (needs `rustup target add x86_64-apple-darwin`).
# scripts/package-macos.sh adds the bundled tools, signs with a Developer ID and makes the DMG.
set -euo pipefail
cd "$(dirname "$0")/.."

UI="${UI:-swift}"
VERSION="${VERSION:-$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1)}"
APP="build/NZBsweeper.app"
# The build's git commit: the About panel shows it as the build number, "Version 0.1.0 (a2eda4c)".
COMMIT="${COMMIT:-$(git rev-parse --short HEAD 2>/dev/null || echo unknown)}"

if [[ "${UNIVERSAL:-0}" == 1 ]]; then
  rustup target list --installed | grep -qx x86_64-apple-darwin || {
    echo "UNIVERSAL=1 needs: rustup target add x86_64-apple-darwin" >&2; exit 1; }
fi

case "$UI" in
  swift)
    FRAMEWORK="SwiftUI"
    swift_flags=(-c release --product NZBsweeper)
    [[ "${UNIVERSAL:-0}" == 1 ]] && swift_flags+=(--arch arm64 --arch x86_64)
    ./scripts/build-rust.sh
    swift build $swift_flags
    BIN="$(swift build $swift_flags --show-bin-path)/NZBsweeper"
    ;;
  egui)
    FRAMEWORK="egui (eframe)"
    export MACOSX_DEPLOYMENT_TARGET=15.0
    if [[ "${UNIVERSAL:-0}" == 1 ]]; then
      bins=()
      for target in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release -p sweeper-desktop --target "$target"
        bins+=("target/$target/release/nzbsweeper")
      done
      BIN="target/universal/nzbsweeper"
      mkdir -p "${BIN:h}"
      lipo -create $bins -output "$BIN"
    else
      cargo build --release -p sweeper-desktop
      BIN="target/release/nzbsweeper"
    fi
    ;;
  *)
    echo "UI must be swift or egui, not '$UI'" >&2; exit 1 ;;
esac

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/NZBsweeper"
cp packaging/icons/NZBsweeper.icns "$APP/Contents/Resources/"
# The standard About panel shows Credits.html below the version.
cat > "$APP/Contents/Resources/Credits.html" <<HTML
<div style="text-align:center;font-family:-apple-system;font-size:11px;color:#808080">User interface: ${FRAMEWORK}<br><a href="https://github.com/ceofraud/NZBsweeper">https://github.com/ceofraud/NZBsweeper</a></div>
HTML

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>NZBsweeper</string>
  <key>CFBundleDisplayName</key><string>NZBsweeper</string>
  <key>CFBundleIdentifier</key><string>com.ceofraud.nzbsweeper</string>
  <key>CFBundleExecutable</key><string>NZBsweeper</string>
  <key>CFBundleIconFile</key><string>NZBsweeper</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${COMMIT}</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticTermination</key><false/>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>NZB File</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Default</string>
      <key>CFBundleTypeIconSystemGenerated</key><true/>
      <key>LSItemContentTypes</key><array><string>com.ceofraud.nzbsweeper.nzb</string></array>
    </dict>
  </array>
  <key>UTImportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key><string>com.ceofraud.nzbsweeper.nzb</string>
      <key>UTTypeDescription</key><string>NZB File</string>
      <key>UTTypeConformsTo</key><array><string>public.xml</string></array>
      <key>UTTypeTagSpecification</key>
      <dict>
        <key>public.filename-extension</key><array><string>nzb</string></array>
        <key>public.mime-type</key><array><string>application/x-nzb</string></array>
      </dict>
    </dict>
  </array>
</dict>
</plist>
PLIST

# Signed with the local "NZBsweeper Development" certificate when it exists (scripts/make-dev-cert.sh), so
# the signature stays the same from build to build and the Keychain doesn't ask for the server password
# after every build. Without it, ad-hoc: each build is a new app to the Keychain.
IDENTITY="${SIGN_IDENTITY:-NZBsweeper Development}"
if security find-certificate -c "$IDENTITY" >/dev/null 2>&1; then
  codesign --force --sign "$IDENTITY" "$APP"
else
  echo "Signing ad-hoc; run scripts/make-dev-cert.sh to stop the Keychain asking after each build." >&2
  codesign --force --sign - "$APP"
fi
# macOS caches an app's icon by bundle path, so after a rebuild the Dock and ⌘Tab can go on showing
# the old icon. A new modification date and a fresh Launch Services registration make it reload.
touch "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" ||
  echo "Could not re-register $APP with Launch Services; the Dock may show the old icon until you log out." >&2
echo "Built $APP"

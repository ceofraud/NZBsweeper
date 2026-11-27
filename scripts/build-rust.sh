#!/bin/zsh
# Builds the Rust engine for the SwiftUI app: build/SweeperFFI.xcframework (static library + C header)
# and the generated Swift bindings in Sources/NZBsweeperEngine/Generated/.
# Universal (arm64 + x86_64) when the x86_64-apple-darwin Rust target is installed.
set -euo pipefail
cd "$(dirname "$0")/.."

PROFILE="${PROFILE:-release}"
OUT="build/rust"
FRAMEWORK="build/SweeperFFI.xcframework"
GENERATED="Sources/NZBsweeperEngine/Generated"
export MACOSX_DEPLOYMENT_TARGET=15.0

targets=(aarch64-apple-darwin)
if rustup target list --installed 2>/dev/null | grep -qx x86_64-apple-darwin; then
  targets+=(x86_64-apple-darwin)
fi

libs=()
for target in $targets; do
  cargo build --profile "$PROFILE" -p sweeper-ffi --lib --target "$target"
  libs+=("target/$target/$PROFILE/libsweeper_ffi.a")
done

rm -rf "$OUT" "$FRAMEWORK"
mkdir -p "$OUT/headers" "$GENERATED"
lipo -create $libs -output "$OUT/libsweeper_ffi.a"

cargo run --quiet -p sweeper-ffi --bin uniffi-bindgen -- generate \
  --library "target/${targets[1]}/$PROFILE/libsweeper_ffi.dylib" \
  --language swift --out-dir "$OUT/bindings"
cp "$OUT/bindings/sweeper_ffiFFI.h" "$OUT/headers/"
cp "$OUT/bindings/sweeper_ffiFFI.modulemap" "$OUT/headers/module.modulemap"
cp "$OUT/bindings/sweeper_ffi.swift" "$GENERATED/sweeper_ffi.swift"

xcodebuild -quiet -create-xcframework -library "$OUT/libsweeper_ffi.a" -headers "$OUT/headers" -output "$FRAMEWORK"
echo "Built $FRAMEWORK"

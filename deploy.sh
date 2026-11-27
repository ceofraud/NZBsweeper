#!/usr/bin/env bash
# Builds the release packages for macOS, Linux and Windows into dist/.
#   macos    NZBsweeper-<v>-macos.dmg (universal egui app; UI=swift for the SwiftUI app) via
#            scripts/package-macos.sh. Needs a Mac.
#   linux    nzbsweeper_<v>-1_<arch>.deb and NZBsweeper-<v>-<arch>.AppImage per architecture via
#            scripts/package-linux.sh, in a container (podman or docker) on this machine's architecture;
#            the other architecture is cross-compiled. On Linux the native one is built without a container.
#   windows  NZBsweeper-<v>-windows-x64-portable.zip, cross-compiled with MinGW-w64 in the same container
#            (scripts/package-windows-cross.sh). On Windows it runs scripts/package-windows.ps1, which
#            also builds the Inno Setup installer.
#
# Every deploy first raises the patch version by one (scripts/bump-version.sh: 0.1.4 -> 0.1.5); the next
# commit takes that version instead of raising it again (.githooks/pre-commit).
#
# Usage: ./deploy.sh [macos] [linux] [windows]      (no arguments: all three)
# Environment:
#   LINUX_ARCHS   Linux architectures (default "arm64 amd64")
#   UI, MACOS_SIGN_IDENTITY, NOTARY_*, UNIVERSAL   passed to scripts/package-macos.sh (see there)
set -euo pipefail
cd "$(dirname "$0")"

DIST=dist
IMAGE=nzbsweeper-build
HOST="$(uname -s)"
case "$HOST" in MINGW*|MSYS*|CYGWIN*) HOST=Windows ;; esac

log() { printf '\n==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# podman, else docker; empty when neither is installed.
container_runtime() {
    if command -v podman >/dev/null; then echo podman
    elif command -v docker >/dev/null; then echo docker
    fi
}

# The machine's own architecture, as Linux names it. The container always runs on it, because rustc
# crashes under QEMU's x86-64 emulation; the other Linux architecture is cross-compiled.
native_arch() {
    case "$(uname -m)" in arm64|aarch64) echo aarch64 ;; x86_64|amd64) echo x86_64 ;; *) die "unsupported machine $(uname -m)" ;; esac
}

TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

# in_container <name> <command>: runs <command> in the build image on a copy of the sources (mounted
# read-only, so the host's target/ and dist/ stay untouched). The target folder and cargo's registry
# are volumes, so later runs are incremental; dist/ is copied back.
in_container() {
    local name="$1" command="$2" runtime native platform out="$TMP_ROOT/$1"
    runtime="$(container_runtime)"
    native="$(native_arch)"
    case "$native" in aarch64) platform=linux/arm64 ;; x86_64) platform=linux/amd64 ;; esac
    # The image build's log is only shown when it fails.
    if ! "$runtime" build --platform "$platform" -t "$IMAGE" -f scripts/build-linux.Containerfile scripts \
            > "$TMP_ROOT/image.log" 2>&1; then
        cat "$TMP_ROOT/image.log" >&2
        die "building the $IMAGE image failed"
    fi
    mkdir -p "$out"
    # The sources are copied without .git, so the host's commit goes in for the about dialog.
    "$runtime" run --rm --platform "$platform" \
        -e "NZBSWEEPER_COMMIT=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)" \
        -v "$PWD:/src:ro" -v "$out:/out" \
        -v "nzbsweeper-target-$name:/work/target" -v "nzbsweeper-cargo-registry:/usr/local/cargo/registry" \
        "$IMAGE" bash -c '
            set -euo pipefail
            # Copy the sources next to the target volume (no host build output).
            tar -C /src --exclude=./target --exclude=./dist --exclude=./build --exclude=./.build \
                --exclude=./re --exclude=./temp --exclude=./.git -cf - . | tar -C /work -xf -
            cd /work && rm -rf dist
            '"$command"'
            cp dist/* /out/'
    cp "$out"/* "$DIST/"
}

build_macos() {
    [[ "$HOST" == Darwin ]] || { log "macOS: skipped (needs a Mac)"; return 0; }
    log "macOS"
    ./scripts/package-macos.sh
}

build_linux() {
    local arch native
    native="$(native_arch)"
    for arch in ${LINUX_ARCHS:-arm64 amd64}; do
        case "$arch" in
            arm64|aarch64) arch=aarch64 ;;
            amd64|x86_64) arch=x86_64 ;;
            *) die "unknown Linux architecture '$arch' (use arm64 or amd64)" ;;
        esac
        if [[ "$HOST" == Linux && "$arch" == "$native" ]]; then
            log "Linux ($arch)"
            ./scripts/package-linux.sh
        elif [[ -n "$(container_runtime)" ]]; then
            log "Linux ($arch, in $(container_runtime)$([[ "$arch" == "$native" ]] || echo ", cross-compiled"))"
            in_container "linux-$arch" "LINUX_ARCH=$arch ./scripts/package-linux.sh"
        else
            log "Linux ($arch): skipped (needs podman or docker)"
        fi
    done
}

build_windows() {
    if [[ "$HOST" == Windows ]]; then
        log "Windows"
        powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/package-windows.ps1
    elif [[ -n "$(container_runtime)" ]]; then
        log "Windows (cross-compiled in $(container_runtime))"
        in_container windows ./scripts/package-windows-cross.sh
    else
        log "Windows: skipped (needs podman or docker)"
    fi
}

targets=("$@")
(( ${#targets[@]} )) || targets=(macos linux windows)
for target in "${targets[@]}"; do
    [[ "$target" =~ ^(macos|linux|windows)$ ]] || die "unknown platform '$target' (use macos, linux or windows)"
done

log "Version $(./scripts/bump-version.sh)"
mkdir -p "$DIST"
for target in "${targets[@]}"; do
    "build_$target"
done

log "Packages in $DIST:"
ls -lh "$DIST"

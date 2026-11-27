# Build image for deploy.sh: the Linux packages (scripts/package-linux.sh, natively and cross-compiled
# for the other architecture) and the Windows cross build (scripts/package-windows-cross.sh).
# Ubuntu 22.04 like the CI job, since the binary needs the glibc it was built against.
# It always runs on the machine's own architecture: rustc crashes under QEMU's x86-64 emulation.
FROM docker.io/library/ubuntu:22.04

ARG RUST_VERSION=1.98.0
ARG CARGO_DEB_VERSION=3.8.0
ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

RUN case "$(dpkg --print-architecture)" in \
        arm64) cross="gcc-x86-64-linux-gnu libc6-dev-amd64-cross" ;; \
        amd64) cross="gcc-aarch64-linux-gnu libc6-dev-arm64-cross" ;; \
        *) echo "unsupported architecture" >&2; exit 1 ;; \
    esac \
    && apt-get update && apt-get install -y --no-install-recommends \
        build-essential ca-certificates cmake curl file git pkg-config unzip xz-utils zip \
        $cross mingw-w64 \
    && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
        --default-toolchain "$RUST_VERSION" \
        --target x86_64-unknown-linux-gnu --target aarch64-unknown-linux-gnu --target x86_64-pc-windows-gnu \
    && cargo install --locked --version "$CARGO_DEB_VERSION" cargo-deb \
    && rm -rf "$CARGO_HOME/registry" "$CARGO_HOME/git"

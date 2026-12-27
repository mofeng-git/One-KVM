FROM node:24-bookworm-slim AS frontend
WORKDIR /web
COPY web/package*.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM --platform=linux/amd64 rust:1-slim-trixie AS builder_amd64
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential git curl clang libclang-dev llvm lld cmake ninja-build nasm pkg-config python3 \
    && rm -rf /var/lib/apt/lists/*
ADD --checksum=sha256:0f09f9df77889309550cf868f38172b3adc103f6509078c1130c145fc3016a85 \
    https://github.com/rust-cross/cargo-xwin/releases/download/v0.25.0/cargo-xwin-v0.25.0.x86_64-unknown-linux-musl.tar.gz /tmp/xwin.tgz
RUN tar xf /tmp/xwin.tgz -C /usr/local/bin cargo-xwin \
    && rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY libs/ libs/
COPY plugins/ plugins/
COPY src/ src/
COPY build/package-plugins.sh build/native.rs build/
COPY build/windows/ build/windows/
COPY scripts/pack-plugin.py scripts/
COPY --from=frontend /web/dist web/dist
ARG WINDOWS_ARCH=x64
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/root/.cache/cargo-xwin \
    --mount=type=cache,target=/src/target \
    CARGO_TARGET_DIR=/src/target/$WINDOWS_ARCH build/windows/build.sh "$WINDOWS_ARCH" --package && \
    mkdir /out && mv target/$WINDOWS_ARCH/*-pc-windows-msvc/release/one-kvm_*.exe target/$WINDOWS_ARCH/plugins/*.onepkg /out/

FROM scratch
COPY --from=builder_amd64 /out/ /

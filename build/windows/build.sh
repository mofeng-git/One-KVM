#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

case "${1:-x64}" in
    x64) target=x86_64-pc-windows-msvc; arch=amd64; sodium=x64 ;;
    x86) target=i686-pc-windows-msvc; arch=x86; sodium=Win32 ;;
    *) echo "Usage: $0 [x64|x86] [--package | cargo rustc options...]" >&2; exit 1 ;;
esac
if (( $# )); then shift; fi
export XWIN_ARCH=x86_64,x86
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$HOME/.cache/cargo-xwin}"
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=+crt-static"
out=${CARGO_TARGET_DIR:-target}
key=$(sha256sum build/windows/{deps.sh,sources.lock} | sha256sum | cut -c1-16)
prefix=$(realpath -m "$out/windows-deps/$target/$key")
export ONE_KVM_LIBS_PATH="$prefix"
if [[ ! -f "$prefix/.built" ]]; then
    cargo xwin env --target "$target" >/dev/null
    PATH="$XWIN_CACHE_DIR:$PATH" bash build/windows/deps.sh "$target"
    touch "$prefix/.built"
fi
export OPENSSL_NO_VENDOR=1 OPENSSL_STATIC=1 OPENSSL_DIR="$prefix"
export TURBOJPEG_SOURCE=explicit TURBOJPEG_STATIC=1
export TURBOJPEG_LIB_DIR="$prefix/lib" TURBOJPEG_INCLUDE_DIR="$prefix/include"
export OPUS_LIB_DIR="$prefix/lib" OPUS_STATIC=1 OPUS_NO_PKG=1

if [[ ${1:-} != --package ]]; then
    exec cargo xwin rustc --locked --release --target "$target" --bin one-kvm "$@"
fi

cargo xwin build --locked --release --target "$target" --bin one-kvm

# libsodium-sys ships MSVC archives but its build script detects the Linux host.
manifest=$(cargo metadata --locked --format-version 1 --filter-platform "$target" |
    python3 -c 'import json,sys; print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"]=="libsodium-sys"))')
export SODIUM_LIB_DIR="$prefix/lib"
cp "$(dirname "$manifest")/msvc/$sodium/Release/v142/libsodium.lib" "$SODIUM_LIB_DIR/sodium.lib"
bash build/package-plugins.sh "$target"

version=$(cargo pkgid one-kvm | sed 's/.*[@#]//')
release="$out/$target/release"
cp "$release/one-kvm.exe" "$release/one-kvm_${version}_$arch.exe"

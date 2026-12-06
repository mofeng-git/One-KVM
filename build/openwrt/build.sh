#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
project_dir="$PWD"
release=25.12.6
case "${1:-}" in
    x86_64)
        openwrt_target=x86/64
        native_arch=x86_64
        rust_target=x86_64-unknown-linux-musl
        checksum=1864152619092e781fa36a401960c8e9ae42d6a364c44ee5f0b197ca5f3c0fcc
        ;;
    aarch64_generic)
        openwrt_target=armsr/armv8
        native_arch=arm64
        rust_target=aarch64-unknown-linux-musl
        checksum=cbf3343bc3d6dc6180fc84077b966c13596a79904adaadbfe68409d563b0b596
        ;;
    arm_cortex-a7_neon-vfpv4)
        openwrt_target=sunxi/cortexa7
        native_arch=armv7
        rust_target=armv7-unknown-linux-musleabihf
        checksum=12aa820678f6ac88b790e4f3f5538be3d8c8390feb8efb212100108036ba2482
        ;;
    *)
        echo "Usage: $0 {x86_64|aarch64_generic|arm_cortex-a7_neon-vfpv4}" >&2
        exit 1
        ;;
esac
arch="$1"
suffix=musl
if [[ "$native_arch" == armv7 ]]; then suffix=musl_eabi; fi
archive="openwrt-sdk-$release-${openwrt_target//\//-}_gcc-14.3.0_$suffix.Linux-x86_64.tar.zst"
downloads="$project_dir/target/openwrt-downloads"
work="$project_dir/target/openwrt-build/$release/$arch"
export CARGO_TARGET_DIR="$project_dir/target/openwrt-release"
mkdir -p "$downloads" "$work" "$CARGO_TARGET_DIR"
df -h "$work" "$CARGO_TARGET_DIR"
exec 9>"$work/build.lock"
flock 9

sdk="$work/sdk"
if [[ ! -d "$sdk" ]]; then
    if [[ ! -f "$downloads/$archive" ]]; then
        curl --fail --location --retry 3 -o "$downloads/$archive.part" \
            "https://downloads.openwrt.org/releases/$release/targets/$openwrt_target/$archive"
        mv "$downloads/$archive.part" "$downloads/$archive"
    fi
    printf '%s  %s\n' "$checksum" "$downloads/$archive" | sha256sum --check
    unpack="$(mktemp -d "$work/sdk.XXXXXXXX")"
    tar --zstd -xf "$downloads/$archive" --strip-components=1 -C "$unpack"
    mv "$unpack" "$sdk"
fi

# Populate the SDK sysroot with the native libraries provided by OpenWrt.
(
    cd "$sdk"
    export FORCE_UNSAFE_CONFIGURE=1
    ./scripts/feeds update base packages
    ./scripts/feeds install zlib alsa-lib libdrm libudev-zero libsodium
    make defconfig
    grep -Fx "CONFIG_TARGET_ARCH_PACKAGES=\"$arch\"" .config
    make_jobs="${OPENWRT_MAKE_JOBS:-$(nproc)}"
    make -j"$make_jobs" V=s package/feeds/base/zlib/compile \
        package/feeds/packages/libdrm/compile package/feeds/packages/libudev-zero/compile \
        package/feeds/packages/libsodium/compile
    # ALSA headers and libraries can be staged without packaging the SDK's kernel modules.
    make -j"$make_jobs" -C package/feeds/packages/alsa-lib TOPDIR="$sdk" V=s compile
)

toolchains=("$sdk"/staging_dir/toolchain-*_musl*)
stages=("$sdk"/staging_dir/target-*_musl*)
toolchain="${toolchains[0]}"
export STAGING_DIR="${stages[0]}"
compilers=("$toolchain"/bin/*-openwrt-linux-musl*gcc)
export OPENWRT_CROSS="${compilers[0]%gcc}"
export PATH="$toolchain/bin:$PATH"

rust_env="${rust_target//-/_}"
rust_env_upper="${rust_env^^}"
rustflags="-C target-feature=-crt-static -L native=$STAGING_DIR/usr/lib -C link-arg=-Wl,-rpath-link,$STAGING_DIR/usr/lib"
if [[ "$native_arch" == armv7 ]]; then
    # Match musl 1.2's ARM32 time64 ABI used by the OpenWrt C headers.
    rustflags+=" --cfg=libc_unstable_musl_v1_2_3"
fi
export "CC_$rust_env=${OPENWRT_CROSS}gcc"
export "CXX_$rust_env=${OPENWRT_CROSS}g++"
export "AR_$rust_env=${OPENWRT_CROSS}ar"
export "CARGO_TARGET_${rust_env_upper}_LINKER=${OPENWRT_CROSS}gcc"
export "CARGO_TARGET_${rust_env_upper}_RUSTFLAGS=$rustflags"
export "BINDGEN_EXTRA_CLANG_ARGS_$rust_env=--sysroot=$toolchain -isystem $toolchain/include -I$STAGING_DIR/usr/include"
export ONE_KVM_LIBS_PATH="$work/native"
# Relocate .pc files from both the SDK sysroot and the separately built prefix.
cat > "$work/pkg-config" <<'PKGCONFIG'
#!/bin/sh
exec pkgconf --define-prefix "$@"
PKGCONFIG
chmod +x "$work/pkg-config"
export PKG_CONFIG="$work/pkg-config" PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_PATH='' PKG_CONFIG_SYSROOT_DIR=''
export PKG_CONFIG_LIBDIR="$ONE_KVM_LIBS_PATH/lib/pkgconfig:$STAGING_DIR/usr/lib/pkgconfig"
export FFMPEG_STATIC=1 LIBYUV_STATIC=1 TURBOJPEG_STATIC=1 OPUS_STATIC=1
export SODIUM_LIB_DIR="$STAGING_DIR/usr/lib" SODIUM_SHARED=1

ONE_KVM_NATIVE_BUILD_DIR="$(mktemp -d "$work/media.XXXXXXXX")"
export ONE_KVM_NATIVE_BUILD_DIR
trap 'rm -rf "$ONE_KVM_NATIVE_BUILD_DIR"' EXIT
for library in jpeg yuv vpx x264 x265 opus ffmpeg; do
    bash build/cross/build-native.sh "$native_arch" "$library"
done

cargo build --locked --release --target "$rust_target"

binary="$CARGO_TARGET_DIR/$rust_target/release/one-kvm"
"${OPENWRT_CROSS}readelf" -l "$binary" | grep -F '/lib/ld-musl-'
"${OPENWRT_CROSS}readelf" -d "$binary" | awk '
    /\(NEEDED\)/ && $NF !~ /^\[(libc\.so|libasound\.so\.2|libatomic\.so\.1|libdrm\.so\.2|libudev\.so\.1|libstdc\+\+\.so\.6|libgcc_s\.so\.1|libz\.so\.1)\]$/ {
        print "Unexpected runtime library:", $NF > "/dev/stderr"
        failed = 1
    }
    END { exit failed }
'
bash build/openwrt/package.sh "$sdk/staging_dir/host/bin/apk" "$arch" "$binary"
bash build/package-plugins.sh "$rust_target"

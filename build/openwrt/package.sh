#!/usr/bin/env bash
set -euo pipefail

apk="${1:?path to the OpenWrt SDK apk tool required}"
arch="${2:?OpenWrt package architecture required}"
binary="${3:?Release executable required}"
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)"
output="$PWD/target/openwrt/one-kvm_${version}_${arch}.apk"
mkdir -p "$(dirname "$output")"
root="$(mktemp -d)"
partial="$(mktemp "$output.XXXXXXXX")"
trap 'rm -rf "$root"; rm -f "$partial"' EXIT
chmod 755 "$root"
install -Dm755 "$binary" "$root/usr/bin/one-kvm"
install -Dm755 build/openwrt/one-kvm.init "$root/etc/init.d/one-kvm"
install -d "$root/etc/one-kvm/ventoy"
install -m644 libs/ventoy-img-rs/resources/*.img "$root/etc/one-kvm/ventoy/"

STAGING_DIR_HOST="$(dirname "$(dirname "$apk")")"
export STAGING_DIR_HOST
SOURCE_DATE_EPOCH=0 "$STAGING_DIR_HOST/bin/fakeroot" "$apk" mkpkg \
    --info "name:one-kvm" --info "version:$version" --info "arch:$arch" \
    --info "description:One-KVM IP-KVM application" \
    --info "license:AGPL-3.0-only" --info "url:https://github.com/mofeng-git/One-KVM" \
    --info "depends:libc libgcc1 libstdcpp6 libatomic1 alsa-lib libdrm libudev-zero libsodium zlib ca-bundle ip-full uci ttyd bash" \
    --script "post-upgrade:build/openwrt/post-upgrade" \
    --script "pre-deinstall:build/openwrt/pre-deinstall" \
    --files "$root" --output "$partial"
"$apk" adbdump "$partial"
chmod 644 "$partial"
mv "$partial" "$output"

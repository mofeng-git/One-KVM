#!/usr/bin/env bash
# Invoked before cross so that the build container needs no network access for PXE.
set -euo pipefail

plugin_dir="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$1"
cd "$1"
fetch() {
    local url="$1" checksum="$2" archive="${3:-${1##*/}}"
    if [[ ! -f "$archive" ]]; then
        curl -fLSs --retry 3 "$url" -o "$archive.part"
        echo "$checksum  $archive.part" | sha256sum -c -
        mv "$archive.part" "$archive"
    fi
    echo "$checksum  $archive" | sha256sum -c -
}

fetch https://thekelleys.org.uk/dnsmasq/dnsmasq-2.93.tar.xz \
    0c00d4e5c97c8306e5fb932b348b34269c9c29a0e7df0e8e82958b407092bc19
fetch https://github.com/ipxe/ipxe/releases/download/v2.0.0/ipxeboot.tar.gz \
    01a526d4cc791fc30362259c609d6c506cc64a7bdff51b9a5eb788354e17eee1
fetch https://github.com/ipxe/wimboot/releases/download/v2.9.0/wimboot \
    5f067ccdc4d084d5bf77b6c853bd0f8402dfc2b4cd1b103d358993ae97fae8e3

# Build the client bootloader before cross, independently of the server target.
fetch https://codeload.github.com/ipxe/wimboot/tar.gz/refs/tags/v2.9.0 \
    3b83be6d55cf49a4a997189dbbb048024c5232b0d7f8a45fc864b290dc04a4e5 wimboot-2.9.0.tar.gz
work=$(mktemp -d ./wimboot.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
tar -xzf wimboot-2.9.0.tar.gz --strip-components=1 -C "$work"
patch -d "$work" -p1 < "$plugin_dir/wimboot-alias.patch"
make -s -C "$work/src" -j4 wimboot.x86_64.unsigned
if ! cmp -s "$work/src/wimboot.x86_64.unsigned" wimboot-alias; then
    mv "$work/src/wimboot.x86_64.unsigned" wimboot-alias
fi

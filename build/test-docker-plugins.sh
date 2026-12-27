#!/usr/bin/env bash
# Run with a native one-kvm binary and the matching full image's staged plugins/.
set -euo pipefail
host=$(realpath "${1:?expected one-kvm binary}")
packages=$(realpath "${2:?expected staged plugins directory}")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export DATA_DIR="$work/data dir"
mkdir "$work/plugins"
# Exercise the entrypoint without starting hardware or network services.
sed -e "s|/usr/share/one-kvm/plugins|$work/plugins|g" \
    -e '/^exec /d' -e "s|/usr/bin/one-kvm|$work/one-kvm|g" \
    "$(dirname "$0")/init.sh" > "$work/init.sh"
ln -s "$host" "$work/one-kvm"
bash "$work/init.sh"
[[ ! -e "$DATA_DIR/plugins" ]]

ln -s "$packages"/*.onepkg "$work/plugins/"
root="$DATA_DIR/plugins"
# A broken package should not prevent other installs or a later retry.
mv "$work/plugins/vnc.onepkg" "$work/vnc.onepkg"
touch "$work/plugins/vnc.onepkg"
bash "$work/init.sh"
[[ ! -e "$root/.preinstalled-vnc" && -s "$root/rtsp/active.json" ]]
mv "$work/vnc.onepkg" "$work/plugins/vnc.onepkg"
cp "$root/rtsp/active.json" "$work/before"
rm "$root/.preinstalled-rtsp"
mv "$root/ttyd" "$work/removed"
bash "$work/init.sh"
cmp "$work/before" "$root/rtsp/active.json"
[[ ! -e "$root/ttyd" && -s "$root/vnc/active.json" ]]

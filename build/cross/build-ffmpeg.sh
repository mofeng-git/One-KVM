#!/bin/bash
# Sourced by build-native.sh; target variables and checkout/install_make are shared.
set -euo pipefail
# shellcheck disable=SC2154
if [[ "$architecture" == arm64 || "$architecture" == armv7 ]]; then
    mkdir -p "$build_dir/ffmpeg-build"
    cd "$build_dir/ffmpeg-build"
    git clone --depth 1 --branch "$RKMPP_BRANCH" "${github_prefix}https://github.com/nyanmisaka/mpp.git" rkmpp
    git clone --depth 1 --branch "$RKRGA_BRANCH" "${github_prefix}https://github.com/nyanmisaka/rk-mirrors.git" rkrga
    mpp_flags=()
    rga_cpp_args=-fpermissive
    if [[ -n "${OPENWRT_CROSS:-}" ]]; then
        # musl does not expose timeval via the same transitive headers as glibc.
        mpp_flags+=(-DCMAKE_POSITION_INDEPENDENT_CODE=ON "-DCMAKE_C_FLAGS=-include sys/time.h"
                    "-DCMAKE_CXX_FLAGS=-include sys/time.h")
        rga_cpp_args+=' -D_LARGEFILE64_SOURCE'
    fi
    (
        cd rkmpp
        patch -p1 < "$script_dir/patches/rkmpp-allow-system-heaps.patch"
        cmake -S . -B build "${cmake_target[@]}" "-DCMAKE_INSTALL_PREFIX=$prefix" \
            -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DBUILD_TEST=OFF "${mpp_flags[@]}"
        cd build
        install_make
        sed -i 's/^Libs:.*$/& -lstdc++ -lm -lpthread/' "$prefix/lib/pkgconfig/rockchip_mpp.pc"
        rm -f "$prefix"/lib/librockchip_mpp.so*
    )
    cat > "$build_dir/one-kvm-cross.txt" <<EOF
[binaries]
c = '$CC'
cpp = '$CXX'
ar = '$AR'
strip = '$triplet-strip'
pkgconfig = 'pkg-config'
[host_machine]
system = 'linux'
cpu_family = '$processor'
cpu = '$cpu'
endian = 'little'
EOF
    (
        cd rkrga
        if [[ -n "${OPENWRT_CROSS:-}" ]]; then
            patch -p1 < "$script_dir/patches/librga-portable-c-linkage.patch"
        fi
        meson setup build "--prefix=$prefix" --libdir=lib "--cross-file=$build_dir/one-kvm-cross.txt" \
            --buildtype=release --default-library=static "-Dcpp_args=$rga_cpp_args" \
            -Dlibdrm=false -Dlibrga_demo=false
        ninja -C build
        ninja -C build install
        # Upstream uses shared_library; retain the existing archive assembly.
        mapfile -d '' objects < <(find build -name '*.o' -print0)
        "$AR" rcs "$prefix/lib/librga.a" "${objects[@]}"
        "$RANLIB" "$prefix/lib/librga.a"
        sed -i 's/^Libs:.*$/& -lstdc++ -lm -lpthread/' "$prefix/lib/pkgconfig/librga.pc"
        rm -f "$prefix"/lib/librga.so*
    )
    if [[ -n "${OPENWRT_CROSS:-}" ]]; then
        ffmpeg_pkg_config="$PKG_CONFIG"
    else
        ffmpeg_pkg_config="$build_dir/one-kvm-pkg-config"
        cat > "$ffmpeg_pkg_config" <<EOF
#!/bin/sh
export PKG_CONFIG_LIBDIR=$prefix/lib/pkgconfig:/usr/lib/$triplet/pkgconfig
export PKG_CONFIG_PATH=""
export PKG_CONFIG_SYSROOT_DIR=""
exec pkg-config "\$@"
EOF
        chmod +x "$ffmpeg_pkg_config"
    fi
    hardware=("--prefix=$prefix" "--cross-prefix=$triplet-" "--arch=$processor"
        --target-os=linux --enable-cross-compile "--pkg-config=$ffmpeg_pkg_config"
        --enable-rkmpp --enable-rkrga --disable-vaapi --enable-v4l2-m2m
        --enable-decoder=mjpeg --enable-decoder=mjpeg_rkmpp
        --enable-encoder=h264_rkmpp --enable-encoder=hevc_rkmpp
        --enable-encoder=h264_v4l2m2m --enable-encoder=hevc_v4l2m2m)
elif [[ -n "${OPENWRT_CROSS:-}" ]]; then
    hardware=("--prefix=$prefix" "--cross-prefix=$triplet-" "--arch=$processor"
        --target-os=linux --enable-cross-compile --pkg-config-flags=--static
        "--pkg-config=$PKG_CONFIG"
        --disable-autodetect --enable-v4l2-m2m --enable-decoder=mjpeg
        --enable-encoder=h264_v4l2m2m --enable-encoder=hevc_v4l2m2m)
else
    hardware=(--enable-vaapi --enable-libmfx --disable-hwaccels
        --enable-encoder=h264_vaapi --enable-encoder=hevc_vaapi
        --enable-encoder=vp8_vaapi --enable-encoder=vp9_vaapi
        --enable-encoder=h264_qsv --enable-encoder=hevc_qsv)
fi
if [[ -n "${OPENWRT_CROSS:-}" && "$architecture" != x86_64 ]]; then
    hardware+=(--disable-autodetect --pkg-config-flags=--static)
fi
checkout nyanmisaka/ffmpeg-rockchip.git "$FFMPEG_ROCKCHIP_REV" "$build_dir/ffmpeg-build/ffmpeg-rockchip"
if [[ "$architecture" == arm64 || "$architecture" == armv7 ]]; then
    patch -p1 < "$script_dir/patches/ffmpeg-rkmpp-buffer-error-log.patch"
fi
if [[ -n "$triplet" ]]; then
    patch_file=/tmp/ffmpeg-v4l2-size.patch
    if [[ -n "${OPENWRT_CROSS:-}" ]]; then
        patch_file="$script_dir/patches/0001-v4l2-m2m-reject-undersized-encoder-format.patch"
    fi
    patch -p1 < "$patch_file"
fi
./configure --enable-gpl --enable-version3 --disable-shared --enable-static --enable-pic \
    --enable-libdrm --enable-libx264 --enable-libx265 --enable-libvpx \
    --disable-programs --disable-doc --disable-htmlpages --disable-manpages \
    --disable-podpages --disable-txtpages --disable-network --disable-protocols \
    --disable-avformat --disable-swscale --disable-swresample --disable-avfilter \
    --disable-avdevice --disable-postproc --disable-decoders --disable-encoders \
    --enable-encoder=libx264 --enable-encoder=libx265 \
    --enable-encoder=libvpx_vp8 --enable-encoder=libvpx_vp9 \
    --disable-muxers --disable-demuxers --disable-parsers \
    --enable-parser=h264 --enable-parser=hevc --enable-parser=vp8 --enable-parser=vp9 \
    --disable-bsfs --enable-bsf=h264_mp4toannexb --enable-bsf=hevc_mp4toannexb \
    --disable-indevs --disable-outdevs --disable-filters --disable-debug "${hardware[@]}"
install_make
cd /
rm -rf "$build_dir/ffmpeg-build" "$build_dir/one-kvm-cross.txt" "$build_dir/one-kvm-pkg-config"

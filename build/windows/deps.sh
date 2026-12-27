#!/usr/bin/env bash
set -euo pipefail

target=$1
prefix=$ONE_KVM_LIBS_PATH
mkdir -p "$prefix"/{include,lib/pkgconfig}
work=$(mktemp -d "$prefix/tmp.XXXXXX")
trap 'rm -rf "$work"' EXIT
src=$work/src
while read -r sha name repo; do
    mkdir -p "$src/$name"
    curl -fsSL --retry 3 "https://codeload.github.com/${repo%/*}/tar.gz/${repo##*/}" -o "$work/$name.tgz"
    echo "$sha  $work/$name.tgz" | sha256sum -c -
    tar xf "$work/$name.tgz" --strip-components=1 -C "$src/$name"
done <build/windows/sources.lock

# Drop the GNU linker option and CMake policies removed in CMake 4.
sed -i '/LDFLAGSCLI=.*--image-base/d' "$src/x264/configure"
sed -i '/cmake_policy(SET .* OLD)/d' "$src/x265/source/CMakeLists.txt"

jobs=${CARGO_BUILD_JOBS:-$(nproc)}
case "$target" in
    x86_64-*) arch=x86_64; ssl=mingw64 ;;
    i686-*) arch=x86; ssl=mingw ;;
esac
sdk=$XWIN_CACHE_DIR/xwin
export INCLUDE="$sdk/crt/include;$sdk/sdk/include/ucrt;$sdk/sdk/include/um;$sdk/sdk/include/shared;$sdk/sdk/include/winrt"
export LIB="$sdk/crt/lib/$arch;$sdk/sdk/lib/um/$arch;$sdk/sdk/lib/ucrt/$arch"
cd "$work"

# Use the MSVC ABI even for projects with Unix-style configure scripts.
cat >cc <<WRAPPER
#!/bin/bash
exec clang --target=$target -fuse-ld=lld -idirafter "$sdk/crt/include" -idirafter "$sdk/sdk/include/ucrt" -idirafter "$sdk/sdk/include/um" -idirafter "$sdk/sdk/include/shared" -D_CRT_SECURE_NO_WARNINGS -Wno-unused-command-line-argument "\$@"
WRAPPER
chmod +x cc
cc=$PWD/cc
(
    mkdir -p openssl && cd openssl
    CC=$cc AR=llvm-ar RANLIB=llvm-ranlib \
    perl "$src/openssl/Configure" "$ssl" no-asm no-shared no-module no-tests no-apps no-docs \
        no-makedepend no-zlib no-capieng no-async --prefix="$prefix" --libdir=lib
    make -j "$jobs" build_libs
    cp libssl.a "$prefix/lib/libssl.lib"
    cp libcrypto.a "$prefix/lib/libcrypto.lib"
    mkdir -p "$prefix/include/openssl"
    cp "$src"/openssl/include/openssl/*.h "$prefix/include/openssl/"
    cp include/openssl/*.h "$prefix/include/openssl/"
)

cmake_build() {
    local name=$1 source=$2
    shift 2
    cmake -DCMAKE_INSTALL_PREFIX="$prefix" -G Ninja -S "$src/$source" -B "$name" \
        -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR="$arch" \
        -DCMAKE_C_COMPILER=clang-cl -DCMAKE_CXX_COMPILER=clang-cl \
        -DCMAKE_C_COMPILER_TARGET="$target" -DCMAKE_CXX_COMPILER_TARGET="$target" \
        -DCMAKE_LINKER="$(command -v lld-link)" -DCMAKE_AR="$(command -v llvm-lib)" \
        -DCMAKE_RC_COMPILER=llvm-rc -DCMAKE_MT=llvm-mt -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_TRY_COMPILE_CONFIGURATION=Release -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded \
        -DCMAKE_POLICY_DEFAULT_CMP0091=NEW -DCMAKE_POLICY_VERSION_MINIMUM=3.5 "$@"
}
cmake_build jpeg jpeg -DENABLE_SHARED=OFF -DWITH_CRT_DLL=OFF
ninja -C jpeg -j "$jobs" turbojpeg-static jpeg-static
cp jpeg/turbojpeg-static.lib "$prefix/lib/turbojpeg.lib"
cp jpeg/jpeg-static.lib "$prefix/lib/jpeg.lib"
cp "$src"/jpeg/src/*.h jpeg/jconfig.h "$prefix/include/"

cmake_build opus opus -DOPUS_DISABLE_INTRINSICS=ON -DOPUS_STATIC_RUNTIME=ON
ninja -C opus -j "$jobs" opus
cp opus/opus.lib "$prefix/lib/"

cmake_build x265 x265/source -DENABLE_SHARED=OFF -DENABLE_CLI=OFF -DSTATIC_LINK_CRT=ON -DENABLE_ASSEMBLY=OFF -DCMAKE_CXX_FLAGS="/EHsc /clang:-mmmx /clang:-w"
ninja -C x265 -j "$jobs" x265-static
cp x265/x265-static.lib "$prefix/lib/"
cp "$src/x265/source/x265.h" x265/x265_config.h "$prefix/include/"

(
    mkdir -p yuv && cd yuv
    cp -r "$src"/yuv/include/* "$prefix/include/"
    printf '%s\n' "$src"/yuv/source/*.cc | xargs -P "$jobs" -n1 clang-cl --target="$target" \
        /nologo /MT /c /O2 /DHAVE_JPEG -I"$prefix/include"
    llvm-lib -out:"$prefix/lib/yuv.lib" ./*.obj
)
(
    mkdir -p mfx && cd mfx
    dispatch=$src/mfx/api/mfx_dispatch/windows
    cp "$src"/mfx/api/include/*.h "$prefix/include/"
    find "$dispatch/src" -name '*.cpp' ! -name '*_uwp.cpp' -print0 | xargs -0 -P "$jobs" -n1 \
        clang-cl --target="$target" /nologo /MT /c /O2 /EHsc /DMFX_D3D11_ENABLED /DUNICODE /D_UNICODE \
        -I"$dispatch/include" -I"$prefix/include"
    llvm-lib -out:"$prefix/lib/libmfx.lib" ./*.obj
)

export CC=$cc AR=llvm-ar RANLIB=llvm-ranlib
(
    mkdir -p x264 && cd x264
    "$src/x264/configure" --host="${target%%-*}-w64-mingw32" --enable-static --prefix="$prefix" \
        --extra-cflags="-I$src/x264/extras" --disable-cli --disable-asm --disable-opencl --disable-avs --disable-swscale
    # clang accepts the 64-byte stack flag, but MSVC callers do not guarantee it.
    sed -i 's/-mstack-alignment=64/-fno-strict-aliasing/;s/-ffast-math//;s/-std=gnu99/-std=c11/' config.mak
    sed -i 's/#define STACK_ALIGNMENT 64/#define STACK_ALIGNMENT 4/' config.h
    make -j "$jobs" libx264.a
    cp libx264.a "$prefix/lib/libx264.lib"
    cp "$src/x264/x264.h" x264_config.h "$prefix/include/"
)
(
    mkdir -p vpx && cd vpx
    LD=$cc CXX=$cc NM=llvm-nm STRIP=llvm-strip "$src/vpx/configure" --target=generic-gnu \
        --disable-examples --disable-tools --disable-docs --disable-unit-tests --disable-multithread \
        --disable-runtime-cpu-detect --prefix="$prefix"
    make -j "$jobs" libvpx.a
    cp libvpx.a "$prefix/lib/vpx.lib"
    mkdir -p "$prefix/include/vpx"
    cp "$src"/vpx/vpx/*.h "$prefix/include/vpx/"
)

export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
cp -rT "$src/amf/amf/public/include" "$prefix/include/AMF"
cp -r "$src/nv/include/ffnvcodec" "$prefix/include/"
sed "s|@@PREFIX@@|$prefix|g" "$src/nv/ffnvcodec.pc.in" >"$PKG_CONFIG_LIBDIR/ffnvcodec.pc"
pc() {
    printf 'Name: %s\nDescription: %s\nVersion: %s\nLibs: -L%s/lib -l%s\nCflags: -I%s/include\n' \
        "$1" "$1" "$2" "$prefix" "$3" "$prefix" >"$PKG_CONFIG_LIBDIR/$1.pc"
}
pc vpx 1.15.2 vpx
pc x264 0.164 libx264
pc x265 3.4 x265-static

mkdir -p ffmpeg && cd ffmpeg
"$src/ffmpeg/configure" --prefix="$prefix" --toolchain=msvc --enable-cross-compile \
    --arch="$arch" --target-os=win32 --cc="clang-cl --target=$target" --cxx="clang-cl --target=$target" \
    --ld=lld-link --ar=llvm-ar --nm=llvm-nm --extra-cflags="-MT -I$prefix/include" --extra-ldflags="-libpath:$prefix/lib" \
    --disable-everything --disable-autodetect --disable-programs --disable-doc --disable-debug \
    --disable-avfilter --disable-swscale --disable-swresample --disable-x86asm \
    --enable-indev=dshow --enable-decoder=mjpeg,h264 --enable-gpl --enable-libx264 --enable-libx265 --enable-libvpx \
    --enable-amf --enable-ffnvcodec --enable-nvenc --enable-libmfx --enable-d3d11va --enable-dxva2 \
    --enable-encoder=mjpeg,libx264,libx265,libvpx_vp8,libvpx_vp9,h264_amf,hevc_amf,h264_nvenc,hevc_nvenc,h264_qsv,hevc_qsv
make -j "$jobs" install
for lib in avcodec avdevice avformat avutil; do
    mv "$prefix/lib/lib$lib.a" "$prefix/lib/$lib.lib"
done

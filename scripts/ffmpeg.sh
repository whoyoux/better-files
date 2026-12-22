#!/usr/bin/env bash
# Build the ffmpeg that ships inside the app: LGPL only, no GPL or nonfree parts.
# macOS needs autoconf, automake, libtool, meson, ninja and pkg-config.
# Windows runs this in an MSYS2 UCRT64 shell with gcc, make, nasm and the same tools.
set -euo pipefail
sources=(
    ca9648b3add91f598ae8fecdddc18d8e58adc210efff22fd14a3ed39664aa7da https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz
    1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a https://github.com/webmproject/libvpx/archive/refs/tags/v1.17.0.tar.gz
    6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1 https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz
    be89390f13a5c9b2388ce0f44a5e89364a20c1c57ce46d382b1fcc3967057577 https://github.com/sekrit-twc/zimg/archive/refs/tags/release-3.0.6.tar.gz
    ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e https://downloads.videolan.org/pub/videolan/dav1d/1.5.5/dav1d-1.5.5.tar.xz
    2255bc74d038b95aa4be30f5f66322c2176acbdb90ada1851db6993536fbeaf7 https://github.com/FFmpeg/nv-codec-headers/archive/refs/tags/n13.1.15.0.tar.gz
    0f521ad98041f8001147cded4a660127f18b1c27a801a5cd691bda1fa48381be https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/v1.5.3/AMF-headers-v1.5.3.tar.gz
)
root="$PWD/target/ffmpeg"
work="$root/build"
prefix="$work/prefix"
rm -rf "$root"
mkdir -p "$work" "$prefix/include" "$prefix/lib/pkgconfig"
cd "$work"
for ((i = 0; i < ${#sources[@]}; i += 2)); do
    file="$i-${sources[i + 1]##*/}"
    curl -fsSL --retry 5 --retry-all-errors -o "$file" "${sources[i + 1]}"
    if command -v sha256sum >/dev/null; then sum=(sha256sum); else sum=(shasum -a 256); fi
    echo "${sources[i]}  $file" | "${sum[@]}" -c -
    tar xf "$file"
done

jobs=$(getconf _NPROCESSORS_ONLN)
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
export CFLAGS="-O3" CXXFLAGS="-O3"
if [[ "$(uname -s)" == Darwin ]]; then
    export MACOSX_DEPLOYMENT_TARGET=11.0
    vpx=(--target=arm64-darwin20-gcc)
    name=ffmpeg
    native=(--enable-videotoolbox --enable-audiotoolbox --enable-pthreads --cc=clang --enable-neon)
else
    vpx=(--target=x86_64-win64-gcc)
    name=ffmpeg.exe
    native=(--enable-mediafoundation --enable-d3d11va --enable-dxva2 --enable-ffnvcodec --enable-nvenc
        --enable-nvdec --enable-cuvid --enable-amf --enable-w32threads --extra-ldflags=-static)
    # zlib comes from MSYS2. macOS has its own.
    cp "$MINGW_PREFIX/lib/libz.a" "$prefix/lib/"
    make -C nv-codec-headers-* install PREFIX="$prefix"
    cp -R AMF-headers-*/AMF "$prefix/include/" 2>/dev/null || cp -R amf-headers-*/AMF "$prefix/include/"
fi

(cd libvpx-* && ./configure "${vpx[@]}" --prefix="$prefix" --disable-examples --disable-tools --disable-docs \
    --disable-unit-tests --enable-vp9-highbitdepth --enable-runtime-cpu-detect --enable-pic && make -j"$jobs" && make install)
(cd opus-* && ./configure --prefix="$prefix" --disable-shared --enable-static --disable-doc --disable-extra-programs \
    && make -j"$jobs" && make install)
(cd zimg-* && ./autogen.sh && ./configure --prefix="$prefix" --disable-shared --enable-static && make -j"$jobs" && make install)
(cd dav1d-* && meson setup out --prefix="$prefix" --libdir=lib --buildtype=release --default-library=static \
    -Denable_tools=false -Denable_tests=false && ninja -C out install)

(cd ffmpeg-* && ./configure --prefix="$prefix" --pkg-config=pkg-config --pkg-config-flags=--static \
    --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib" \
    --disable-autodetect --disable-doc --disable-debug --disable-network --disable-ffplay --disable-ffprobe \
    --disable-indevs --enable-indev=lavfi --disable-outdevs --enable-zlib \
    --enable-libvpx --enable-libopus --enable-libzimg --enable-libdav1d "${native[@]}" \
    || { tail -40 ffbuild/config.log; exit 1; }
    grep -q '^#define CONFIG_GPL 0' config.h
    make -j"$jobs")
cp ffmpeg-*/"$name" "$root/$name"
strip "$root/$name"

# It must not need any library that the system does not have.
if [[ "$(uname -s)" == Darwin ]]; then
    foreign=$(otool -L "$root/$name" | tail -n +2 | grep -v '^\s*/System/\|^\s*/usr/lib/' || true)
else
    foreign=$(objdump -p "$root/$name" | grep 'DLL Name' | grep -i 'Name: *\(lib\|zlib\)' || true)
fi
[[ -z "$foreign" ]] || { echo "Unexpected libraries: $foreign"; exit 1; }
# The application shows this text. Commit it after changing a version above.
{
    echo 'Better Files runs ffmpeg as a separate program to convert videos.'
    echo 'It is licensed under the GNU LGPL 2.1 or later. The other parts have the licenses below.'
    echo "How it is built: https://github.com/whoyoux/better-files/blob/main/scripts/ffmpeg.sh"
    echo 'Source code:'
    for ((i = 1; i < ${#sources[@]}; i += 2)); do echo "    ${sources[i]}"; done
    for file in ffmpeg-*/COPYING.LGPLv2.1 libvpx-*/LICENSE libvpx-*/PATENTS opus-*/COPYING zimg-*/COPYING dav1d-*/COPYING; do
        printf '\n==== %s ====\n\n' "$file"
        cat "$file"
    done
} > "$root/../../assets/LICENSE-FFMPEG.txt"
rm -rf "$work"
"$root/$name" -hide_banner -version
"$root/$name" -hide_banner -encoders | grep -E 'videotoolbox|_mf|nvenc|amf|vpx|opus'
ls -l "$root"

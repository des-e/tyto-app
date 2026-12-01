#!/usr/bin/env bash
# Build the ffmpeg Tyto ships, from source: build-ffmpeg.sh <output file>
#
# Runs on macOS and in MSYS2 MINGW64. Everything ffmpeg decodes by itself stays on; on top of that come
# the encoders of the screen recorder (src/screen/encoder.rs) and TLS from the system. GPL because of x264.
set -euo pipefail

out=$1
work=$PWD/target/ffmpeg
prefix=$work/prefix
jobs=$(getconf _NPROCESSORS_ONLN 2>/dev/null || nproc)
mkdir -p "$work" "$prefix"

# fetch <name> <repository> <tag or branch> <commit>: a moved tag must not change what is built.
fetch() {
    [ -d "$work/$1" ] || git clone -q "$2" "$work/$1" -b "$3" --depth "${5:-1}"
    test "$(git -C "$work/$1" rev-parse HEAD)" = "$4" || { echo "$1: $3 is not $4" >&2; exit 1; }
}
fetch ffmpeg https://github.com/FFmpeg/FFmpeg.git n9.0.3 76c070aa057b590b75343e848f8b98b03c496572
fetch x264 https://code.videolan.org/videolan/x264.git stable b35605ace3ddf7c1a5d67a2eb553f034aef41d55

export PKG_CONFIG_PATH=$prefix/lib/pkgconfig
(
    cd "$work/x264"
    ./configure --prefix="$prefix" --enable-static --enable-pic --disable-cli --disable-opencl
    make -j"$jobs"
    make install
)

flags=(--prefix="$prefix" --enable-gpl --enable-version3 --disable-autodetect --disable-doc --disable-debug
    --disable-ffplay --disable-ffprobe --enable-static --disable-shared --enable-libx264 --enable-zlib)
case "$(uname -s)" in
    Darwin)
        export MACOSX_DEPLOYMENT_TARGET=12.0
        flags+=(--enable-videotoolbox --enable-audiotoolbox --enable-securetransport --enable-bzlib
            --extra-cflags="-I$prefix/include -mmacosx-version-min=12.0"
            --extra-ldflags="-L$prefix/lib -mmacosx-version-min=12.0")
        ;;
    MINGW*)
        flags+=(--enable-schannel --enable-mediafoundation --enable-ffnvcodec --enable-nvenc --enable-amf --enable-libvpl
            --enable-d3d11va --enable-dxva2 --enable-w32threads --pkg-config-flags=--static
            --extra-cflags="-I$prefix/include" --extra-ldflags="-static -L$prefix/lib" --extra-libs=-lstdc++)
        ;;
esac
cd "$work/ffmpeg"
./configure "${flags[@]}" || { tail -40 ffbuild/config.log; exit 1; }
make -j"$jobs"
cd - >/dev/null
binary=$work/ffmpeg/ffmpeg
[ -f "$binary.exe" ] && binary=$binary.exe
strip "$binary"
mkdir -p "$(dirname "$out")"
cp "$binary" "$out"
chmod 755 "$out"
"$out" -hide_banner -version | head -3

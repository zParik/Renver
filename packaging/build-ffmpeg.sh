#!/bin/sh
# Builds the FFmpeg that Renver is shipped with and puts it into DIR.
#   packaging/build-ffmpeg.sh windows DIR   DLLs and programs, with all that
#       FFmpeg brings itself, x264, and what NVIDIA and AMD cards need
#   packaging/build-ffmpeg.sh linux DIR     static libraries that go into nvr,
#       with only what nvr uses. The small copies use the installed ffmpeg.
# Needs git, make, nasm and a C compiler, for Windows also clang, llvm and
# mingw-w64-gcc.
set -eu

case "$#:${1-}" in 2:windows | 2:linux) ;; *) echo "usage: $0 windows|linux DIR" >&2; exit 2 ;; esac
system=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
host=x86_64-w64-mingw32

work=$(mktemp -d "${TMPDIR:-/var/tmp}/renver-ffmpeg.XXXXXX")
trap 'rm -rf "$work"' EXIT

# git checks the content against the commit, so no checksum is needed.
# Keep the commits in step with packaging/windows/SOURCES.txt.
get() {
    git init -q "$work/$1"
    git -C "$work/$1" fetch -q --depth 1 --filter=blob:none "$2" "$3"
    if [ $# -gt 3 ]; then git -C "$work/$1" sparse-checkout set "$4"; fi
    git -C "$work/$1" -c remote.origin.url="$2" -c remote.origin.promisor=true checkout -q "$3"
}
get ffmpeg https://github.com/FFmpeg/FFmpeg.git b19b76de5528db185d0887a931957afbb16d3194
[ $system = linux ] || get x264 https://code.videolan.org/videolan/x264.git 0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee
get nvidia https://github.com/FFmpeg/nv-codec-headers.git f2053071ea93137255b6dcf42e9b4c9e0965a44e
[ $system = linux ] || get amd https://github.com/GPUOpen-LibrariesAndSDKs/AMF.git 57ee0cfb0e1a08d9041f77435653794c1b012be0 amf/public/include

deps=$work/deps
mkdir -p "$deps/include"
make -s -C "$work/nvidia" PREFIX="$deps" install >/dev/null

# --disable-autodetect keeps out whatever the building computer has installed.
build() {
    cd "$work/ffmpeg"
    PKG_CONFIG_LIBDIR=$deps/lib/pkgconfig ./configure --prefix="$out" --pkg-config=pkg-config \
        --disable-autodetect --disable-doc --disable-debug --enable-ffnvcodec --enable-nvenc \
        "$@" >"$work/configure.log" 2>&1 || { tail -20 "$work/configure.log" ffbuild/config.log; exit 1; }
    make -s -j"$(nproc)" install >"$work/make.log" 2>&1 || { tail -30 "$work/make.log"; exit 1; }
}

if [ $system = linux ]; then
    build --enable-pic --disable-programs --disable-everything --disable-avdevice --disable-avfilter --disable-swscale --disable-swresample \
        --enable-encoder=h264_nvenc,hevc_nvenc,av1_nvenc,aac --enable-muxer=mp4 --enable-protocol=file
    cp COPYING.LGPLv2.1 "$out/LICENSE.txt"
    exit
fi

cp -r "$work/amd/amf/public/include" "$deps/include/AMF"
(
    cd "$work/x264"
    ./configure --host=$host --cross-prefix=$host- --prefix="$deps" --enable-static --enable-pic \
        --disable-cli --disable-lavf --disable-swscale >/dev/null
    make -s -j"$(nproc)" install >/dev/null
)
# gfxcapture is in C++, whose library would have to be shipped too.
build --arch=x86_64 --target-os=mingw32 --cross-prefix=$host- --pkg-config-flags=--static \
    --extra-cflags="-I$deps/include" --extra-ldflags="-L$deps/lib -static-libgcc" --extra-libs="-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic" \
    --disable-static --enable-shared --disable-ffplay \
    --enable-gpl --enable-version3 --enable-libx264 --enable-w32threads \
    --enable-nvdec --enable-cuvid --enable-cuda-llvm --enable-amf \
    --enable-d3d11va --enable-dxva2 --disable-filter=gfxcapture
cp COPYING.GPLv3 "$out/LICENSE.txt"

# A DLL of the compiler would be missing on every other computer.
for file in "$out"/bin/*.dll "$out"/bin/*.exe; do
    if $host-objdump -p "$file" | grep -iE 'DLL Name: (libstdc|libgcc|libwinpthread)'; then
        echo "$file needs a DLL that is not shipped." >&2
        exit 1
    fi
done

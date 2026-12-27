#!/bin/sh
# Builds the FFmpeg that Renver is shipped with and puts it into DIR.
#   packaging/build-ffmpeg.sh windows DIR   DLLs and programs, with all that
#       FFmpeg brings itself, x264, and what NVIDIA, AMD and Intel need
#   packaging/build-ffmpeg.sh linux DIR     static libraries that go into nvr,
#       with only what nvr uses. The small copies use the installed ffmpeg.
# Needs git, make, nasm and a C compiler, for Linux also the headers of libva
# and libdrm, for Windows also clang, llvm, cmake and mingw-w64-gcc.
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
# Version 12.1, not the newest: FFmpeg refuses every driver that is older than
# these headers. 12.1 takes 530 and newer, 13.1 only 610 and newer, which does
# not exist for GTX 900 and 1000 or Quadro M and P cards.
get nvidia https://github.com/FFmpeg/nv-codec-headers.git 7c8e7fc751f803c672b42c37d9199c8a4f98b327
[ $system = linux ] || get amd https://github.com/GPUOpen-LibrariesAndSDKs/AMF.git 57ee0cfb0e1a08d9041f77435653794c1b012be0 amf/public/include
[ $system = linux ] || get vpl https://github.com/intel/libvpl.git d77f9195cf495b937631607333288fd917ae8939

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

# FFmpeg calls libva and libdrm for AMD and Intel graphics. A computer with an
# NVIDIA card may not have them, and nvr would not start there. So each of these
# functions becomes a jump to the one in the library, which is opened when nvr
# starts. Without the library they return 0, and FFmpeg says that there is no
# such device.
on_demand() {
    names=$(nm -u "$out"/lib/libavutil.a "$out"/lib/libavcodec.a | sed -nE 's/^ +U ((va|drm)[A-Z][A-Za-z0-9]*)$/\1/p' | sort -u)
    [ -n "$names" ] || { echo "FFmpeg was built without VA-API." >&2; exit 1; }
    {
        echo '#include <dlfcn.h>'
        echo 'static long none(void) { return 0; }'
        index=0
        for name in $names; do
            echo "__asm__(\".text; .globl $name; .hidden $name; .type $name, @function; $name: jmp *renver_on_demand+$((index * 8))(%rip)\");"
            index=$((index + 1))
        done
        echo "__attribute__((visibility(\"hidden\"))) void *renver_on_demand[$index];"
        echo 'static const char *const names[] = {'
        for name in $names; do echo "\"$name\","; done
        echo '};'
        cat <<'C'
__attribute__((constructor)) static void find(void) {
    void *libraries[] = {dlopen("libva.so.2", RTLD_LAZY), dlopen("libva-drm.so.2", RTLD_LAZY), dlopen("libdrm.so.2", RTLD_LAZY)};
    for (unsigned i = 0; i < sizeof names / sizeof *names; i++) {
        void *found = 0;
        for (int j = 0; j < 3 && !found; j++)
            if (libraries[j]) found = dlsym(libraries[j], names[i]);
        renver_on_demand[i] = found ? found : (void *)none;
    }
}
C
    } > "$work/on_demand.c"
    cc -O2 -fPIC -c "$work/on_demand.c" -o "$work/on_demand.o"
    # It is used by both, and libavutil comes last when nvr is linked.
    ar rs "$out/lib/libavutil.a" "$work/on_demand.o" 2>/dev/null
    sed -i -E 's/ -l(va|va-drm|drm)( |$)/ /g; s/ -l(va|va-drm|drm)( |$)/ /g' "$out"/lib/pkgconfig/*.pc
}

if [ $system = linux ]; then
    mkdir -p "$deps/lib/pkgconfig"
    for name in libva libva-drm libdrm; do
        cp "$(pkg-config --variable=pcfiledir $name)/$name.pc" "$deps/lib/pkgconfig/"
    done
    build --enable-vaapi --enable-libdrm --enable-pic --disable-programs --disable-everything --disable-avdevice --disable-avfilter --disable-swscale --disable-swresample \
        --enable-encoder=h264_nvenc,hevc_nvenc,av1_nvenc,h264_vaapi,hevc_vaapi,av1_vaapi,mpeg4,aac --enable-muxer=mp4 --enable-protocol=file
    on_demand
    cp COPYING.LGPLv2.1 "$out/LICENSE.txt"
    exit
fi

cp -r "$work/amd/amf/public/include" "$deps/include/AMF"
(
    cd "$work/x264"
    ./configure --host=$host --cross-prefix=$host- --prefix="$deps" --enable-static --enable-pic \
        --disable-cli --disable-lavf --disable-swscale >"$work/x264.log" 2>&1 || { cat "$work/x264.log" >&2; exit 1; }
    make -s -j"$(nproc)" install >/dev/null
)
cmake -S "$work/vpl" -B "$work/vpl/build" -DCMAKE_INSTALL_PREFIX="$deps" -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=AMD64 -DCMAKE_C_COMPILER=$host-gcc \
    -DCMAKE_CXX_COMPILER=$host-g++ -DCMAKE_RC_COMPILER=$host-windres \
    -DBUILD_SHARED_LIBS=OFF -DBUILD_TESTS=OFF -DBUILD_EXAMPLES=OFF -DINSTALL_EXAMPLES=OFF >"$work/vpl.log" 2>&1 &&
    cmake --build "$work/vpl/build" -j"$(nproc)" --target install >>"$work/vpl.log" 2>&1 || { tail -30 "$work/vpl.log" >&2; exit 1; }
# It is in C++, and FFmpeg is linked as C.
sed -i 's/^Libs: .*/& -l:libstdc++.a/' "$deps/lib/pkgconfig/vpl.pc"
# gfxcapture is in C++, whose library would have to be shipped too.
build --arch=x86_64 --target-os=mingw32 --cross-prefix=$host- --pkg-config-flags=--static \
    --extra-cflags="-I$deps/include" --extra-ldflags="-L$deps/lib -static-libgcc" --extra-libs="-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic" \
    --disable-static --enable-shared --disable-ffplay \
    --enable-gpl --enable-version3 --enable-libx264 --enable-w32threads \
    --enable-nvdec --enable-cuvid --enable-cuda-llvm --enable-amf \
    --enable-d3d11va --enable-dxva2 --enable-libvpl --disable-filter=gfxcapture
cp COPYING.GPLv3 "$out/LICENSE.txt"
cp "$work/vpl/LICENSE" "$out/LICENSE-libvpl.txt"

# A DLL of the compiler would be missing on every other computer.
for file in "$out"/bin/*.dll "$out"/bin/*.exe; do
    if $host-objdump -p "$file" | grep -iE 'DLL Name: (libstdc|libgcc|libwinpthread)'; then
        echo "$file needs a DLL that is not shipped." >&2
        exit 1
    fi
done

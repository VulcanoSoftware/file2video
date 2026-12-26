#!/usr/bin/env bash
# Builds the FFmpeg that goes into the released programs; only used in CI.
#
#   scripts/build_ffmpeg.sh PLATFORM OUTPUT [WORK]
#
# OUTPUT gets ffmpeg, ffprobe and LICENSE. Everything comes from the exact
# commits below, so that a mirror cannot change what is built. The Linux and
# Windows programs are made on Linux (with zig and mingw-w64), those for macOS
# on macOS.
set -euo pipefail

platform=$1
mkdir -p "$2"
output=$(cd "$2" && pwd)
work=${3:-$(mktemp -d)}
mkdir -p "$work/src" "$work/bin"
work=$(cd "$work" && pwd)
prefix=$work/install
jobs=$(getconf _NPROCESSORS_ONLN)

# source NAME COMMIT URL...: every URL is tried.
source_code() {
    local name=$1 commit=$2 url try
    shift 2
    git init -q "$work/src/$name"
    for try in 1 2 3; do
        for url in "$@"; do
            if git -C "$work/src/$name" fetch -q --depth 1 "$url" "$commit"; then
                git -C "$work/src/$name" checkout -q --force "$commit"
                return
            fi
        done
        sleep $((try * 10))
    done
    echo "could not download $name" >&2
    return 1
}

github=https://github.com
source_code zlib da607da739fa6047df13e66a2af6b8bec7c2a498 $github/madler/zlib # 1.3.2
source_code x264 31e19f92f00c7003fa115047ce50978bc98c3a0d \
    https://code.videolan.org/videolan/x264.git $github/mirror/x264 # stable
source_code vpx 6df3ec34557879fff673706f4a1d9fbd0f3a6f0e $github/webmproject/libvpx # 1.17.0
source_code dav1d fea5342874fecce9020b0580073962b1e4999b15 \
    $github/videolan/dav1d https://code.videolan.org/videolan/dav1d.git # 1.6.0
source_code ffmpeg b591b1fc0f69af869a2462963b96ef8aeeb456b6 $github/FFmpeg/FFmpeg # 8.1.4

export PKG_CONFIG_LIBDIR=$prefix/lib/pkgconfig PKG_CONFIG_PATH=
unset CFLAGS CXXFLAGS LDFLAGS
flags=() x264=() vpx=() extra_ldflags= extra_libs= exe=
nvidia=false

wrap() { # wrap NAME COMMAND...: a program for builds that want one word
    local name=$1
    shift
    printf '#!/bin/sh\nexec %s "$@"\n' "$*" > "$work/bin/$name"
    chmod +x "$work/bin/$name"
}

system=linux
case $platform in
    *aarch64) cpu=aarch64 vpx_cpu=arm64 ;;
    *) cpu=x86_64 vpx_cpu=x86_64 ;;
esac
case $platform in
    linux-*)
        # An old C library, so that it runs on almost any Linux.
        case $platform in
            linux-static-*)
                target=$cpu-linux-musl
                extra_ldflags=-static
                ;;
            *)
                target=$cpu-linux-gnu.2.17
                nvidia=true
                ;;
        esac
        wrap cc "${ZIG:-python3 -m ziglang}" cc -target "$target"
        wrap c++ "${ZIG:-python3 -m ziglang}" c++ -target "$target"
        wrap ar "${ZIG:-python3 -m ziglang}" ar
        wrap ranlib "${ZIG:-python3 -m ziglang}" ranlib
        export CC=$work/bin/cc CXX=$work/bin/c++ AR=$work/bin/ar RANLIB=$work/bin/ranlib
        strip=strip
        vpx+=(--target="$vpx_cpu-linux-gcc")
        flags+=(--cc="$CC" --cxx="$CXX" --ar="$AR" --ranlib="$RANLIB")
        ;;
    windows-x86_64)
        system=windows exe=.exe nvidia=true
        cross=x86_64-w64-mingw32-
        # This variant has the threads that C++ needs.
        wrap cc ${cross}gcc-posix
        wrap c++ ${cross}g++-posix
        export CC=$work/bin/cc CXX=$work/bin/c++ AR=${cross}ar RANLIB=${cross}ranlib
        strip=${cross}strip
        extra_ldflags=-static
        extra_libs=-lstdc++ # libvpl does not say that it needs this
        x264+=(--host=x86_64-w64-mingw32 --cross-prefix=$cross)
        vpx+=(--target=x86_64-win64-gcc)
        flags+=(--enable-cross-compile --target-os=mingw32 --arch=x86_64 --cross-prefix=$cross
            --cc="$CC" --cxx="$CXX" --pkg-config=pkg-config --enable-w32threads
            --enable-d3d11va --enable-dxva2 --enable-amf --enable-libvpl
            --disable-filter=amf_capture) # does not compile with these headers
        ;;
    macos-*)
        system=darwin
        [[ $cpu = aarch64 ]] && apple=arm64 || apple=x86_64
        export MACOSX_DEPLOYMENT_TARGET=11.0
        wrap cc clang -arch $apple
        wrap c++ clang++ -arch $apple
        export CC=$work/bin/cc CXX=$work/bin/c++ AR=ar RANLIB=ranlib
        strip=strip
        x264+=(--host=$cpu-apple-darwin)
        # The numbers are the versions of Darwin that belong to macOS 11.
        vpx+=(--target="$vpx_cpu-darwin20-gcc")
        flags+=(--cc="$CC" --cxx="$CXX" --arch=$cpu --target-os=darwin
            --enable-videotoolbox --enable-audiotoolbox)
        [[ $(uname -m) = "$apple" ]] || flags+=(--enable-cross-compile)
        ;;
    *)
        echo "unknown platform $platform" >&2
        exit 1
        ;;
esac

cat > "$work/cross.ini" <<END
[binaries]
c = '$CC'
cpp = '$CXX'
ar = '$AR'
strip = '$strip'
[host_machine]
system = '$system'
cpu_family = '$cpu'
cpu = '$cpu'
endian = 'little'
END

if $nvidia; then
    # Not the newest: those refuse to work with the drivers of a year ago.
    source_code nvidia 43d91706e097565f57b311e567f0219838bcc2f6 $github/FFmpeg/nv-codec-headers # 11.1.5.3
    make -C "$work/src/nvidia" -s install PREFIX="$prefix"
    flags+=(--enable-ffnvcodec --enable-nvenc --enable-cuda)
fi
if [[ $system = windows ]]; then
    # The oldest that FFmpeg accepts: the driver may not be older than this.
    source_code amf 16f7d73e0b45c473e903e46981ed0b91efc4c091 \
        $github/GPUOpen-LibrariesAndSDKs/AMF # 1.4.36
    mkdir -p "$prefix/include/AMF"
    cp -R "$work/src/amf/amf/public/include/." "$prefix/include/AMF"
    source_code vpl 614c133fb0996eb3058af8ad297cbe7c8db01b31 $github/intel/libvpl # 2.18.0
    cmake -S "$work/src/vpl" -B "$work/vpl" -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=AMD64 \
        -DCMAKE_C_COMPILER="$CC" -DCMAKE_CXX_COMPILER="$CXX" -DCMAKE_RC_COMPILER=${cross}windres \
        -DCMAKE_INSTALL_PREFIX="$prefix" -DCMAKE_INSTALL_LIBDIR=lib -DBUILD_SHARED_LIBS=OFF \
        -DBUILD_TESTS=OFF -DBUILD_EXAMPLES=OFF -DINSTALL_EXAMPLES=OFF
    cmake --build "$work/vpl" -j "$jobs"
    cmake --install "$work/vpl"
fi

echo "=== zlib"
cd "$work/src/zlib"
# Only the library; its own scripts do not know every compiler here.
"$CC" -O3 -DZ_HAVE_UNISTD_H -c adler32.c crc32.c deflate.c inflate.c inffast.c inftrees.c \
    trees.c zutil.c compress.c uncompr.c
"$AR" rcs libz.a ./*.o
mkdir -p "$prefix/lib" "$prefix/include"
cp libz.a "$prefix/lib"
cp zlib.h zconf.h "$prefix/include"

echo "=== x264"
mkdir -p "$work/x264" && cd "$work/x264"
"$work/src/x264/configure" --prefix="$prefix" --enable-static --enable-pic --disable-cli \
    --disable-opencl ${x264[@]+"${x264[@]}"}
make -s -j "$jobs" install-lib-static

echo "=== libvpx"
mkdir -p "$work/vpx" && cd "$work/vpx"
LD=$CC "$work/src/vpx/configure" --prefix="$prefix" "${vpx[@]}" --enable-static --disable-shared \
    --enable-pic --disable-examples --disable-tools --disable-docs --disable-unit-tests \
    --enable-vp9-highbitdepth --enable-runtime-cpu-detect --disable-debug-libs
make -s -j "$jobs" install

echo "=== dav1d"
meson setup "$work/dav1d" "$work/src/dav1d" --prefix "$prefix" --libdir lib --buildtype release \
    --default-library static -Denable_tools=false -Denable_tests=false --cross-file "$work/cross.ini"
meson install -C "$work/dav1d" --quiet

echo "=== FFmpeg"
mkdir -p "$work/ffmpeg" && cd "$work/ffmpeg"
"$work/src/ffmpeg/configure" --prefix="$prefix" --disable-autodetect --disable-debug --disable-doc \
    --disable-ffplay --disable-network --disable-shared --enable-static --enable-gpl \
    --enable-zlib --enable-libx264 --enable-libvpx --enable-libdav1d \
    --pkg-config-flags=--static --extra-version=file2video \
    --extra-cflags="-I$prefix/include" \
    --extra-ldflags="-L$prefix/lib $extra_ldflags" --extra-libs="$extra_libs" "${flags[@]}" ||
    { tail -n 60 ffbuild/config.log; exit 1; }
if [[ $system = linux ]]; then
    # An old C library has this function, but zig has no header for it.
    sed -i 's/^#define HAVE_SYSCTL 1/#define HAVE_SYSCTL 0/' config.h
fi
make -s -j "$jobs" ffmpeg$exe ffprobe$exe

for name in ffmpeg ffprobe; do
    cp "$name$exe" "$output/"
    $strip "$output/$name$exe"
    # Apple Silicon only starts programs with a signature, and strip changes it.
    [[ $system != darwin ]] || codesign --force --sign - "$output/$name"
done
{
    echo "This program contains FFmpeg, which it starts as a separate program. FFmpeg was"
    echo "built by scripts/build_ffmpeg.sh of file2video. That script names the exact source"
    echo "code, and anyone can build it again with it. FFmpeg and the libraries in it have"
    echo "these licenses; the whole is available under the GNU General Public License,"
    echo "version 2 or later."
    for file in ffmpeg/LICENSE.md ffmpeg/COPYING.GPLv2 ffmpeg/COPYING.LGPLv2.1 x264/COPYING \
        vpx/LICENSE vpx/PATENTS dav1d/COPYING zlib/LICENSE amf/LICENSE.txt vpl/LICENSE; do
        [[ -f $work/src/$file ]] || continue
        printf '\n\n======== %s ========\n\n' "$file"
        cat "$work/src/$file"
    done
} > "$output/LICENSE"
ls -l "$output"

#!/usr/bin/env bash
# Builds the shipped Linux host with Zig against glibc 2.31, so it runs on Ubuntu 22.04 and newer
# whatever system builds it: FFmpeg, SDL3 and gt_native.
#
#   build_host.sh ZIG OUT [cmake options for runtime/native]
#
# HEADERS: include folders (space separated) holding X11/, xcb/, xkbcommon/, GL/, pulse/, alsa/, libudev.h,
# zlib.h, zconf.h and openssl/ (default /usr/include and /usr/include/x86_64-linux-gnu). PKG_CONFIG_PATH must
# find x11 for SDL's windows. Leaves OUT/host/{gt_native,hdart.zip,libav*.so*,libsw*.so*}; give those to make_game_source.py.
set -euo pipefail

[[ $# -ge 2 ]] || { echo "usage: $0 ZIG OUT [cmake options]" >&2; exit 2; }
zig=$(realpath "$1")
mkdir -p "$2"
out=$(realpath "$2")
shift 2
repo=$(cd "$(dirname "$0")/../.." && pwd)
target=x86_64-linux-gnu.2.31

# Only these headers from the building system: everything else is Zig's glibc of the target.
inc=$out/include
rm -rf "$inc"
mkdir -p "$inc"
for name in X11 xcb xkbcommon GL pulse alsa asoundlib.h libudev.h zlib.h zconf.h openssl; do
    found=
    for dir in ${HEADERS:-/usr/include /usr/include/x86_64-linux-gnu}; do
        if [[ -e $dir/$name ]]; then
            mkdir -p "$inc/$name" 2>/dev/null || true
            if [[ -d $dir/$name ]]; then cp -rL "$dir/$name/." "$inc/$name/"; else rmdir "$inc/$name"; cp -L "$dir/$name" "$inc/$name"; fi
            found=1
        fi
    done
    [[ -n $found ]] || { echo "build_host: no $name in HEADERS" >&2; exit 1; }
done

# Zig as the compiler. CMake and configure want one program each.
tool() { printf '#!/bin/sh\nexec "%s" %s "$@"\n' "$zig" "$2" >"$out/$1" && chmod +x "$out/$1"; }
tool cc "cc -target $target"
tool cxx "c++ -target $target"
tool ar ar
tool ranlib ranlib

export CC=$out/cc CXX=$out/cxx AR=$out/ar RANLIB=$out/ranlib
# __FILE__ and debug paths name the source tree, not the folders of the building PC.
prefix_map="-ffile-prefix-map=$out=build -ffile-prefix-map=$repo=."
FFMPEG_ROOT=$out/ffmpeg bash "$repo/third_party/build_ffmpeg.sh"
CFLAGS="-isystem $inc $prefix_map" SDL3_ROOT=$out/sdl3 bash "$repo/third_party/build_sdl3.sh"
# SDL builds without what it cannot find: a host without windows or sound must not ship.
config=$out/sdl3/build/include-config-release/build_config/SDL_build_config.h
for driver in VIDEO_DRIVER_X11 AUDIO_DRIVER_PULSEAUDIO AUDIO_DRIVER_ALSA; do
    grep -q "^#define SDL_$driver 1" "$config" || { echo "build_host: SDL has no $driver (see PKG_CONFIG_PATH, CMAKE_PREFIX_PATH)" >&2; exit 1; }
done

lib=/usr/lib/x86_64-linux-gnu
cmake -S "$repo/runtime/native" -B "$out/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_C_COMPILER="$CC" -DCMAKE_CXX_COMPILER="$CXX" -DCMAKE_ASM_COMPILER="$CC" \
    -DCMAKE_AR="$AR" -DCMAKE_RANLIB="$RANLIB" \
    -DCMAKE_C_FLAGS="-isystem $inc $prefix_map" -DCMAKE_CXX_FLAGS="-isystem $inc $prefix_map" \
    -DCMAKE_SKIP_BUILD_RPATH=ON -DCMAKE_EXE_LINKER_FLAGS='-Wl,-rpath,$ORIGIN' \
    -DZLIB_INCLUDE_DIR="$inc" -DZLIB_LIBRARY="$lib/libz.so" \
    -DOPENSSL_INCLUDE_DIR="$inc" -DOPENSSL_CRYPTO_LIBRARY="$lib/libcrypto.so" \
    -DGT_FFMPEG_ROOT="$out/ffmpeg/install" -DGT_SDL3_DIR="$out/sdl3/install" "$@"
cmake --build "$out/build" --target gt_native

rm -rf "$out/host"
mkdir -p "$out/host"
cp "$out/build/gt_native" "$out/build/hdart.zip" "$out/host/"
for name in libavformat libavcodec libavutil libswscale; do
    cp -L "$out"/ffmpeg/install/lib/$name.so.?? "$out/host/" 2>/dev/null || cp -L "$out"/ffmpeg/install/lib/$name.so.? "$out/host/"
done
strip --strip-debug "$out"/host/gt_native "$out"/host/lib*
echo "host in $out/host: glibc up to $(objdump -T "$out"/host/gt_native "$out"/host/lib* 2>/dev/null | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"

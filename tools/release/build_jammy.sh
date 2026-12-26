#!/usr/bin/env bash
# The AppImage built inside Ubuntu 22.04 (jammy.Dockerfile), so that every file in it runs on glibc 2.35:
# Ubuntu 22.04. Takes bundle.py's inputs, all of them inside this repository:
#
#   build_jammy.sh --game-source DIR --zig ARCHIVE --ffmpeg DIR
#
# --game-source holds the host of build_host.sh, --ffmpeg its FFmpeg install. The host's Rust and Node
# toolchains are used inside the container. Prints the newest glibc any program in the AppImage asks for
# and fails when it is above 2.35. Result: work/jammy/target/release/bundle/appimage/.
set -euo pipefail

repo=$(cd "$(dirname "$0")/../.." && pwd)
work=$repo/work/jammy
mkdir -p "$work/home" "$work/target"
docker build -q --target build -t gtbeyond-jammy-build - <"$repo/tools/release/jammy.Dockerfile" >/dev/null

rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
node_bin=$(dirname "$(node -p process.execPath)")
tauri=$(sed -n 's/^TAURI_CLI_VERSION=//p' "$repo/tools/release/pins.env")

in_jammy() {
    docker run --rm --user "$(id -u):$(id -g)" --shm-size=1g \
        -v "$repo:$repo" -v "$(realpath "$repo/work"):$(realpath "$repo/work")" \
        -v "$rustup_home:/rustup:ro" -v "$cargo_home/bin:/cargo/bin:ro" \
        -v "$cargo_home/registry:/cargo/registry" -v "$cargo_home/git:/cargo/git" -v "$node_bin/..:/node:ro" \
        -e HOME="$work/home" -e RUSTUP_HOME=/rustup -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR="$work/target" \
        -e CARGO_BUILD_BUILD_DIR="$work/build" -e PATH=/cargo/bin:/node/bin:/usr/bin:/bin \
        -e APPIMAGE_EXTRACT_AND_RUN=1 -e CARGO_BUILD_JOBS="${JOBS:-4}" --cpuset-cpus=0-11 -w "$repo" gtbeyond-jammy-build "$@"
}

mkdir -p "$cargo_home/git"
rm -rf "$work/target/release/bundle"
in_jammy nice -n 19 python3 tools/release/bundle.py --tauri "npx --yes @tauri-apps/cli@$tauri" "$@"

# Every program and library the download carries, the game's host among them.
in_jammy bash -c '
    set -euo pipefail
    cd "$CARGO_TARGET_DIR/release/bundle/appimage"
    rm -rf squashfs-root
    ./*.AppImage --appimage-extract >/dev/null
    find squashfs-root -type f -exec file {} + | sed -n "s/: *ELF .*//p" | while read -r elf; do
        v=$(objdump -T "$elf" 2>/dev/null | grep -o "GLIBC_[0-9][0-9.]*" | sort -uV | tail -1 || true)
        [[ -z $v ]] || echo "${v#GLIBC_} $elf"
    done | sort -V >glibc.txt
    rm -rf squashfs-root
    echo "newest glibc asked for: $(tail -1 glibc.txt), of $(wc -l <glibc.txt) programs and libraries"
    newest=$(tail -1 glibc.txt | cut -d" " -f1)
    [[ $(printf "%s\n2.35\n" "$newest" | sort -V | tail -1) == 2.35 ]]
'

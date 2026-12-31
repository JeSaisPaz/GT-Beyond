#!/usr/bin/env bash
# The fresh-home acceptance of a release: from an empty home, choose the disc, let GT Beyond build the game,
# Play to the game's main menu. Run on a hidden display (e.g. Xvfb :98, 1280x800) with xdotool and
# ImageMagick's import; without FUSE set APPIMAGE_EXTRACT_AND_RUN=1.
#
#   DISPLAY=:98 accept.sh "GT Beyond.AppImage" "Gran Turismo.iso" OUT
#   accept.sh --jammy "GT Beyond.AppImage" "Gran Turismo.iso" OUT     inside a plain Ubuntu 22.04 (Docker), on its own screen
#
# OUT gets one screenshot per step (disc, build, home, menu) and the game's data folder logs.
# Exit status 0 when the game reached its menu and wrote its first save.
set -euo pipefail

if [[ ${1:-} == --jammy ]]; then
    shift
    [[ $# == 3 ]] || { echo "usage: $0 --jammy APPIMAGE ISO OUT" >&2; exit 2; }
    here=$(realpath "$0")
    app=$(realpath "$1") iso=$(realpath "$2") out=$(realpath -m "$3")
    mkdir -p "$out"
    docker build -q --target run -t gtbeyond-jammy-run - <"$(dirname "$here")/jammy.Dockerfile" >/dev/null
    exec docker run --rm --init --user "$(id -u):$(id -g)" --shm-size=1g \
        -v "$here:$here:ro" -v "$app:$app:ro" -v "$iso:$iso:ro" -v "$out:$out" \
        -e APPIMAGE_EXTRACT_AND_RUN=1 gtbeyond-jammy-run \
        bash -c 'Xvfb :99 -screen 0 1280x800x24 -nolisten tcp >/dev/null 2>&1 & sleep 2; DISPLAY=:99 exec bash "$0" "$@"' \
        "$here" "$app" "$iso" "$out"
fi
[[ $# == 3 ]] || { echo "usage: DISPLAY=:N $0 APPIMAGE ISO OUT" >&2; exit 2; }
app=$(realpath "$1") iso=$(realpath "$2") out=$(realpath -m "$3")
: "${DISPLAY:?run on a hidden display}"
mkdir -p "$out"
rm -rf "${out:?}"/*
mkdir -p "$out/home"
ln -s "$iso" "$out/home/"
data="$out/home/.local/share/GT Beyond"

# Without the question about a newer version, which would take the keys below.
export HOME=$out/home GDK_BACKEND=x11 GT_BEYOND_NO_UPDATE=1
unset WAYLAND_DISPLAY XDG_DATA_HOME XDG_CONFIG_HOME XDG_CACHE_HOME XDG_RUNTIME_DIR GT_BEYOND_HOME GT_AT3WAV
setsid "$app" >"$out/gt-beyond.log" 2>&1 &
pid=$!
trap 'kill -KILL -- -$pid 2>/dev/null || true' EXIT

window() { xdotool search --name "$1" 2>/dev/null | tail -1; }
key() { xdotool windowfocus --sync "$(window '^GT Beyond$')" key "$@"; sleep 2; }
shot() { import -window root "$out/$1.png"; }
stage() { grep -o '"stage": "[a-z_]*"' "$data/setup.json" 2>/dev/null | cut -d'"' -f4 || true; }
# wait_for SECONDS WHAT TEST...: until TEST succeeds while the launcher runs.
wait_for() {
    local limit=$((SECONDS + $1)) what=$2
    shift 2
    until "$@"; do
        kill -0 $pid 2>/dev/null || { echo "accept: the launcher ended while waiting for $what" >&2; exit 1; }
        ((SECONDS < limit)) || { shot timeout; echo "accept: no $what" >&2; exit 1; }
        sleep 1
    done
    echo "accept: $what after ${SECONDS} s"
}
at_stage() { [[ $(stage) == "$1" ]]; }
has_window() { [[ -n $(window "$1") ]]; }

wait_for 120 "launcher window" has_window '^GT Beyond$'
sleep 15
shot 1-disc
key Return
key Return
wait_for 900 "build" at_stage build
sleep 15
shot 2-build
wait_for 2400 "end of the build" at_stage save_import
sleep 3
key Down
key Return
wait_for 60 "home" at_stage "done"
sleep 10
shot 3-home
# A fresh home after a build asks about the HD tracks download; choose "No thanks".
key Right
key Return
sleep 3
key Return
wait_for 120 "game window" has_window '^Gran Turismo$'
# Start through the logos, the movie and the title until the game writes its first save.
saved() {
    [[ -d $data/memstick/PSP/SAVEDATA/UCES01245-GAMEDAT ]] && return 0
    local game
    game=$(window '^Gran Turismo$')
    [[ -n $game ]] || { echo "accept: the game ended; see $data/logs" >&2; exit 1; }
    if ((SECONDS % 20 < 2)); then
        xdotool windowfocus --sync "$game" keydown Return
        sleep 0.5
        xdotool keyup Return
    fi
    return 1
}
wait_for 900 "first save" saved
sleep 30
[[ -n $(window '^Gran Turismo$') ]] || { echo "accept: the game ended after saving" >&2; exit 1; }
shot 4-menu
cp -r "$data/logs" "$out/logs"
echo "accept: main menu reached; screenshots in $out"

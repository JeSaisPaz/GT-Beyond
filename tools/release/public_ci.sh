#!/usr/bin/env bash
# Runs what the public repositories' CI runs, on the folder export_public.sh wrote, before anything is pushed:
#
#   public_ci.sh DEST        (GLSLANG_VALIDATOR=PATH when glslangValidator is not on the PATH)
#
# The commands are those of the two ci.yml files, without the installing of tools and system libraries.
set -euo pipefail
dest=$(realpath "$1")

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp -R "$dest/GT-Beyond" "$dest/GT-PSP-Decomp" "$work/"
unset NODE_PATH

cd "$work/GT-Beyond"
npm ci --silent --prefix rust/launcher/ui
npm test --prefix rust/launcher/ui --if-present
cargo test --locked --manifest-path rust/Cargo.toml -p gtcore -p workshop-client -p gt-build -p launcher
python3 tools/release/public_check.py
python3 -m unittest discover tools/release

cd "$work/GT-PSP-Decomp"
cargo check --locked --workspace --all-targets --manifest-path rust/Cargo.toml
npm ci --silent --prefix tools/adhoc
node tools/gtts/compiler/tests/run.mjs
node --test tools/gtts/compiler/tests/prelude_*.test.mjs tools/gtts/lib/tests/*.test.mjs
node tools/gtts/prelude.mjs --check
node tools/gtts/lib/gen.mjs --check
python3 tools/gtts/live/run.py --check
cargo test --locked --manifest-path rust/Cargo.toml -p gtts-vm -p gtts-vm-ffi -p gtmod -p repo-server
bash third_party/build_ffmpeg.sh
bash third_party/fetch_lcs_recomp.sh
mkdir -p work/sdl3/install/include
cmake -S runtime -B work/tests -G Ninja -DCMAKE_BUILD_TYPE=Release -DGT_BUILD_NATIVE=ON \
    ${GLSLANG_VALIDATOR:+-DGLSLANG_VALIDATOR=$GLSLANG_VALIDATOR}
# The targets of GT-PSP-Decomp's ci.yml.
cmake --build work/tests --target $(sed -n '/--target gt_adhoc_run/,/native_bridge_tests$/p' .github/workflows/ci.yml |
    sed 's/.*--target//; s/\\$//')
ctest --test-dir work/tests -E '^vfpu_|^raw_hooks$|^native_boot_smoke$' --no-tests=error --output-on-failure
GT_ADHOC_RUN="$PWD/work/tests/gt_adhoc_run" node tools/gtts/compiler/tests/opt.test.mjs
node tools/gtts/compiler/tests/vm/run.mjs
cmake -S runtime/hle/tests -B work/hle -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build work/hle
ctest --test-dir work/hle --no-tests=error --output-on-failure
echo "public CI: both repositories pass (the rewritten C is not compiled here)"

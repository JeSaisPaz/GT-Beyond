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
cargo test --locked --manifest-path rust/Cargo.toml -p gtcore -p gt-build -p launcher
python3 tools/release/public_check.py
python3 -m unittest discover tools/release

cd "$work/GT-PSP-Decomp"
cargo check --locked --workspace --all-targets --manifest-path rust/Cargo.toml
npm ci --silent --prefix tools/adhoc
node tools/gtts/compiler/tests/run.mjs
node --test tools/gtts/compiler/tests/prelude_*.test.mjs
node tools/gtts/prelude.mjs --check
node tools/gtts/lib/gen.mjs --check
python3 tools/gtts/live/run.py --check
mkdir -p work/sdl3/install/include
cmake -S runtime -B work/tests -G Ninja -DCMAKE_BUILD_TYPE=Release ${GLSLANG_VALIDATOR:+-DGLSLANG_VALIDATOR=$GLSLANG_VALIDATOR}
cmake --build work/tests --target gtts_bridge_tests
ctest --test-dir work/tests -R '^gtts_bridge$' --no-tests=error --output-on-failure
echo "public CI: both repositories pass (the rewritten C is not compiled here)"

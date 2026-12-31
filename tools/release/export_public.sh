#!/usr/bin/env bash
# Writes the two public repositories into local folders: DEST/GT-Beyond (the launcher) and
# DEST/GT-PSP-Decomp (the decompilation and runtime). Each holds the committed files of its
# path list (paths-*.txt) as one new commit, without this repository's history.
#
# It only writes under DEST. No remote is ever added, so nothing can be pushed from here.
# Ends with public_check.py --history on both and fails when either has findings.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
author_name=JeSaisPaz
author_email=JeSaisPaz@users.noreply.github.com

[[ $# == 1 ]] || { echo "usage: $0 DEST" >&2; exit 2; }
dest=$(realpath -m "$1")
case "$dest/" in
    "$repo"/*) echo "export_public: DEST must be outside this repository" >&2; exit 2 ;;
esac
if [[ -e $dest && -n $(ls -A "$dest") ]]; then
    echo "export_public: $dest is not empty" >&2
    exit 2
fi

# The workspace members each repository has (rust/Cargo.toml).
declare -A members=(
    [GT-Beyond]='"carmesh", "carpaint", "carread", "carrender", "gtcar", "gtcore", "workshop-client", "gt-build", "launcher", "sandbox", "discbox", "gttrack", "trackmake", "trackprep", "hdart", "hdtracks"'
    [GT-PSP-Decomp]='"carmesh", "carpaint", "carread", "carrender", "gtcar", "gtcore", "workshop-client", "gtts-vm", "gtts-vm-ffi", "gtmod", "repo-server", "ptr32", "r9", "hdart", "hdtracks", "gttrack", "trackmake", "trackprep", "sandbox", "discbox"'
)

status=0
for name in GT-Beyond GT-PSP-Decomp; do
    out="$dest/$name"
    mkdir -p "$out"
    mapfile -t paths < <(sed -e 's/#.*//' -e 's/[[:space:]]*$//' -e '/^$/d' "$here/paths-${name,,}.txt")
    git -C "$repo" archive --format=tar HEAD -- "${paths[@]}" | tar -x -C "$out"
    if [[ -d $here/overlay/$name ]]; then
        cp -R "$here/overlay/$name/." "$out/"
    fi
    # Our PC keeps the PSP toolchain and test host in a folder of their own; elsewhere they are in the home
    # folder itself. The name is written in two halves, so that this file is not rewritten.
    ours=sandbox/relean
    ours+=-tools/
    { grep -rlZ "$ours" "$out" || true; } | xargs -0r sed -i "s#$ours##g"
    sed -i "s/^members = .*/members = [${members[$name]}]/" "$out/rust/Cargo.toml"
    # The patched resvg is for hdart alone, and only the runtime's repository has both.
    [[ -d $out/rust/hdart ]] || sed -i '/^\[patch\.crates-io\]/,/^resvg = /d' "$out/rust/Cargo.toml"
    # Drops the other crates' packages from the lock file; the versions stay.
    cargo metadata --offline --format-version 1 --manifest-path "$out/rust/Cargo.toml" >/dev/null

    git -c init.templateDir= init -q -b main "$out"
    git -C "$out" add --all --force
    git -C "$out" -c user.name="$author_name" -c user.email="$author_email" -c commit.gpgsign=false \
        -c core.hooksPath=/dev/null commit -q -m "Initial public release"
    [[ -z $(git -C "$out" remote) ]] || { echo "export_public: $out has a remote" >&2; exit 1; }

    echo "== $name: $(git -C "$out" ls-files | wc -l) files"
    python3 "$here/public_check.py" --history --repo "$out" || status=1
done
exit $status

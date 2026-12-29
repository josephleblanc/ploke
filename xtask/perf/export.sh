#!/usr/bin/env bash
# Packs the sources of commits for `cargo xtask perf compare`, which runs this by itself.
#
# Run it by hand where the history is, if the commits are missing where the tool runs:
#   xtask/perf/export.sh /tmp/perf-commits.tar.xz <A> <B>
#   cargo xtask perf compare <A> <B> --counts --commits /tmp/perf-commits.tar.xz
#
# The archive has one folder for each commit, and `names` says which name stands for which.
# "." stands for the files as they are now.
set -euo pipefail

if [ $# -lt 2 ]; then
    echo "usage: $0 <archive> <commit>..." >&2
    exit 2
fi
archive=$(realpath "$1")
shift
cd "$(dirname "$0")/../.."

# What ploke-tui is built from. The crates left out hold most of the bytes, and it uses none.
sources=(Cargo.toml Cargo.lock crates proc_macros fixtures
    ':!crates/ploke-egui' ':!crates/ploke-eval' ':!crates/ploke-selection-score')

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

for name in "$@"; do
    if [ "$name" = . ]; then
        folder=files
        mkdir -p "$stage/$folder"
        git ls-files -z --cached --others --exclude-standard -- "${sources[@]}" |
            while IFS= read -r -d '' file; do
                # A deleted file is still listed.
                if [ -f "$file" ]; then printf '%s\0' "$file"; fi
            done |
            tar --create --null --files-from=- |
            tar --extract --directory="$stage/$folder"
    else
        folder=$(git rev-parse --verify --end-of-options "$name^{commit}")
        mkdir -p "$stage/$folder"
        git archive "$folder" -- "${sources[@]}" | tar --extract --directory="$stage/$folder"
    fi
    printf '%s %s\n' "$folder" "$name" >>"$stage/names"
done

# At level 9 xz looks back 64 MB, so what the commits share is stored once.
XZ_OPT=-9 tar --create --xz --file="$archive" --directory="$stage" .

#!/usr/bin/env bash
# Expands the types of `modelled.rs` with other versions of `serde` and `thiserror`, and those of `modelled_first.rs` with
# those of `thiserror` 1. This runs procedural macros, and downloads packages into a folder of its own:
#
#     ./versions.sh /tmp/versions "1.0.228 1.0.230" "2.0.17" "1.0.68"
#     EXPANDED=/tmp/versions cargo test -p ploke-mbe --test all modelled -- --ignored
#
# The test then saves in `versions.txt` which of them make the impls of `src/modelled.rs`.
set -euo pipefail
cd "$(dirname "$0")"
source ./without_bodies.sh
made=$1
mkdir -p "$made"
export RUSTC_BOOTSTRAP=1 CARGO_HOME="$made/cargo" CARGO_TARGET_DIR="$made/target"

expand() { # file, name of the result, dependencies
    folder="$made/$2"
    mkdir -p "$folder"
    printf '[package]\nname = "%s"\nedition = "2024"\n[lib]\npath = "%s"\n[workspace]\n[dependencies]\n%b' \
        "$1" "$PWD/$1.rs" "$3" > "$folder/Cargo.toml"
    if cargo rustc --manifest-path "$folder/Cargo.toml" -- -Zunpretty=expanded > "$folder/text" 2> "$folder/errors"; then
        without_bodies < "$folder/text" > "$made/$2.txt"
    else
        echo "$2 does not build: $(grep -m1 '^error' "$folder/errors")"
    fi
}
serde() { echo "serde = { version = \"=$1\", features = [\"derive\"] }\nserde_derive = \"=$1\"\n"; }
error() { echo "thiserror = \"=$1\"\n"; }

for version in $2; do expand modelled "serde-$version" "$(serde "$version")$(error 2.0.18)"; done
for version in $3; do expand modelled "thiserror-$version" "$(serde 1.0.230)$(error "$version")"; done
for version in $4; do expand modelled_first "thiserror-$version" "$(error "$version")"; done

#!/bin/sh
# The table of the packages, from the lock file. Run from the root of the workspace; nothing is changed in the repository.
# `cargo metadata` and `cargo tree` read the lock file only (--locked --offline); one `cargo check` with a lint forced to
# warn counts the `unsafe` that the build compiles; the rest is python3 with the standard library only.
#
#   DEPS_DATA=target/deps sh docs/active/agents/2027-01-01_dependencies/scripts/make.sh
#
# Needs the network for crates.io (one request a second), the two repositories of cargo-vet and RustSec, the nine audit
# files of the registries, and `git ls-remote` of each repository of a package. `cargo vet` is optional (see the end).
set -e
S=$(dirname "$0")
D=${DEPS_DATA:-target/deps}
mkdir -p "$D/audits" "$D/cratesio"
export DEPS_DATA="$D" PLOKE_ROOT="$PWD"

# 1. The set: the graph of the lock file as cargo prints it (x86_64 Linux)
cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-unknown-linux-gnu > "$D/meta.json"
cargo metadata --format-version 1 --locked --offline > "$D/meta_all.json"
T="--locked --offline"
X="--target x86_64-unknown-linux-gnu"
P="--prefix none"
cargo tree $T $X -p ploke-tui -e normal $P > "$D/tree_tui_normal.txt"
cargo tree $T $X -p ploke-tui -e normal,build $P > "$D/tree_tui_nb.txt"
cargo tree $T $X -p ploke-tui -e normal,build $P -f "{p} [{f}]" > "$D/tree_tui_nb_feat.txt"
cargo tree $T $X --workspace -e normal,build $P > "$D/tree_ws_nb.txt"
cargo tree $T $X --workspace -e normal,build,dev $P > "$D/tree_ws_nbd.txt"
cargo tree $T --target all --workspace -e normal,build,dev $P > "$D/tree_all.txt"
cargo tree $T $X -p ploke-eval -e normal,build $P > "$D/tree_eval_nb.txt"
cargo tree $T $X --workspace --exclude ploke-eval -e normal,build $P > "$D/tree_ws_noeval_nb.txt"
cargo tree $T $X --workspace --exclude ploke-eval -e normal,build,dev $P > "$D/tree_ws_noeval_nbd.txt"
cargo tree $T --target all --workspace --exclude ploke-eval -e normal,build,dev $P > "$D/tree_all_noeval.txt"
cargo tree $T $X -p ploke-tui -e normal,build --prefix depth --no-dedupe > "$D/tree_tui_depth.txt"
cargo tree $T $X --workspace -e normal,build --prefix depth --no-dedupe > "$D/tree_ws_depth.txt"
cargo tree $T $X --workspace -e normal,build,dev --prefix depth --no-dedupe > "$D/tree_wsd_depth.txt"

# 2. The `unsafe` that the build compiles: the lint unsafe_code forced to warn for every package
RUSTFLAGS="--cap-lints allow --force-warn unsafe_code" cargo check --workspace --tests --locked --offline --message-format=json > "$D/check.json" 2> "$D/check.err"

python3 "$S/set.py"
python3 "$S/unsafe_text.py"
python3 "$S/unsafe_rustc.py"

# 3. The public lists: cargo-vet (its source for the rules, registry.toml, the nine audit files) and RustSec
[ -d "$D/cargo-vet" ] || git clone --quiet --depth 1 https://github.com/mozilla/cargo-vet "$D/cargo-vet"
[ -d "$D/advisory-db" ] || git clone --quiet --depth 1 https://github.com/rustsec/advisory-db "$D/advisory-db"
python3 "$S/fetch_audits.py"

# 4. crates.io, politely; the tag of the repository; the cache and the runs of cargo-vet
python3 "$S/cratesio.py" fetch
python3 "$S/vcs.py"
python3 "$S/vet_cache.py"
# cargo-vet 0.10.5 built from the clone (`cargo install --root "$PWD/$D/cargo-vet-root" --locked --path "$D/cargo-vet"`), run as
# `cargo vet` so that cargo sets $CARGO. The runs are not --locked: the imports.lock that a `regenerate imports` leaves
# behind keeps only what vetted the packages of the moment (storage.rs `prune_imports`) and loses the rest. cargo-vet asks
# the crates.io index itself; vet-cache/crates-io-cache.json, made by vet_cache.py, answers it. It writes nothing.
if command -v cargo-vet > /dev/null; then
  for st in supply-chain supply-chain-run; do mkdir -p "$D/$st"; cp "$S/store/config.toml" "$D/$st/"; echo '[audits]' > "$D/$st/audits.toml"; : > "$D/$st/imports.lock"; done
  python3 "$S/store/policies.py" >> "$D/supply-chain-run/config.toml"
  cargo vet fmt --store-path "$PWD/$D/supply-chain-run" > /dev/null
  cargo vet dump-graph --store-path "$PWD/$D/supply-chain" --cache-dir "$PWD/$D/vet-cache" --output-format json --verbose=off > "$D/vet-graph.json"
  cargo vet check --store-path "$PWD/$D/supply-chain" --cache-dir "$PWD/$D/vet-cache" --output-format json --no-registry-suggestions --verbose=off > "$D/vet-run.json" || true
  cargo vet check --store-path "$PWD/$D/supply-chain-run" --cache-dir "$PWD/$D/vet-cache" --output-format json --no-registry-suggestions --verbose=off > "$D/vet-run-safe-to-run.json" || true
fi

# 5. Everything else
python3 "$S/usage.py"
python3 "$S/exclusive.py"
python3 "$S/vet.py"
python3 "$S/audit.py"
python3 "$S/vet_compare.py"
python3 "$S/table.py"
python3 "$S/summary.py"

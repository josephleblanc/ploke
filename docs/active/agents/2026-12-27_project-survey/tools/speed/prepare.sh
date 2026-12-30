#!/bin/bash
# prepare.sh <name> <commit> : puts the sources of one version, and the driver package for it, in cmp-perf/.
# Runs on the local computer (it uses git). cmp-perf/ must not be ignored by git, or vwt does not send it.
set -e
name=$1 commit=$(git rev-parse --short=9 "$2^{commit}")
root=$(git rev-parse --show-toplevel); to=$root/cmp-perf; drv=$to/drv-$name
rm -rf "$to/$name"; mkdir -p "$to/$name" "$drv"
git -C "$root" archive "$commit" -- Cargo.toml Cargo.lock crates proc_macros fixtures \
  ':!crates/ploke-egui' ':!crates/ploke-eval' ':!crates/ploke-selection-score' | tar x -C "$to/$name"
echo "$commit" > "$drv/commit"
batch=; grep -rq 'fn expand_type_contexts' "$to/$name/crates/ploke-db/src" && batch='"batch"'
# `causes` takes apart how nomon lists items, which later versions no longer do.
causes=; [ "$name" = nomon ] && causes=1
gaps=; grep -qs "pub fn gaps(" "$to/$name/crates/ploke-db/src/macro_calls.rs" && gaps=1
cp "$to/$name/Cargo.lock" "$drv/Cargo.lock"
cat > "$drv/Cargo.toml" <<T
[package]
name = "cmp-$name"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[features]
batch = []
causes = []
gaps = []
default = [$(IFS=,; list=($batch ${causes:+\"causes\"} ${gaps:+\"gaps\"}); echo "${list[*]}")]

[[bin]]
name = "cmp-$name"
path = "../../docs/active/agents/2026-12-27_project-survey/tools/speed/main.rs"

[dependencies]
ploke-tui = { path = "../$name/crates/ploke-tui" }
ploke-core = { path = "../$name/crates/ploke-core" }
ploke-db = { path = "../$name/crates/ploke-db" }
ploke-embed = { path = "../$name/crates/ingest/ploke-embed" }
ploke-io = { path = "../$name/crates/ploke-io" }
ploke-rag = { path = "../$name/crates/ploke-rag" }
syn_parser = { path = "../$name/crates/ingest/syn_parser", features = ["typed_type_graph"] }
cozo = "0.7.6"
libc = "0.2"
serde_json = "1"
tempfile = "3"
tokio = { version = "1", features = ["full"] }
tracing = "0.1"
tracing-subscriber = "0.3"
uuid = "1"

[patch.crates-io]
graph_builder = { git = "https://github.com/josephleblanc/graph", package = "graph_builder" }
T
echo "$name $commit batch=[$batch] causes=[$causes] gaps=[$gaps]"

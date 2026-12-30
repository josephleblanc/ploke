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
# The only changes to the sources. Without the two variables: 384 numbers, and the vector index is made. Made-up vectors get the length 1 as those
# of models have, or they are too far apart for a search, which leaves out what is farther than 100.
perl -0pi -e 's/(fn new_mock\(\) -> Self \{.*?dimensions: )384/$1std::env::var("CMP_DIMS").map_or(384, |n| n.parse().expect("a number"))/s' "$to/$name/crates/ingest/ploke-embed/src/indexer/mod.rs"
perl -pi -e 's{\(scaled \* 2\.0\) - 1\.0}{((scaled * 2.0) - 1.0) * (3.0 / dimensions as f32).sqrt()}' "$to/$name/crates/ingest/ploke-embed/src/indexer/mod.rs"
perl -0pi -e 's/(fn create_embedding_index\(&self, embedding_set: &EmbeddingSet\) -> Result<\(\), DbError> \{\n        self\.ensure_embedding_relation\(embedding_set\)\?;\n)/$1        if std::env::var_os("CMP_NO_INDEX").is_some() { return Ok(()); }\n/' "$to/$name/crates/ploke-db/src/multi_embedding/hnsw_ext.rs"
grep -q "3.0 / dimensions" "$to/$name/crates/ingest/ploke-embed/src/indexer/mod.rs" && grep -q CMP_DIMS "$to/$name/crates/ingest/ploke-embed/src/indexer/mod.rs" && grep -q CMP_NO_INDEX "$to/$name/crates/ploke-db/src/multi_embedding/hnsw_ext.rs"
batch=; grep -rq 'fn expand_type_contexts' "$to/$name/crates/ploke-db/src" && batch='"batch"'
# `causes` takes apart how nomon lists items, which later versions no longer do.
causes=; [ "$name" = nomon ] && causes=1
gaps=; grep -qs "pub fn gaps(" "$to/$name/crates/ploke-db/src/macro_calls.rs" && gaps=1
docs=; [ -e "$to/$name/crates/ploke-db/src/item_docs.rs" ] && docs=1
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
docs = []
default = [$(IFS=,; list=($batch ${causes:+\"causes\"} ${gaps:+\"gaps\"} ${docs:+\"docs\"}); echo "${list[*]}")]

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
echo "$name $commit batch=[$batch] causes=[$causes] gaps=[$gaps] docs=[$docs]"

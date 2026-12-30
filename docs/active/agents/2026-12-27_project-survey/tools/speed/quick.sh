#!/bin/bash
# quick.sh <out.jsonl> : every column of the table once or a few times.
o=$1; r() { bash "$(dirname "$0")/run.sh" "$1" "$2" "$3" "$4" "$o"; }
r actions time semver 2; r stages time semver 5
for p in petgraph syn tokio; do r actions time $p 2; r stages time $p 3; done
for p in serde anstream toml_edit objc2-quartz-core; do r actions time $p 1; done
r store time ploke 1
for p in semver petgraph syn tokio serde; do r space counts $p 1; r stages counts $p 1; done
r history time semver 1

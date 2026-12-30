#!/bin/bash
# again.sh <out.jsonl> : for a new commit of merged. Times: nomon, wren and merged in turns, since they depend on the
# machine. Memory, bytes and rows: merged only, since they do not.
# `ash` and `objc2-quartz-core` are in `more.sh`, so that this takes less than 15 minutes with the build.
o=$1; r() { bash "$(dirname "$0")/run.sh" "$1" "$2" "$3" "$4" "$o"; }
export VERSIONS="nomon wren merged"
r actions time semver 2; r stages time semver 3
for p in syn tokio; do r actions time $p 1; r stages time $p 3; done
# Without nomon, which needs a minute here
VERSIONS="wren merged" r actions time petgraph 1; r stages time petgraph 3
for p in serde anstream toml_edit objc2-quartz-core; do r actions time $p 1; done
r store time ploke 1
export VERSIONS=merged
for p in semver petgraph syn tokio serde; do r space counts $p 1; r stages counts $p 1; done
r space counts ploke 1
r history time semver 1

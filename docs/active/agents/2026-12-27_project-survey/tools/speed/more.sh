#!/bin/bash
# more.sh <out.jsonl> : what quick.sh leaves out: ash, the memory of ploke's workspace by table, and more rounds.
o=$1; r() { bash "$(dirname "$0")/run.sh" "$1" "$2" "$3" "$4" "$o"; }
r space counts ploke 1; r store time ash 1; r stages time ash 1; r space counts ash 1
for p in petgraph syn tokio; do r actions time $p 1; done
for p in serde anstream toml_edit objc2-quartz-core; do r actions time $p 2; done
for p in anstream toml_edit objc2-quartz-core; do r space counts $p 1; done
r store time ploke 1

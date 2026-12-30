#!/bin/bash
# more.sh <out.jsonl> : what quick.sh leaves out: ash without vectors, memory of the larger ones by table, more rounds.
o=$1; r() { bash "$(dirname "$0")/run.sh" "$1" "$2" "$3" "$4" "$o"; }
for p in serde anstream toml_edit objc2-quartz-core; do r actions time $p 1; done
for p in anstream toml_edit objc2-quartz-core; do r space counts $p 1; r stages counts $p 1; r stages time $p 1; done
r space counts ploke 1; r stages time ash 1; r stages counts ash 1; r space counts ash 1; r store time ash 1

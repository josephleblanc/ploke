#!/usr/bin/env bash
# Runs every check of the test program `app_checks`, each in a process of its own, eight at a time.
# Use: bash run.sh <version name> [filter]. Writes target/app-checks/<version name>.tsv and .log
set -u
name=$1; filter=${2:-}
out=target/app-checks; logs=$out/$name.d
mkdir -p "$logs"; [ -z "$filter" ] && rm -f "$logs"/*
program=$(ls -t target/debug/build/ploke-tui/*/out/app_checks-* target/debug/deps/app_checks-* 2>/dev/null | grep -v '\.d$' | head -1)
"$program" --list 2>/dev/null | sed -n 's/: test$//p' | grep -v 'old_make' | grep -e "$filter" |
  xargs -P 8 -I{} bash -c 'timeout 400 "$1" --exact "$2" --nocapture --include-ignored > "$3/${2//:/_}.txt" 2>&1; echo "exit $?" >> "$3/${2//:/_}.txt"' _ "$program" {} "$logs"
cat "$logs"/*.txt > "$out/$name.log"
grep -aho 'RESULT | .*' "$out/$name.log" | awk -F' [|] ' '{ print $2 "\t" $3 }' | sort > "$out/$name.tsv"
echo "$name: $(grep -c 'ok$' "$out/$name.tsv") ok, $(grep -c 'WRONG$' "$out/$name.tsv") wrong"
grep -L '^exit 0' "$logs"/*.txt | sed 's/^/did not end well: /'

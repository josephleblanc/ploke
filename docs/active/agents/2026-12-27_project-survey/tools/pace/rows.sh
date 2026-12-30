#!/bin/bash
# rows.sh <bin> <out> : a hash of all stored rows of each downloaded package into <out>.txt, four at a time.
bin=$1; out=$2; rm -rf "$out"; mkdir -p "$out"; export RAYON_NUM_THREADS=1
total=$(ls ~/.cargo/registry/src/*/ | wc -l); part=$(( (total + 15) / 16 ))
seq 0 15 | xargs -P 4 -I{} bash -c "$bin $out \$(( {} * $part )) $part 2>/dev/null"
for f in "$out"/*.st; do printf '%s\t%s\n' "$(basename "$f" .st)" "$(sed 's/\t[0-9]*$//; s/line: [0-9]*, column/line/' "$f")"; done | sort > "$out.txt"
echo "$bin: $(wc -l < "$out.txt") packages, $(grep -c '	OK' "$out.txt") stored"

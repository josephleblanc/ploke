#!/bin/bash
# write.sh : makes merge-speed.md from text.md, state.md and the results in cmp-perf/results.
# `end-*.jsonl` is one measurement of all versions in turns. `base*.jsonl` is an earlier one of start, nomon and wren, from which only memory, bytes
# and rows are taken, since those do not depend on the machine. `merged.jsonl` is what `again.sh` measured for a later commit of merged; if it is there, it
# takes the place of merged in the others.
here=$(cd "$(dirname "$0")" && pwd); r=${here%/docs/*}/cmp-perf/results; all=$(mktemp)
grep -h '"mode":"counts"' "$r"/base*.jsonl | grep -E '"version":"cmp-(start|nomon|wren)"' > "$all"
if [ -e "$r/merged.jsonl" ]; then grep -hv '"version":"cmp-merged"' "$r"/end-*.jsonl >> "$all"; cat "$r/merged.jsonl" >> "$all"; else cat "$r"/end-*.jsonl >> "$all"; fi
{ perl -pe 'BEGIN{local $/; open F,"<",shift; $s=<F>} s/\@\@STATE\@\@/$s/' "$here/state.md" "$here/text.md"
  printf '\n## Main lines\n'; SUMMARY=1 perl "$here/table.pl" "$all"
  printf '\n## Why nomon needs more or less memory than wren\n\n'; TOP=6 perl "$here/split.pl" wren nomon "$all"
  printf '\n## Why merged needs more or less memory than nomon\n\n'; TOP=6 perl "$here/split.pl" nomon merged "$all"
  printf '\n## All lines\n'; perl "$here/table.pl" "$all"; } > "${here%/tools/speed}/merge-speed.md"
rm "$all"

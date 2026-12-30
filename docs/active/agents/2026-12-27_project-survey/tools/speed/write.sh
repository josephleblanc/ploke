#!/bin/bash
# write.sh : makes merge-speed.md from text.md, state.md and the results in cmp-perf/results.
here=$(cd "$(dirname "$0")" && pwd); to=${here%/docs/*}/cmp-perf; r=$(ls "$to"/results/base*.jsonl); m=$(ls "$to"/results/merged.jsonl 2>/dev/null)
{ perl -pe 'BEGIN{local $/; open F,"<",shift; $s=<F>} s/\@\@STATE\@\@/$s/' "$here/state.md" "$here/text.md"
  printf '\n## Main lines\n'; SUMMARY=1 perl "$here/table.pl" $r $m
  printf '\n## Why nomon needs more or less memory than wren\n\n'; TOP=6 perl "$here/split.pl" wren nomon $r
  [ -n "$m" ] && { printf '\n## Why merged needs more or less memory than nomon\n\n'; TOP=6 perl "$here/split.pl" nomon merged $r $m; }
  printf '\n## All lines\n'; perl "$here/table.pl" $r $m; } > "${here%/tools/speed}/merge-speed.md"

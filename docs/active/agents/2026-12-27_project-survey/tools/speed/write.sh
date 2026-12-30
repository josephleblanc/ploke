#!/bin/bash
# write.sh : makes merge-speed.md from text.md, state.md and the results in cmp-perf/results.
# `end-*.jsonl` is one measurement of all versions in turns. `base*.jsonl` is an earlier one of start, nomon and wren, from which only memory, bytes
# and rows are taken, since those do not depend on the machine. `merged.jsonl` is what `again.sh` measured for a later commit of merged; if it is there, it
# takes the place of merged in the others, for each package and kind of run that it has. The rest stays: say so in state.md.
here=$(cd "$(dirname "$0")" && pwd); r=${here%/docs/*}/cmp-perf/results; all=$(mktemp)
grep -h '"mode":"counts"' "$r"/base*.jsonl | grep -E '"version":"cmp-(start|nomon|wren)"' > "$all"
new=$r/merged.jsonl; [ -e "$new" ] || new=/dev/null
perl -MJSON::PP -e 'my $new=shift; my %has; my $key=sub{ join " ",map{$_[0]{$_}//""}qw(plan what mode dims no_index) };
  for my $f ($new,@ARGV) { open my $h,"<",$f or die $f; while (<$h>) { next unless /^\{/; my $j=decode_json($_);
    if ($j->{version} eq "cmp-merged") { $f eq $new ? $has{$key->($j)}++ : $has{$key->($j)} && next } print } }' "$new" "$r"/end-*.jsonl >> "$all"
{ perl -pe 'BEGIN{local $/; open F,"<",shift; $s=<F>} s/\@\@STATE\@\@/$s/' "$here/state.md" "$here/text.md"
  later=24fc1d6b7; old=e9e872e54; few=$(mktemp) # The later commit was measured for these two only, in turns with nomon.
  { grep -h '"what":"space"' "$r"/base*.jsonl | grep -E '"version":"cmp-(start|wren)"'; sed "s/\"cmp-merged\"/\"cmp-$old\"/" "$r"/end-large.jsonl "$r"/end-vectors.jsonl; cat "$r/later-$later.jsonl"; } | grep -E '"plan":"(ash|ploke)"' > "$few"
  printf '\n## `ploke` and `ash` at a later commit\n\nThe columns are commits of merged. `nomon-again` was measured in turns with `%s`, the columns before it in turns with each other. The last two compare with the better of `nomon` and `wren`.\n' $later
  ONLY="start nomon wren $old nomon-again $later" TOP=0 perl "$here/table.pl" "$few" | sed '/^Made text/d'; rm "$few"
  printf '\n## Main lines\n'; SUMMARY=1 perl "$here/table.pl" "$all"
  printf '\n## Why nomon needs more or less memory than wren\n\n'; TOP=6 perl "$here/split.pl" wren nomon "$all"
  printf '\n## Why merged needs more or less memory than nomon\n\n'; TOP=6 perl "$here/split.pl" nomon merged "$all"
  printf '\n## All lines\n'; perl "$here/table.pl" "$all"; } > "${here%/tools/speed}/merge-speed.md"
rm "$all"

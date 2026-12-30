# report.sh <commit of merged> : writes merge-truth.md, from what run.sh left for start, nomon, wren and merged
cd ~/keep; V="start nomon wren merged"; F=$(for v in $V; do echo cases/$v.txt; done)
sed "s/@MERGED@/$1/" tools/head.md
echo "## Facts"; echo; perl tools/facts.pl $F > facts.tsv; perl tools/table.pl facts facts.tsv
echo; echo "## Downloaded packages"; echo; perl tools/counts.pl $(for v in $V; do echo out/$v; done) > counts.tsv; perl tools/table.pl counts counts.tsv
for b in nomon wren start; do bin/compare out $b merged > cmp-$b.txt; perl tools/summary.pl cmp-$b.txt > sum-$b.tsv; perl tools/renamed.pl cmp-$b.txt >> sum-$b.tsv; done
echo; echo "Merged against each version. \"Lost\" is what that version has and merged does not."; echo; perl tools/table.pl kept sum-start.tsv sum-nomon.tsv sum-wren.tsv
echo; echo "## rustc"; echo; perl tools/table.pl rustc $(for v in $V; do echo rustc/$v.txt; done)
cat tools/tail.md

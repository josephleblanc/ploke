W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops; L=$(rustc --print sysroot)/lib/rustlib/src/rust/library
F=crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/types/infer.rs; cp $F ~/infer.keep; perl tmp_run/f2.pl
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp target/release/xtask $K/c-f2; cp ~/infer.keep $F
(cd ~/r62 && $K/c-f2 count-calls . > /dev/null 2> $O/f2-ploke) & $K/c-f2 compare-rustc --types > $O/f2-t 2> $O/f2-types & wait
$K/c-f2 compare-rustc --types --records $L > $O/f2-tr 2> $O/f2-types-rec
for f in f2-ploke f2-types f2-types-rec; do for k in CONV JOIN; do for s in known part; do echo "$f $k $s places $(grep -c "^$k $s" $O/$f) bodies $(grep "^$k $s" $O/$f | sed -E 's/^[A-Z]+ [a-z]+ ([A-Za-z]+\([^)]*\)+).*/\1/' | sort -u | wc -l)"; done; done; done
grep -hE "^(CONV|JOIN) known" $O/f2-ploke $O/f2-types $O/f2-types-rec | sed -E 's/^([A-Z]+ [a-z]+) [A-Za-z]+\([^)]*\)+/\1/' | sort | uniq -c | sort -rn | cut -c1-260 | head -60

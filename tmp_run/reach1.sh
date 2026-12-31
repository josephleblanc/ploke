# reach1.sh: old and new answers for the programs and for ploke. The old source is that of HEAD, kept as xtask/src/reach/tree.rs in ~/old-tree.rs
K=~/bin-drops; mkdir -p $K
cp xtask/src/reach/tree.rs ~/new-tree.rs
cp tmp_run/old-tree.rs xtask/src/reach/tree.rs
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A12; cp target/release/xtask $K/r-old
cp ~/new-tree.rs xtask/src/reach/tree.rs; touch xtask/src/reach/tree.rs
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A12; cp target/release/xtask $K/r-new
$K/r-new check-reach --programs --ask-rustc > /dev/null 2> ~/ask.err; tail -3 ~/ask.err
for b in old new; do echo "== $b"; $K/r-$b check-reach --programs > tmp_run/rnd/reach-$b.txt 2>&1; grep -E "Programs|cleared|MISSED|WRONG" tmp_run/rnd/reach-$b.txt; done
grep -E "meet|label_" tmp_run/rnd/reach-new.txt
for b in old new; do timeout 700 $K/r-$b check-reach . --pieces tmp_run/rnd/pieces-$b.txt > tmp_run/rnd/reach-ploke-$b.txt 2>&1; echo "$b exit $?"; done
diff tmp_run/rnd/reach-ploke-old.txt tmp_run/rnd/reach-ploke-new.txt | head -60

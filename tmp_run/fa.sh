# fa.sh: each contradiction of ploke with the record of std
W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops; [ -e ~/r62/target ] || ln -s $W/target ~/r62/target
F=crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/types.rs; cp $F ~/types.keep
perl -0pi -e 's|(    fn finish_with\(mut self, fault: String\) -> Typed \{\n)|$1        eprintln!("FAULT\\t{:?}\\t{}", self.code.owner, fault.replace("\\n", " "));\n|' $F; grep -c FAULT $F
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp target/release/xtask $K/c-fa; cp ~/types.keep $F
(cd ~/r62; $K/c-fa with-std count-calls . > $O/fa-std 2> $O/fa-std.err; $K/c-fa count-calls . > $O/fa-no 2> $O/fa-no.err)
for f in fa-std fa-no; do sed -n 1,5p $O/$f; grep -E "contradict|fault" $O/$f; grep -c FAULT $O/$f.err; done
grep FAULT $O/fa-std.err | cut -f3 | sort | uniq -c | sort -rn | cut -c1-330 | head -90

K=~/bin-drops; A=crates/ingest/syn_parser/src/resolve/impls/ask.rs
time $K/xtask-after compare-rustc --whole-std --inside > tmp_run/m-inside.txt 2>&1; echo "inside $?"; tail -30 tmp_run/m-inside.txt | cut -c1-220
cp $A $K/ask.rs; perl -0pi -e 's/if let Some\(doubt\) = &self\.release_doubt \{\n            return Ok\(Reply/if let Some(doubt) = &self.release_doubt && false {\n            return Ok(Reply/' $A; cmp $A $K/ask.rs
cargo build --release --locked -p xtask 2>&1 | grep -A9 "^error"; cp target/release/xtask $K/xtask-ex; cp $K/ask.rs $A
$K/xtask-ex read-packages --out ~/packages/ex --against ~/packages/before > $K/ex.txt 2>&1; echo "exit $?"; tail -9 $K/ex.txt | cut -c1-200
sed 's#/packages/after#/packages/ex#g' tmp_run/gone.pl > $K/gone.pl; perl $K/gone.pl > $K/gone-ex.txt; cp $K/gone-ex.txt tmp_run/; grep -v " .*:" $K/gone-ex.txt | head -40; grep -c "" $K/gone-ex.txt

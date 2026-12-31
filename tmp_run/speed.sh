B=crates/ingest/syn_parser/src/resolve/type_resolution_v2; E=crates/ingest/syn_parser/examples; K=~/bin-drops
b() { cargo build --locked --release -p syn_parser --example type_memory > $K/build.log 2>&1 || { grep -A9 "^error" $K/build.log | cut -c1-300 | head -40; }; cp target/release/examples/type_memory $K/$1; }
b new
cp -r crates/ingest/syn_parser/src $K/src-keep; cp $E/type_memory.rs $K/example-keep
patch -s -p1 < tmp_run/old.patch; b old
rm -rf crates/ingest/syn_parser/src; cp -r $K/src-keep crates/ingest/syn_parser/src
cp tmp_run/infer.clock2 $B/bodies/types/infer.rs; cp tmp_run/types.clock2 $B/bodies/types.rs; cp tmp_run/bodies.clock2 $B/bodies.rs; cp tmp_run/type_memory.clock $E/type_memory.rs; b clock
rm -rf crates/ingest/syn_parser/src; mv $K/src-keep crates/ingest/syn_parser/src; mv $K/example-keep $E/type_memory.rs
for n in old new old new clock; do $K/$n . > tmp_run/speed-$n.txt 2>&1; echo $n; tail -2 tmp_run/speed-$n.txt; done
df -h / | tail -1

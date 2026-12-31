P=$(echo ~/.cargo/registry/src/*/petgraph-0.8.3); B=crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/types
b() { cargo build --locked -p syn_parser --example show_faults 2>&1 | grep -E "^error" -A9; cp target/debug/examples/show_faults ~/bin-drops/sf-$1; DUMP=filter_map ~/bin-drops/sf-$1 $P x 2>&1 | sed 's/ExprId([^)]*) //' > tmp_run/pg-$1.txt; }
b new
cp $B/infer.rs ~/bin-drops/infer.keep; perl -0pi -e 's/if ty\.has_vars\(\) =>/if false \&\& ty.has_vars() =>/' $B/infer.rs; b noassoc; cp ~/bin-drops/infer.keep $B/infer.rs
wc -l tmp_run/pg-*.txt

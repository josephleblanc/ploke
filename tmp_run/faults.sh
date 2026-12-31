cargo build --locked -p syn_parser --example show_faults 2>&1 | grep -E "^error" -A9
target/debug/examples/show_faults . > tmp_run/faults.txt
wc -l tmp_run/faults.txt; cut -c1-700 tmp_run/faults.txt | head -${1:-60}

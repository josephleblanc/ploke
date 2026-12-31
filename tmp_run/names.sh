cargo build --locked -p syn_parser --example show_faults 2>&1 | grep -E "^error" -A9
for d in "$@"; do target/debug/examples/show_faults $d; done

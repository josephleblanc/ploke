cargo build --locked -p syn_parser --example show_types 2>&1 | grep -E "^error" -A9
target/debug/examples/show_types "$@"

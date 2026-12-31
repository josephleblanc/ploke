cargo fmt -p xtask; cargo test --locked -p syn_parser -p ploke-transform -p ploke-db -p xtask --bins --lib -- read_packages 2>&1 | grep -E "^error|^test |panicked" -A7 | head -50

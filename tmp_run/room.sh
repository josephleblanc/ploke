for d in target/debug/build target/release/build; do [ -d $d ] && find $d -mindepth 2 -maxdepth 2 -type d \( -path '*/syn_parser*' -o -path '*/xtask*' -o -path '*/ploke*' \) -mmin +120 -exec rm -rf {} +; done
df -h / | tail -1

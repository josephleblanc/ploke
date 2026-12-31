cargo test --locked -p syn_parser --test mod ${1:-uuid_phase3_resolution} > ~/bin-drops/test.log 2>&1
grep -E "^test .*FAILED|panicked|ploke says|^error|test result" -A ${2:-6} ~/bin-drops/test.log | head -${3:-150}

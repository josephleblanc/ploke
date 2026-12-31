cargo test --no-fail-fast --locked -p syn_parser --test mod > ~/bin-drops/test.log 2>&1
grep -E "^test .*FAILED|panicked|ploke says|^error|test result" -A ${1:-6} ~/bin-drops/test.log | head -${2:-150}

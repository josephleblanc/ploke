cargo test --locked -p syn_parser --lib -- $1 $2 > ~/bin-drops/lib.log 2>&1; grep -E "^error|FAILED|panicked|test result|left|right" -A6 ~/bin-drops/lib.log | cut -c1-600 | head -60

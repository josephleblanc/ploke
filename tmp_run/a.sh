cargo test --no-fail-fast --locked -p syn_parser -p ploke-transform -p ploke-db -p xtask > tmp_run/m-tests.txt 2>&1
grep -E "^test result|Running|^error" tmp_run/m-tests.txt | cut -c1-150; grep -E "^test .*FAILED" tmp_run/m-tests.txt | sort | uniq -c | cut -c1-160
cargo test --locked -p syn_parser -p ploke-transform -p ploke-db -p xtask --lib -- the_list_has_no_impl --ignored 2>&1 | grep -E "panicked|the_list_has|^error" -A5 | cut -c1-900 | head -30
df -h / | tail -1

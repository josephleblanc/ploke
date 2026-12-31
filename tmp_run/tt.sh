cargo test --no-fail-fast --locked -p syn_parser -p xtask > tmp_run/m-tests.txt 2>&1
grep -E "^test result|^error" tmp_run/m-tests.txt | cut -c1-150; grep -E "^test .*FAILED" tmp_run/m-tests.txt | sort | uniq -c | cut -c1-160

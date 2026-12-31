# hash.sh <name>: what belongs to a hash
cargo fmt -p syn_parser -p xtask -- --check | head -5
bash tmp_run/tb.sh $1 0 | grep -v "^[<>0-9-]"; bash tmp_run/rec.sh $1 | tail -4
cargo test --no-fail-fast --locked -p syn_parser -p xtask > tmp_run/m-tests.txt 2>&1
grep -E "^test result|^error" tmp_run/m-tests.txt | cut -c1-150; grep -E "^test .*FAILED" tmp_run/m-tests.txt | sort | uniq -c | cut -c1-160
df -h / | tail -1

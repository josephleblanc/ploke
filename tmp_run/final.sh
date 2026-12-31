cargo fmt -p syn_parser
cargo test --no-fail-fast --locked -p syn_parser -p ploke-transform -p ploke-db -p xtask > tmp_run/$1-tests.txt 2>&1
grep -E "^test result|Running|^error" tmp_run/$1-tests.txt | cut -c1-150; grep -E "^test .*FAILED" tmp_run/$1-tests.txt | sort | uniq -c | cut -c1-160
df -h / | tail -1
bash tmp_run/three.sh $1; bash tmp_run/sum.sh $1

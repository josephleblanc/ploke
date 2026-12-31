export CARGO_INCREMENTAL=0
cargo test --locked --no-fail-fast -p ploke-db > ~/bin-drops/db.log 2>&1
grep -E "^test .*FAILED|^error|^test result: F|left:|right:|panicked at" ~/bin-drops/db.log | head -40; grep -c "^test .*ok$" ~/bin-drops/db.log
cargo test --locked --no-fail-fast -p xtask > ~/bin-drops/xtask.log 2>&1
grep -E "^test .*FAILED|^error|^test result: F|panicked at" ~/bin-drops/xtask.log | head -40; grep -c "^test .*ok$" ~/bin-drops/xtask.log
df -h / | tail -1

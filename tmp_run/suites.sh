find crates xtask proc_macros -name '*.rs' -exec touch {} +
for p in "syn_parser" "xtask" "ploke-mbe -p ploke-transform" "ploke-db"; do n=$(echo $p | cut -d' ' -f1)
timeout 1000 cargo test --no-fail-fast --locked -p $p > ~/s-$n.log 2>&1
echo "== $p"; grep -E "^error(\[|:)" ~/s-$n.log | grep -v "test failed" | cut -c1-150 | head; grep "^test result" ~/s-$n.log
grep -E "^test .*FAILED" ~/s-$n.log | grep -v github_clones | sort | uniq -c | cut -c1-150 | head -12
echo "panics: $(grep -cE "panicked at" ~/s-$n.log), fixture format lines: $(grep -c "has data format 14" ~/s-$n.log)"
rm -rf target/debug/incremental; done; df -h ~ | tail -1

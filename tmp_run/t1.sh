cargo test --no-fail-fast --locked -p syn_parser --test mod ${2:-uuid_phase3_resolution} > ~/t1.log 2>&1
grep -E "^error" -A14 ~/t1.log | head -80; grep -E "^test .*FAILED" ~/t1.log | sort | cut -c1-150; grep "^test result" ~/t1.log
grep -E "^---- .*body_types.* stdout" -A45 ~/t1.log | cut -c1-420 | head -${1:-150}

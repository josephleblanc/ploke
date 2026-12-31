cargo test --no-fail-fast --locked -p ploke-mbe -p ploke-transform -p ploke-db > ~/tt2.log 2>&1
grep -E "^test result|^error" ~/tt2.log | cut -c1-150; grep -E "^test .*FAILED" ~/tt2.log | sort | uniq -c | cut -c1-160; grep -A4 "^---- " ~/tt2.log | cut -c1-300 | head -40
REC=1 bash tmp_run/s.sh tmp_run/comp.rs plain | grep -v "fault None" | head -40
df -h ~ | tail -1

K=~/bin-drops; cargo fmt -p xtask; cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A12; cp target/release/xtask $K/r-new
$K/r-new check-reach --programs > tmp_run/rnd/reach-new.txt 2>&1; grep -E "Programs|: |MISSED|WRONG|quiet_meeting" tmp_run/rnd/reach-new.txt
timeout 900 $K/r-new check-reach . --pieces tmp_run/rnd/pieces-new.txt > tmp_run/rnd/reach-ploke-new.txt 2>&1; grep "all, as counted" tmp_run/rnd/reach-ploke-*.txt
perl tmp_run/pdiff.pl tmp_run/rnd/pieces-old.txt tmp_run/rnd/pieces-new.txt | cut -c1-260 | head -40
cargo test --no-fail-fast --locked -p xtask 2>&1 | grep -E "^test result|FAILED|panicked" | sort | uniq -c

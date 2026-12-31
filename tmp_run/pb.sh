cargo build --locked -p xtask 2>&1 | grep -E "^error" -A12 | head -90
L=$(rustc --print sysroot)/lib/rustlib/src/rust/library
PROBE=${1:-$PWD/tmp_run/probe.rs} bash tmp_run/pr.sh $L

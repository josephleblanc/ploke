# types of the programs in probe.rs: rustc against ploke with the record of std. Own CARGO_HOME, so the real registry stays as it is.
# bash pr.sh <library of std> ; PROBE is the file with the programs
PROBE=${PROBE:-tmp_run/probe.rs}
W=$PWD; L=${1:-$HOME/std-src/un/rust-src-1.101.0/rust-src/lib/rustlib/src/rust/library}; X=$W/target/debug/xtask
export CARGO_HOME=$HOME/probe-home; P=$CARGO_HOME/registry/src/own/probe-0.1.0; mkdir -p $P/src ~/u; cp $PROBE $P/src/lib.rs
printf '[package]\nname = "probe"\nversion = "0.1.0"\nedition = "2024"\n[lib]\npath = "src/lib.rs"\n' > $P/Cargo.toml
[ -d target/compare-rustc/copies/probe-0.1.0 ] && rm -r target/compare-rustc/copies/probe-0.1.0
rustc --edition 2024 --crate-type lib --emit metadata -o $HOME/probe-home/p.rmeta $PROBE 2>&1 | grep -A9 "^error"; echo "rustc judged"
$X compare-rustc --record-types probe-0.1.0 2>&1 | grep -v "INFO\|WARN" | tail -12
$X compare-rustc --types --records $L probe-0.1.0 > ~/u/pr.txt 2> ~/u/pr.err
grep -P "\twrong\t|\tfault\t" ~/u/pr.txt | cut -c1-420; echo "---- open"; grep -vP "\twrong\t|\tfault\t" ~/u/pr.txt | cut -c1-250 | head -40
grep -v "WARN\|INFO" ~/u/pr.err | tail -5 | cut -c1-300
[ -f tests/rustc_types/probe-0.1.0.txt ] && rm tests/rustc_types/probe-0.1.0.txt; echo "probe done"

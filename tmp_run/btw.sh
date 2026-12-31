W=$PWD
rm -rf ~/us-af ~/us-in2 ~/keep ~/bin-drops/c-af ~/bin-drops/c-fa ~/bin-drops/c-in1 ~/bin-drops/r-new ~/bin-drops/r-old
for own in syn_parser syn_parser_fixtures xtask ploke-db ploke-transform ploke-mbe ploke-tui ploke-eval; do rm -rf target/debug/build/$own; done
df -h ~ | tail -1
ln -sfn $W/target ~/m-new/target
(cd ~/m-new && timeout 1500 ~/bin-drops/c-merge compare-rustc --between xtask > $W/tmp_run/rnd/between 2>&1); echo "between exit $?"
df -h ~ | tail -1
grep -E "^error|No space|failed" tmp_run/rnd/between | head
grep -v "^warning\|^ *|\|^ *-->\|^help\|^ *[0-9]* |\|Checking\|Compiling\|^ *= note\|^ *$\|^\.\.\." tmp_run/rnd/between | tail -60 | cut -c1-220
echo ==; grep -E "stored.rs:8(79|80):|compare_rustc/types.rs:407:" tmp_run/rnd/between | cut -c1-300

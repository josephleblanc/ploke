W=$PWD; O=$W/tmp_run/rnd
rm -f target/release/xtask ~/bin-drops/c-in3 ~/bin-drops/c-merge
find crates xtask proc_macros -name '*.rs' -exec touch {} +
cargo build --release --locked -p xtask > ~/build.log 2>&1 || { grep -E "^error" -A9 ~/build.log | head -40; echo "NOT BUILT"; exit 1; }
ls -la --time-sync target/release/xtask 2>/dev/null || ls -la target/release/xtask
rm -f $O/*in3*
bash tmp_run/big.sh in3
export PLOKE_XTASK_STD=$HOME/.cache/ploke/std
(cd ~/r62; ~/bin-drops/c-in3 make-std-record | tail -1; bash $W/tmp_run/mem.sh ~/bin-drops/c-in3 $O/cs-in3 . --uses /dev/shm/us-in3); sed -n 1,5p $O/cs-in3
rm -f /dev/shm/us-in3
for f in t-in3 t-in3-rec; do grep -P "\tmissed\t|\tunseen\t" $O/$f | cut -f2,3 | sort | uniq -c; done

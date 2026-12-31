# ab.sh: the last state (in2) and that before these commits (af), over ploke with the record of std
W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops
bash tmp_run/big.sh in2
mkdir -p ~/keep && rm -rf ~/keep/* && cp -a crates xtask proc_macros ~/keep/
tar xf tmp_run/af.tar; find crates xtask proc_macros -name '*.rs' -newer tmp_run/af.tar | head -0; find crates/ingest -name '*.rs' -exec touch {} +
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp target/release/xtask $K/c-af
rsync -a --delete ~/keep/crates ~/keep/xtask ~/keep/proc_macros . 2>/dev/null || { rm -rf crates xtask proc_macros; cp -a ~/keep/* .; }
find crates/ingest -name '*.rs' -exec touch {} +
export PLOKE_XTASK_STD=$HOME/.cache/ploke/std
for b in in2 af in2 af; do (cd ~/r62 && bash $W/tmp_run/mem.sh $K/c-$b $O/cs-$b . --uses /dev/shm/us-$b); sed -n 1,5p $O/cs-$b; done

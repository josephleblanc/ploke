W=$PWD; K=~/bin-drops; cp tmp_run/prof.rs /dev/shm/prof.rs
for p in "62bce99f9 r62 62" "d79691885 r79 d7"; do set -- $p
  rm -rf ~/rb; mkdir ~/rb; tar xzf tmp_run/$1.tar.gz -C ~/rb; cp tmp_run/pf-$2.rs ~/rb/xtask/src/count_calls.rs; cd ~/rb
  sed -i 's/^\[dependencies\]$/[dependencies]\nlibc = "0.2"\nbacktrace = "0.3"/' xtask/Cargo.toml
  CARGO_TARGET_DIR=$W/target cargo build --release --offline -p xtask 2>&1 | grep -E "^error" -A9; cp $W/target/release/xtask $K/f-$3
  cd ~/r62; RAYON_NUM_THREADS=1 $K/f-$3 count-calls . > /dev/null 2> $W/tmp_run/prof-$3.txt; grep SAMPLES $W/tmp_run/prof-$3.txt; cd $W
done

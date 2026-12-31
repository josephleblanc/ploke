sum() { find crates xtask -name '*.rs' -not -path '*/target/*' | sort | xargs md5sum | md5sum; }
B=$(sum)
for n in a b; do
  patch -s -p1 -E < tmp_run/to-$n.patch || echo "patch $n failed"
  cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9; cp target/release/xtask ~/bin-drops/x-$n
  patch -s -R -p1 -E < tmp_run/to-$n.patch || echo "unpatch $n failed"
done
[ "$B" = "$(sum)" ] && echo restored || echo "NOT RESTORED"
L=$(rustc --print sysroot)/lib/rustlib/src/rust/library
for n in a b; do bash tmp_run/mem.sh ~/bin-drops/x-$n tmp_run/cc-$n-rec.txt . --packages $L; done
for n in a b 12bf; do echo $n; awk '/^method calls with them/{p=1} p' tmp_run/cc-$n-rec.txt | grep -E "^method calls|contradict|fault|later code|no such|%  known" ; done

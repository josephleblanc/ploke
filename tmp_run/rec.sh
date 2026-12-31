# rec.sh <name>: types with the records of std
L=$(rustc --print sysroot)/lib/rustlib/src/rust/library; ls $L | head -3
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9
time target/release/xtask compare-rustc --types --records $L > tmp_run/$1-rtypes.txt 2>&1; echo "exit $?"
awk '/^crate  /{p=1} p&&/^$/{exit} p' tmp_run/$1-rtypes.txt | awk 'NR>1{s+=$3;p+=$4;u+=$5;w+=$(NF-2)} END{print "types same",s,"partly",p,"unknown",u,"wrong",w}'
grep "contradict" tmp_run/$1-rtypes.txt; grep -P "\twrong|\tfault\t" tmp_run/$1-rtypes.txt | cut -c1-330

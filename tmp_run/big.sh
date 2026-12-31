# big.sh <name>: counts, types without and with records, bodies
n=$1; W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops; L=$(rustc --print sysroot)/lib/rustlib/src/rust/library
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9 && exit 1; cp target/release/xtask $K/c-$n
(cd ~/r62 && bash $W/tmp_run/mem.sh $K/c-$n $O/cu-$n . --uses /dev/shm/uses-$n); sed -n 1,5p $O/cu-$n
$K/c-$n compare-rustc --types > $O/t-$n 2>&1 & $K/c-$n compare-rustc --bodies > $O/b-$n 2>&1 & wait
$K/c-$n compare-rustc --types --records $L > $O/t-$n-rec 2>&1
for f in t-$n t-$n-rec; do echo "$f $(awk '/^crate  /{p=1} p&&/^$/{exit} p' $O/$f | awk 'NR>1{s+=$3;p+=$4;u+=$5;w+=$(NF-2)} END{print "same",s,"partly",p,"unknown",u,"wrong",w}') $(grep contradict $O/$f)"; done
echo "b-$n $(grep -oE "same [0-9]+, in a list [0-9]+, wrong [0-9]+, unseen [0-9]+, unknown [0-9]+" $O/b-$n | tr -d , | awk '{s+=$2;l+=$6;w+=$8;u+=$10;k+=$12} END{print "same",s,"list",l,"wrong",w,"unseen",u,"unknown",k}')"
grep -P "\twrong|\tfault\t" $O/t-$n $O/t-$n-rec $O/b-$n | cut -c1-300 | head -20

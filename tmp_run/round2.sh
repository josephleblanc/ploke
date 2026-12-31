W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops; F=$(cat ~/std-folder); L=$(rustc --print sysroot)/lib/rustlib/src/rust/library
one() { n=$1; shift; "$@" > $O/$n 2>&1; echo "$n exit $?"; }
cd ~/r62
one t-62 $K/x-62 compare-rustc --types & one b-62 $K/x-62 compare-rustc --bodies & wait
export PLOKE_XTASK_STD=$F; one t-62-std $K/x-62 compare-rustc --types & one b-62-std $K/x-62 compare-rustc --bodies & wait; unset PLOKE_XTASK_STD
one t-62-rec $K/x-62 compare-rustc --types --records $L; rm -rf ~/r62/target
cd ~/rd7; one t-d7 $K/x-d7 compare-rustc --types & one b-d7 $K/x-d7 compare-rustc --bodies & wait; rm -rf ~/rd7/target
cd $W; df -h / | tail -1
for n in t-62 t-62-std t-62-rec t-d7; do echo "$n $(awk '/^crate  /{p=1} p&&/^$/{exit} p' $O/$n | awk 'NR>1{s+=$3;p+=$4;u+=$5;w+=$(NF-2)} END{print "same",s,"partly",p,"unknown",u,"wrong",w}') $(grep contradict $O/$n)"; done
for n in b-62 b-62-std b-d7; do echo "$n $(grep -oE "same [0-9]+, in a list [0-9]+, wrong [0-9]+, unseen [0-9]+, unknown [0-9]+" $O/$n | tr -d , | awk '{s+=$2;l+=$6;w+=$8;u+=$10;k+=$12} END{print "same",s,"list",l,"wrong",w,"unseen",u,"unknown",k}')"; done
grep -P "\twrong|\tfault\t" $O/t-* $O/b-* | cut -c1-300 | head -20

#!/bin/bash
# run.sh <what> <mode> <package> <rounds> <out> : the versions in $VERSIONS in turns, one JSON line for each run
what=$1 mode=$2 plan=$3 rounds=$4 out=$5
here=$(cd "$(dirname "$0")" && pwd); R=$(ls -d ~/.cargo/registry/src/*/ | head -1)
case $plan in
  ploke) d=${here%/docs/*}/cmp-perf/ploke-src;;
  semver) d=$R$plan-1.0.27;; petgraph) d=$R$plan-0.8.3;; syn) d=$R$plan-2.0.100;; tokio) d=$R$plan-1.52.3;; serde|serde_core) d=$R$plan-1.0.228;;
  ash) d=$R$plan-0.38.0+1.3.281;; anstream) d=$R$plan-1.0.1;; toml_edit) d=$R$plan-0.22.27;; objc2-quartz-core) d=$R$plan-0.3.2;;
esac
[ -d "$d" ] || { echo "no source for $plan"; exit 1; }
order=(${VERSIONS:-start nomon wren merged})
for ((i=0;i<rounds;i++)); do
  for ((j=0;j<${#order[@]};j++)); do
    v=${order[$(((i+j)%${#order[@]}))]}
    s=$(date +%s)
    timeout 1700 ~/keep/cmp-$v $what $mode $plan "$d" >> "$out" 2>> "$out.err" || echo "FAILED $v $what $plan round $i" | tee -a "$out.err"
    echo "$v $what $mode $plan $i $(($(date +%s)-s))s load $(cut -d' ' -f1 /proc/loadavg)"
  done
done

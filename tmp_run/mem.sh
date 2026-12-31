# mem.sh <binary> <out> [arguments of count-calls]: time and VmHWM of one run; ended after 1200 s
B=$1; O=$2; shift 2; T=$(date +%s%N)
"$B" count-calls "$@" > $O 2>&1 & P=$!; M=0
while kill -0 $P 2>/dev/null; do
  m=$(grep VmHWM /proc/$P/status 2>/dev/null | tr -dc 0-9); [ "${m:-0}" -gt $M ] && M=$m
  [ $(( ($(date +%s%N)-T)/1000000000 )) -gt 1200 ] && { echo "ENDED after 1200 s"; kill $P; }
  sleep 0.2
done; wait $P; E=$?
echo "$O exit $E $(( ($(date +%s%N)-T)/1000000 )) ms peak $((M/1024)) MB threads ${RAYON_NUM_THREADS:-all of $(nproc)}"

W=$PWD; O=$W/tmp_run/rnd; K=~/bin-drops; M=$W/tmp_run/mem.sh; rm -rf ~/r62/target; ln -s $W/target ~/r62/target; cd ~/r62; rm -f $O/f-*
for i in 1 2; do bash $M $K/x-62 $O/cc-62-$i . --uses /dev/shm/uses-62-$i; done
cmp $O/cc-62-1 $O/cc-62-2 && echo "outputs same"; cmp /dev/shm/uses-62-1 /dev/shm/uses-62-2 && echo "uses same"; wc -l /dev/shm/uses-62-1
F=$(cat ~/std-folder)
PLOKE_XTASK_STD=$F bash $M $K/x-62 $O/cc-62-std . --uses /dev/shm/uses-62-std
FAULTS=$O/f-62 $K/x-62f count-calls . > /dev/null 2>&1; echo "exit $?"
FAULTS=$O/f-62-std PLOKE_XTASK_STD=$F $K/x-62f count-calls . > /dev/null 2>&1; echo "exit $?"
bash $M $K/x-d7 $O/cc-d7 . --uses /dev/shm/uses-d7
FAULTS=$O/f-d7 $K/x-d7f count-calls . > /dev/null 2>&1; echo "exit $?"
wc -l $O/f-*; rm -f /dev/shm/uses-*; df -h / | tail -1

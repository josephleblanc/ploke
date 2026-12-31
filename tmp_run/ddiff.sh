D=~/bin-drops; B=$(md5sum $D/dd-4-*.txt | grep fc1ae | head -1 | awk '{print $2}'); diff $D/dd-1-1.txt $B | cut -c1-700 | head -40

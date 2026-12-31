D=~/clo; rm -rf $D; mkdir $D; awk -v d=$D 'BEGIN{n=1} /^\/\/---/{n++;next} {print > (d "/" sprintf("%02d",n) ".rs")}' tmp_run/clo.rs
rustc --version
for f in $D/*.rs; do rustc --edition 2024 --crate-type lib --emit metadata -A warnings -o $D/x.rmeta $f 2> $D/err; r=$?; echo "$(head -1 $f) => $([ $r = 0 ] && echo yes || echo "no $(grep -oE '^error\[E[0-9]+\]' $D/err | head -1)")"; done; rm -rf $D

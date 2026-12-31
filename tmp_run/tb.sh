# tb.sh <name>: types and bodies without records, release
cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9
X=target/release/xtask; N=$1
$X compare-rustc --types > tmp_run/$N-types.txt 2>&1 & $X compare-rustc --bodies > tmp_run/$N-bodies.txt 2>&1 & wait
touch tmp_run/$N-calls.txt; bash tmp_run/sum.sh $N
awk '/^crate  /{p=1} p&&/^$/{exit} p{print $1,$2,$3,$4,$5}' tmp_run/$N-types.txt > tmp_run/$N.cr; diff tmp_run/n1.cr tmp_run/$N.cr
grep -P "\t(first )?hole\t" tmp_run/$N-types.txt | sort > tmp_run/$N.h; grep -P "\tunknown\t" tmp_run/$N-bodies.txt | sort > tmp_run/$N.b; diff tmp_run/n1.b tmp_run/$N.b | grep '^>' | cut -c1-150 | head -${2:-30}
diff tmp_run/n1.h tmp_run/$N.h | grep "^>" | cut -c1-170 | head -${2:-30}

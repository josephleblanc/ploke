# petgraph with parts taken back
keep=~/bin-drops/keep; rm -rf $keep; mkdir -p $keep; cp -r crates/ingest/syn_parser/src $keep/src; cp -r xtask/src $keep/xsrc
go() { cargo build --locked -p xtask 2>&1 | grep -E "^error" -A9; target/debug/xtask compare-rustc --bodies petgraph-0.8.3 > tmp_run/pb-$1.txt 2>&1; echo "$1 $(grep "same .* in a list" tmp_run/pb-$1.txt)"; }
go all
sed -i '347s/\*name/name/' xtask/src/compare_rustc/methods.rs; patch -s -p1 < tmp_run/back1.patch; go noedition
patch -s -p1 < tmp_run/back2.patch; go nogoal
rm -rf crates/ingest/syn_parser/src xtask/src; cp -r $keep/src crates/ingest/syn_parser/src; cp -r $keep/xsrc xtask/src

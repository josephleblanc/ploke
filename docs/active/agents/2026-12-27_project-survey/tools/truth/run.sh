# run.sh <version> : runs the three programs of a version, kept in ~/keep/bin, over the cases, the packages and the crates of rustc
v=$1; cd ~/keep; mkdir -p cases rustc out; rm -rf cases/$v.txt out/$v
bin/cases-$v tools/cases.txt cases/$v.txt; TARGET=bogus-unknown-thing TRUTH_MARK=+bogus bin/cases-$v tools/cases.txt cases/$v.txt p14targetmany
# merged: `cargo xtask compare-rustc > ~/keep/rustc/merged.txt` in the checkout has the same rule, and reads the saved output of build scripts
[ -x bin/rustc-$v ] && TRUTH_LISTS=lists bin/rustc-$v > rustc/$v.txt
bin/packages-$v out/$v 0 2000; ls out/$v/*.st | wc -l

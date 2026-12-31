cargo build --locked -p syn_parser --example show_faults 2>&1 | grep -E "^error" -A9
target/debug/examples/show_faults . "$1" 2>/dev/null > tmp_run/label.txt; wc -l tmp_run/label.txt; cut -f1,3,4,5 tmp_run/label.txt | sed 's#.*/worktrees/ploke/[^/]*/##' | cut -c1-200 | sed "s#.*crates.##; s#BodyPlace##" | awk "{print \$1, \$NF, \$(NF-1)}" | uniq -c | head -${2:-40}

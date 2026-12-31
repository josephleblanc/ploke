# the two new tests at 2f9dec276, and --between over xtask on the merge with this branch
W=$PWD; df -h ~ | tail -1
rm -rf ~/m-old; mkdir ~/m-old; tar xzf tmp_run/src-2f9dec276.tgz -C ~/m-old
T=crates/ingest/syn_parser/tests/uuid_phase3_resolution/body_types.rs
cat tmp_run/two-tests.rs >> ~/m-old/$T
cat >> ~/m-old/$T <<'EOT'
fn check_types(text: &str, expected: &[(&str, &str, &str)]) {
    let output = parse_in("2021", text);
    let mut wrong = Vec::new();
    for (_, piece, ty) in expected {
        let found = types_of(&output, text, piece).join(" and ");
        if found != *ty { wrong.push(format!("{piece}: {found} not {ty}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
EOT
(cd ~/m-old && CARGO_TARGET_DIR=$W/target cargo test --locked -p syn_parser --test mod -- a_number_in_a_call_that what_an_assignment_takes > ~/old.log 2>&1); grep -E "^error" -A9 ~/old.log | head -40; grep -A22 "^---- " ~/old.log | head -60; grep "^test " ~/old.log
rm -rf ~/m-new; mkdir ~/m-new; tar xzf tmp_run/src-merge.tgz -C ~/m-new
ls target/compare-rustc | head -20
(cd ~/m-new && CARGO_TARGET_DIR=$W/target cargo build --release --locked -p xtask 2>&1 | grep -E "^error" -A9)
cp target/release/xtask ~/bin-drops/c-merge
(cd ~/m-new && mkdir -p target && timeout 900 ~/bin-drops/c-merge compare-rustc --between xtask > $W/tmp_run/rnd/between 2>&1); echo "between exit $?"; head -c 3000 tmp_run/rnd/between; grep -c wrong tmp_run/rnd/between; grep -P "\twrong|stored.rs:8(79|80)|types.rs:407" tmp_run/rnd/between | head -20

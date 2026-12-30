# Is the merged branch as right as the better of the two?

Four versions, measured by the same programs on the same machine: start `69c448be0`, nomon `796c51eca`, wren `789265879`, and merged `@MERGED@`.
Written by lane `truth`; the tables are made by `tools/truth/report.sh`, so change the scripts and not this file (`head.md` and `tail.md` hold the text).

- **Facts:** 78 facts about small packages whose right answer was written by hand (`tools/truth/facts.pl`, sources in `cases.txt`). Each runs in every edition where it is valid Rust, and counts as right only if it is right in all of
  them. "refused" means that ploke gives an error for the whole package. The lane is the one of `MERGE.md` that should bring the answer; `next` is step 12.
- **Downloaded packages:** all packages in Cargo's folder on the build machine, parsed, linked and stored.
- **rustc:** the rule and the saved lists of `796c51eca` for all four. "Extra" is what ploke has and rustc does not. "Derived" is code of built-in derives, which counts as missing too.

The facts that can be tests of the merged branch are in `crates/ploke-db/tests/unit/truth.rs`. An ignored one names its lane; take the `#[ignore]` away when the lane lands.

## Run it again

In a worktree of one's own, on the commit to measure. The first command builds (1 to 3 minutes), the second measures and writes the tables (about 3 minutes).

```bash
T=docs/active/agents/2026-12-27_project-survey/tools/truth
mkdir -p crates/ingest/{ploke-transform,syn_parser}/examples
cp $T/cases.rs crates/ingest/ploke-transform/examples/truth_cases.rs
cp $T/packages.rs crates/ingest/ploke-transform/examples/truth_packages.rs
cp $T/rustc_new.rs crates/ingest/syn_parser/examples/truth_rustc.rs   # rustc_old.rs for start and wren
```
```bash
V=merged; cargo build --release --locked -p ploke-transform --example truth_cases --example truth_packages && cargo build --release --locked -p syn_parser --example truth_rustc && mkdir -p ~/keep/bin && for x in cases packages rustc; do cp target/release/examples/truth_$x ~/keep/bin/$x-$V; done
```
```bash
COMMIT=<commit>; cargo --version; T=docs/active/agents/2026-12-27_project-survey/tools/truth; rm -rf ~/keep/tools; cp -r $T ~/keep/tools; rustc --edition 2024 -O $T/compare.rs -o ~/keep/bin/compare; bash ~/keep/tools/run.sh merged; bash ~/keep/tools/report.sh $COMMIT > docs/active/agents/2026-12-27_project-survey/merge-truth.md
```

`cargo --version` only sends the command to the build machine, where `~/keep` is. A new machine has no `~/keep`. The programs of start, nomon and wren, with the lists of rustc, are saved on the main machine in `/tmp/m-truth-save1/a.txz` and `/tmp/m-truth-save2/b.txz`:
`cargo --version; mkdir -p ~/keep; cat /tmp/m-truth-save1/a.txz | tar xJ -C ~/keep; cat /tmp/m-truth-save2/b.txz | tar xJ -C ~/keep`, then `run.sh` for each of the three (2 to 3 minutes each). If those files are
gone, do the second block for each version (`git switch --detach <commit>`; the copied files stay), and
copy `tests/rustc_items` of `796c51eca` to `~/keep/lists`. `NOTES=1 perl facts.pl <file>...` says why a fact is wrong, and `~/keep/cmp-nomon.txt` and `cmp-wren.txt` list every difference with its place.


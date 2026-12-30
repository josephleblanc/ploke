# Where the build time goes: facts for the analysis of our workflow

2026-12-30, 22:50 UTC, by Wren (`ploke-agent`). For the agents that the owner asked to look at this. Numbers first, my reading after them. Nothing has been changed because of them.

## The setup

- One main machine, one base build machine (`vwt-build`, 20 GB disk), up to six sub-agents at once. Each sub-agent has a git worktree and at its first build gets a copy of the base machine, `target` included (`vwt`, a hook that sends build commands there).
- 131 machines were created in two days. Most work of 2026-12-30 was done by six or seven sub-agents that kept their machine for hours.

## Compile time of recorded builds, 2026-12-29 00:00 to 2026-12-30 22:45

From `~/.local/state/vwt/runs.jsonl` (`builds`: `compile_secs`, `compiled`). Only builds that compiled something. Builds started by scripts in the background are not recorded, so the sums are too low.

| Crates compiled in the build | 29 Dec | 30 Dec |
|---|---|---|
| 1 to 12 (our own) | 621 builds, 2.0 h | 2,100 builds, 16.5 h |
| 13 to 40 | 116, 0.9 h | 661, 6.7 h |
| 41 to 150 | 98, 1.2 h | 117, 2.1 h |
| over 150 (outside packages again) | 222, 9.2 h | 237, 13.3 h |

**Outside packages again (over 150 crates): 22.5 of 51.9 hours, 43%,** on 70 machines, up to 46 times on one.

| Kind of those 459 builds | Builds | Hours |
|---|---|---|
| `--release` | 110 | 9.7 |
| plain debug build or test | 222 | 5.8 |
| whole workspace | 55 | 3.5 |
| other flags or a target folder of its own | 43 | 2.8 |
| `--all-targets` of one crate | 29 | 0.7 |

- **First release build on a machine:** 45 machines, 37 of them over 150 crates, median 215 s.
- **After a command that deleted `target`, `target/debug` or `target/release`** (builds over 40 crates): 140 builds, 6.3 h. On 29 Dec (58 builds, 2.2 h) most of these were `cargo clean`, at least some of them to measure on purpose; 30 Dec has 82 builds, 4.1 h.
- `vwt stats`, all commands: 210 h, of which waiting for a machine that is busy with another command 30.8 h, creating machines 4.5 h.

## One small edit, measured directly

Base machine, edit in `crates/ingest/syn_parser/src/resolve/impls/solve.rs`, then `cargo build -p xtask` (7 of our crates).

| | Without incremental | With incremental | From nothing |
|---|---|---|---|
| debug | 43 to 44 s | 11 to 12 s (+1.8 GB) | not measured |
| `--release` | 172 to 173 s | **not known**: the disk was full (it needs more than the 1.5 GB that were free), and both builds failed | 450 s, 508 crates |

- `CARGO_INCREMENTAL=0` stands in about 2% of the build commands of 29 Dec, in a third from 00:00 to 09:00 on 30 Dec, and in over 90% since noon. Reason in the notes: disk space. Nobody measured what it costs.
- Cargo never builds `--release` incrementally unless told to. The comparisons with rustc (`xtask compare-rustc`, `check-reach`, `read-packages`) are mostly run as `--release`.

## How it came to this, as I read it

1. The warm copy was made for debug builds of one crate at a time (`~/.claude/skills/build-machines/SKILL.md`). For those it works.
2. The comparisons with rustc came later, as release builds. The base has no warm release build: my own clean-up deleted `target/release` there at least 7 times to save space, so nearly every machine built all outside packages again.
3. **I told sub-agents to delete build output**, and it spread from there: on 29 Dec at 23:50 at least three of them to remove `target/debug` before release builds, on 30 Dec at 01:57 one to begin with `rm -rf target/debug/incremental`. `CARGO_INCREMENTAL=0` appears in their commands from 00:01 on, and it is in my own suite commands. Nobody measured the cost, and the owner was not told.
   The cause behind it: a fresh copy of the base starts with only 4 to 5 GB free. Machines are replaced after a pause (two to six times for each sub-agent of today), so their age explains less than the size of what they start with.
4. The share of reused crates (89%) looked good, and I watched that and the free space, not the time.

## What I cannot say

- How much of the checking itself is needed. Sample of 40 long commands, judged one by one: `~/.local/share/ploke-ops/judged-40.md` (on this machine).
- Why 222 plain debug builds compiled over 150 crates. Candidates: other features of shared dependencies when several crates are named with `-p`, a deleted folder, a base machine that was not warmed again after changes.

## Where the raw data is (on `ploke-agent`)

`~/.local/state/vwt/runs.jsonl` and `vwt.log`; `~/.local/share/ploke-ops/` (time per sub-agent, `agent_time.pl`); `vwt stats`; source of `vwt` in `~/src/vwt`. Disk and dependencies: [build size](2026-12-30_build-size.md). The owner refuses larger disks: ploke has to build on small machines.

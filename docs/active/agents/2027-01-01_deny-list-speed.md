# Where the time of the deny list goes

2027-01-01, branch `local/night-speed` from `local/night` `404bbd89e`. For `cargo xtask with-std check-reach` on ploke itself
(30 members, 3,804 files, 79,196 bodies, 73,282 pieces with records). Nothing here changes an answer: after each commit the pieces
are the same byte for byte as those of the binary before it, on the same copy of the source.

Commits: "Show where the time of check-reach goes" (the tool, `PLOKE_XTASK_TIMES=1`), "Read the code of all packages once for
check-reach", "Drop two unused fields of the timing tool", "Read the files of the facts on all threads".

## How it is measured

- Release build, `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`. The binary is copied out of `target/` and started through a small
  Python wrapper (`.tmp/speed/time.py`, not committed) that waits with `wait4`, so the figures are those of the process and of all
  the processes it started and waited for (the record maker, the child of `with-std`). It samples the resident size of the process
  tree every two seconds.
- The source is a fixed copy, `.tmp/speed/src`, made with `git archive 202926adf | tar -x`; its `target` is a link to the real one.
  No run read the tree that was edited.
- Other agents build on the same machine: the load average was between 11 and 57 during the runs. So three runs by turns, and
  **CPU time** (user + sys of the process tree) beside the wall time; the wall time given is the smallest of the turns. Wall
  times moved by 40% between equal runs, CPU by 5%. Which numbers were taken beside other work: all of them; the load before
  each run is given with the numbers.
- The series until "Read the code once" ran outside the build queue (the queue refused `vwt queue run` for this worker until it
  was repaired); the wrapper limited the virtual memory of the child instead (10 GB; a run needs 6.5 to 7.6 GB of it and at
  most 4.5 GB resident). The series from then on ran in the queue, with its limit.
- `perf record -g` is refused on this machine (`perf_event_paranoid = 2`): flat profiles only, with the time of each sample, put
  into the phase that ran then by the start times of the phases (`.tmp/speed/phases.py`).
- The phases are spans of `tracing` that the tool keeps: `index` (records loaded, parse, records added to members, read code,
  store), `facts` (read back, draft, unread), the two walks and the report. A span on a thread of the pool is counted under the
  phase of the main thread that ran then. A thread that waits for another counts as busy; the table says how many threads ran,
  not how many computed.

## The three states, three runs by turns (before the change)

| State | Wall s | CPU s | Peak RSS MB | Pieces (clear / can't tell / forbidden / allowed) |
|---|---|---|---|---|
| No record of any outside package (`check-reach` without `with-std`; none is made) | 58.5, 59.1, 62.6 | 254.5, 258.2, 261.4 | 4,460 to 4,493 | 6,015 / 62,087 / 4,105 / 1,075 |
| Records there (`with-std`, the user's cache folder) | 68.0, 78.7, 94.5 | 358.3, 369.1, 375.2 | 3,860 to 3,893 | 7,702 / 59,472 / 4,959 / 1,149 |
| The same binary of `local/night` without the tool | 66.8, 70.7, 93.0 | 354.5, 375.9, 359.0 | 3,792 to 3,916 | the same pieces, byte for byte |
| Records made in this run (two empty cache folders; two runs, queue, load 6 and 16) | 122.1, 133.0 | 468.6, 479.4 | 3,886, 3,912 | the same pieces |
| After an edit in seven function bodies of `ploke-core` | 59.8 to 81.8 | 355.0, 361.4, 366.5 | 3,700 to 3,900 | changed source, so other pieces |

The load before each run: 22, 29, 57 (no records); 33, 36, 41 (records); 33, 52, 47 (`local/night`).

**Without records is cheaper in CPU (260 against 360 s) and needs more memory (4.5 against 3.9 GB), but is not faster in wall
time on this machine**: less is known, so fewer questions are asked, and what is known is kept longer.
**A change to the reader (anything in `syn_parser`) makes the next run cold**: the records are keyed by the reader, so the std
record and all package records are made again (+60 s wall, +110 s CPU). **An edit costs a full run**: nothing is kept between runs.
**Cold against warm is +60 s**: the records are made in the run and waited for.

## Where the wall time went (before the change)

One run with the tool, load 21, wall 57.6 s, CPU 349 s, 274,720 spans. Thread-s is the time on all threads together.

| Phase | Wall s | Share | Thread-s | Threads busy | What it depends on | Gain at most |
|---|---:|---:|---:|---|---|---|
| `index` | 49.8 | 86% | 423.7 | 27% of the wall on 1 thread, 45% on 9 or more | | |
| parse (`try_run_phases_and_merge`, 30 members) | 5.6 | 10% | 21.3 | 55% on 2 threads, 12% on 9+ | files, editions, cfg, build scripts | 4 s: the members are parsed one after the other, each with little to share |
| of it: syn, read, cfg, visit per file | 5.3 | | 11.5 | | the 3,804 files | |
| of it: expand macros | 5.5 | | 4.2 | 62% on 1 thread | macro definitions of the package | |
| of it: merge (module trees) | 5.5 | | 0.6 | | | |
| of it: the main thread outside these | | | 4.9 | 100% on 1 thread | per member: discovery, grouping by edition, `mod` lines, collect | |
| records: add to members | 1.6 | 3% | 1.6 | 1 thread | the 107 record files; 6 s after a build changed the build scripts' output | 1.5 s |
| read code (`Together::read`, bodies once for the trees) | 20.6 | 36% | 177.9 | 20% on 1, 8% on 2, 20% on 3-4, 44% on 9+ | signatures of the 30 members, records | 10 s: the members were read one after the other, each on all threads, and the tail of each left threads idle |
| of it: signatures, link names, impls of packages | 2.2 | | 2.1 | | | |
| of it: impls of each target | | | 8.1 | | | |
| of it: names in bodies (the walk) | | | 17.1 | | the code | |
| of it: types in bodies | | | 40.1 | | the solver, the records | |
| of it: unwritten calls (`note_runs`) | | | 85.0 | | the solver: operators, `*`, `?`, drops | the largest single item: 38% of all CPU time |
| of it: trees (`Tree::new` per body) and waiting | | | 18.4 | main thread | 79,196 bodies; the trees themselves 1.3 thread-s | |
| store (`store_workspace`) | 21.9 | 38% | 222.7 | 31% on 1 thread, 57% on 9+ | the rows | |
| of it: the bodies read **again** (`read_codes` for the rows) | | | 160.6 | | the same code, the same solver | **taken**: 45% of all CPU time |
| of it: signatures, link names, impls **again** | | | 1.2 | | | |
| of it: rows made, compared and written, `link_packages` | | | ~60 | the writer is one thread | Cozo | 2 s: three transforms one after the other |
| `facts` | 5.2 | 9% | 9.7 | 93% on 1 thread | the database | |
| of it: read back (10 queries, each file read again for its lines) | 2.9 | | 2.9 | 1 thread | | **taken** |
| of it: unread (what is not in the graph: 2 queries and every file parsed again with syn) | 1.0 | | 1.0 | 1 thread | | **taken** |
| of it: draft | 0.4 | | 4.9 | 79% on 9+ | | |
| walk, twice | 1.2 | 2% | 1.2 | 1 thread | the pieces | 1 s |
| report | 0.6 | 1% | 0.6 | 1 thread | | |

The flat profile of `perf` of that run (share of all cycles, 206,238 samples), by phase: in `read code` and in `store` alike
`<Goal as PartialEq>::eq` 10.7-11.0%, `<Ty as PartialEq>::eq` 8.5-8.8%, `<Doubt as PartialEq>::eq` 3.8-4.0%, SipHash of goals
3.8%, `DefaultHasher::write` 2.2%, `malloc` + `cfree` 3.4%, drop and clone of `Ty` 4%, `TraitRef::rebuild` + `Ty::rebuild` +
`Ty::replace` 5%, `List::find` (code looked up by place) 1.3%. So the cost of a cache hit (hash and compare the whole goal) is
about 30% of all cycles. In parse: allocation 10%, the B-tree of IDs 6%, `sha1_smol` 3.2%, `proc_macro2` 7%, `syn` 7%.

## What the solver is asked (one run)

| Question | Before (code read twice) | After (code read once) | Answer known |
|---|---:|---:|---|
| a question from a body (`Impls::ask`) | 496,471 | 248,269 | |
| trait goal (`prove_trait`) | 16,846,784 | 8,409,871 | 89%: 1% in the question, 22% in all code, 66% with unknowns; 11% worked out, 0.03% a circle |
| equal goal (`prove_equal`) | 361,707 | 180,898 | 4,370,045 known |
| what a drop runs (`Impls::drops`) | 1,362,113 | 681,385 | 56% |
| method (`Impls::method_with`) | 520,520 | 260,331 | no cache |
| associated item (`Impls::item`) | 253,148 | 126,663 | no cache |

The halves after the change show that the second read asked exactly the same questions: the solver has no state between the two
reads.

## The cheap wins, taken

All on the fixed copy, records present, three turns by turns against the binary of the commit before.

| Binary | CPU s | Wall s | Peak RSS MB | Pieces |
|---|---|---|---|---|
| before (`202926adf`) | 338.1, 353.0, 360.2 | 48.4, 63.7, 66.8 | 3,851 to 3,928 | |
| Read the code of all packages once (`a2d4dee86`) | 195.9, 209.4, 196.2 | 38.9, 54.0, 39.3 | 3,745 to 3,780 | the same, byte for byte |
| before (`a5f5e425a`) | 197.4, 202.9, 200.2 | 39.7, 46.7, 44.6; `facts` 5.6, 7.3, 6.4 | 3,737 to 3,858 | |
| Read the files of the facts on all threads (`84c02d93b`) | 200.8, 204.0, 194.4 | 42.1, 45.5, 33.8; `facts` 4.3, 4.4, 3.9 | 3,766 to 3,794 | the same, byte for byte |

Load 22-33 for the first, 12-34 for the second. The whole run's wall time of the second commit lies within the noise of `index`
(27 to 38 s with the load), the phase itself does not.

**Read the code once.** `check-reach` read the code of every package twice: once for the tree of each body, and again in
`store_workspace` for the rows. Now `index` takes the code out of the graphs as the store did (`take_codes`), reads each package
once, and makes both the trees and the rows from that one report (`Together::typed_of`, `store_typed_workspace`). Packages are
read two at a time, largest first: the bodies of each are read on all threads, and each holds its report until it is read.

Tried and not kept: all packages at once (CPU the same, wall 31 to 45 s, peak RSS 4,120 to 4,262 MB: 8-11% more than before
because up to 16 reports are alive at once) and four at a time (CPU the same, peak 4,032 to 4,182 MB). Two at a time with
`give_memory_back` before the store stays below the old peak.

Other workspaces, one run each, old against new binary, pieces the same:
- larger: the copy of ploke with `syn` 2.0.119 as a member (80,406 pieces): CPU 225.2 -> 133.6 s, wall 62.9 -> 33.2 s, peak RSS
  4,384 -> 4,496 MB (load 27 against 21);
- smaller: `tests/fixture_workspace/fixture_mock_serde` (14 files, 82 pieces): 0.2 s, CPU 0.4 s, 93 -> 100 MB.
Not run: a single package without a `[workspace]` section (the tool refuses it) and a workspace of registry crates
(`tokio` + `windows` + `web-sys`: the tool stops at a duplicate module path in `tokio`), the same with both binaries.

## Where the wall time goes now

One run with the tool after both commits, load 23, wall 55.4 s with the tool on (39 to 45 s off), CPU 361 thread-s, 452,848 spans.

| Phase | Wall s | Share | Thread-s | Threads busy | Gain at most |
|---|---:|---:|---:|---|---|
| parse | 4.7 | 8% | 18.6 | 53% on 2 threads, 70% of the file parses with no thread busy | 3 s |
| records: add to members | 6.0 | 11% | 6.0 | 1 thread | this run came after builds that changed the build scripts' output; 1.1 s otherwise |
| read code (once, two packages at a time) | 30.2 | 55% | 314.4 | 54% on 9+ threads, 14% on 1 | the solver: see below |
| of it: types in bodies | | | 214.8 | 44% on 9+, 25% none | |
| of it: unwritten calls | | | 145.7 | | 46% of all thread-s |
| of it: names in bodies | | | 32.3 | | |
| of it: impls of each target | | | 20.2 | 82% none | |
| store | 6.1 | 11% | 8.2 | 81% on 1 thread | 2 s: `transform_types`, `transform_functions`, `transform_defined_types` one after the other, then the writes |
| facts | 5.4 | 10% | 10.6 | 92% on 1 thread | 1 s |
| of it: read back | 3.1 | | 3.1 | 1 thread | the queries of the database |
| of it: unread | 1.6 | | 1.6 | 1 thread | |
| walk, twice | 1.3 | 2% | 1.3 | 1 thread | 1 s |
| report | 0.7 | 1% | 0.7 | 1 thread | |

(The run with the tool on is slower than without: the 450,000 spans cost about 10 s of wall time. The shares are what matter.)

## rustc and rust-analyzer on the same source

The same copy of the source, the same target folder (`.tmp/speed/cargo-target`, new), rustc 1.101.0 for `cargo check`,
rust-analyzer 1.100.1 (stable) with that folder. Ours: the binary of the last commit, the user's records (warm) or an empty cache
folder (cold).

| Tool | From nothing | After an edit in seven bodies of `ploke-core` | Nothing changed | Peak RSS |
|---|---|---|---|---|
| `cargo check --workspace --all-targets -j 8` | wall 76.5 s, CPU 334 s | wall 19.4 s, CPU 45.8 s (19 crates again) | wall 1.1 s, CPU 0.4 s | 4.9 GB from nothing, 3.5 GB after the edit |
| rust-analyzer `analysis-stats --parallel`, inference only (MIR, layouts and const eval off) | its own clock: lowering 12.7 s, parallel inference 53.7 s, total 104.3 s; wall 121.7 s, CPU 265 s | not measured: the editor keeps its state between edits | | 6.9 to 7.1 GB |
| rust-analyzer `analysis-stats --skip-inference` (lowering only) | its own clock: total 50.4 s; wall 60.5 s, CPU 50.7 s | | | 7.2 GB |
| rust-analyzer `analysis-stats --parallel` with everything on | killed at 7 GB after 134 s (lowering 10.0 s, inference 35.2 s done) | | | |
| ours, records there | wall 37 to 45 s, CPU 195 to 209 s | wall 37.3 s, CPU 195 s: a full run | a full run | 3.8 GB |
| ours, records absent (made in the run) | wall 122 s, 133 s; CPU 469 s, 479 s | | | 3.9 GB |

Load 18 to 33. `-j 8` for `cargo check` because of the memory limit of 7 GB on this machine; ours and rust-analyzer took all 16
threads. rust-analyzer's "database loaded" is small (1 to 4 s) because `cargo check` had filled the target folder before: so its
figures are for the members only, like ours with records.

**From nothing ours takes 1.6 times `cargo check`; after an edit 2 times; and unlike `cargo check` (1.1 s) ours does not profit
from a workspace in which nothing changed.** rust-analyzer type-checks the members in 104 s of its own clock with 7 GB; ours
answers a larger question (which function reaches what, for all targets, with the gaps named) in 195 s of CPU with 3.8 GB.

## A fault seen beside the task

The stored rows and the trees did not come from the same view of the code. `store_workspace` took the code out of the graphs
(`take_codes`) before it read it again, and the second read made the rows from those stripped graphs, while the trees came from
the first read, with all the code in the graphs. `named::first_words` (which packages the code of a target names, and so whose
impls count) reads the code of the graph, so the two reads disagreed. Measured by accident with a single read on the full graphs:
968 pieces change (843 forbidden -> can't tell, 109 clear -> can't tell, 16 allowed -> can't tell), with `package` and `name` as
the new reasons. The single read of commit `a2d4dee86` strips the graphs first, as the store did, and the pieces are those of
before. Whether a target's named packages should be found in all of its code is a decision for the owner; the TUI's
`store_workspace` has the same stripped view. The comment on `take_codes` says the graph "can then still be asked for its impls",
which holds for `InCode` (it filters by `counts`) but not for `first_words`.

**Corrected on 1 Jan (lane `night-named`).** The two views of the code were real, and `take_codes` now keeps the words of each code
with the graph ([design-outside-signatures](2026-12-27_project-survey/design-outside-signatures.md), "Named in the code of a
function"). But the 968 pieces did not come from it. With `cargo check --workspace --tests` run before each measurement, so that the
records have the output of the build scripts, `check-reach` on the same copy of the source gives the same 73,929 verdicts with
the code taken out, with all the code in the graphs, and with the words kept: 2 pieces lose a reason and stay open. The reasons
`package` and `name` are those of records that are missing or poorer: with the output of the build scripts gone from `target/`
(an empty folder with only `.rustc_info.json`), the same binary changes 5,541 pieces (197 clear -> can't tell, 38 forbidden ->
can't tell, 23 allowed -> can't tell, 13 can't tell -> clear) and adds `package` (461) and `name` (118). The log of the night
found `target/` in that state after a `cargo clean` in another worktree; whether it was so at the time of the measurement above,
I did not check.

**The 5,541 by group, with the answer of rustc for each** (1 Jan, lane `night-named`). A piece is joined to rustc's by its last
name and place (`compare_rustc_reach.py`; "no partner" is a closure or a test that rustc's list has not). Counted by verdict and
reasons, 5,537 of them: 4,368 `can't tell` -> `can't tell` (rustc: 2,454 clear, 455 protected, 1,367 no partner, 58 forbidden, 34
hold a door), 704 `forbidden` -> `forbidden` (162, 41, 468, 33 clear) and 192 `allowed` -> `allowed` (57 protected, 135 no
partner), which keep their verdict with other reasons. Other verdict: 197 `clear` -> `can't tell` (rustc: 131 clear, 15 protected,
51 no partner) with the reasons `deref, drop` (115), `deref, drop, operator` (31), `deref, drop, method` (13), `drop` (12),
`drop, operator` (8), `drop, method` (6): the `Drop` and `Deref` of a type of a package that was not read, doubts where rustc has
none; 38 `forbidden` -> `can't tell` (16 forbidden, 5 hold a door, 17 no partner) with `may-cross`, `may-reach` and `method`: a
right "forbidden" lost to a doubt; 23 `allowed` -> `can't tell` (10 protected, 13 no partner); 13 `can't tell` -> `clear`, all by
losing a `drop` doubt (rustc: 5 clear, 8 no partner). Two more are places that hold two pieces, an `allowed` and a `can't tell`
one, which the join by name and place confounds; the last four of the 5,541 differ only in the door or the way written with
them. So with poorer records nothing became `clear` where rustc has a door, and what was lost was 197 right "clear", 38 right
"forbidden" and 23 right "allowed". The 8 without a partner are for the lane of the build scripts, which owns the records.

## Larger changes, by gain (not built)

1. **Keep something between runs** (an edit costs a full run, 195 s of CPU): the rows and trees of the members that did not change,
   keyed by the hash of their files as the records of the outside packages are. Depends on the design of the stored code
   (`design-store-cost.md`). Gain after an edit: most of the run.
2. **Ask the solver less** (215 thread-s of 314 in `read code`, 8.4 M trait goals for 248,000 questions from bodies): `note_runs`
   (operators, `*`, `?`, drops) alone is 146 thread-s. A cache for methods and associated items (none today: 260,000 and 127,000
   asked), and fewer goals per question. Gain: up to half of `read code`.
3. **Make a cache hit cheaper** (30% of all cycles: SipHash and `PartialEq` of whole goals): intern goals so that a hit is one
   comparison of pointers, or keep a hash in each `Goal` built once. Gain: up to 20% of all CPU.
4. **Parse the members at once** (4.7 s, 53% of it on two threads): the members are parsed one after the other. Gain: 3 s.
5. **Store in parallel** (6.1 s, 81% on one thread): the three transforms at once, then the writes. Gain: 2 s.
6. **Walk once** (1.3 s, one thread): the two walks share the pieces. Gain: 0.6 s.

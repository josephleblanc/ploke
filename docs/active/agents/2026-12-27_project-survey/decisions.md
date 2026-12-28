# Ingestion decisions: where the discussion stands

One question is open at a time. Side topics go under "Parked", so they can be dropped without being lost.
The proposal under discussion is [ingestion-design.md](ingestion-design.md). Nothing in it is agreed yet.

"Get the configuration from Cargo, start at each target's root file, and find the rest from there" contains
several decisions. The questions asked on 2026-12-27 all follow from them.

| # | Question | Depends on | Settles | State |
|---|---|---|---|---|
| 0 | What shape should the pipeline have? Parallel per file, or a walk from each root | - | Speed, and what the later steps may assume | **decided: keep the current one** |
| 1 | **What is the graph a picture of?** One build, or the source a person edits? | 0 | Whether one configuration is enough, and which | next, raised only as a fix needs it |
| 2 | Which roots count? Libraries, binaries, tests, examples, benches, build scripts, files nothing reaches | 1 | Targets, test code | waiting |
| 3 | What happens when ploke cannot know? Hidden modules, unexpanded macros, missing `cfg` values | 1, 2 | Rejecting crates, and what a failed lookup may claim | waiting |
| 4 | What may ploke run to find out? `cargo metadata`, `cargo check`, build scripts | 3 | Permission, offline use, failure when a build fails | waiting |

The working definition is the result of these four, not a separate question.

## Decided

**rustc is the reference for the right answer, not for the architecture** (owner, 2026-12-28). Follow it where it suits a tool for
retrieval and semantic edits. How ploke gets to the answer is a separate choice.

**Keep the current parallel parsing pipeline** (owner, 2026-12-28). Macro expansion will need a later pass. Moving `cfg` evaluation, module
paths and IDs out of the workers was proposed and set aside: no large gain in correctness or speed is expected, and there are bigger
faults to fix first. It may be revisited with performance work. Faults are fixed inside the current pipeline, not by redesigning it.

## Question 0: the pipeline

The owner's aim: parse files in parallel with no memory shared between threads, because each added pass may lower the
speed limit. My proposal put each target on one thread and did not say that this reversed a design that was kept on purpose.

Measured in release builds, best of three, 4 threads, milliseconds. Embedding is not included.

| Crate | Parse files | Merge and tree | Link types | Store |
|---|---:|---:|---:|---:|
| `syn` 2.0.100 | 89 | 761 | 85 | 1,256 |
| `naga` 29.0.3 | 209 | 203 | 79 | 1,797 |
| `wgpu-core` 29.0.3 | 100 | 235 | 571 | 2,324 |
| `egui` 0.33.3 | 106 | 276 | 422 | 2,332 |
| `ploke-tui` | 103 | 195 | 1 | 525 |
| `ploke-eval` | 395 | 3,079 | 4 | 2,756 |

- Parsing scales well: `naga` takes 691, 350 and 209 ms on 1, 2 and 4 threads. The slowest single file sets its limit, at 8 to 21 times
  one thread, judging by `syn` parse times alone.
- Parsing is 3 to 13% of the total. Merging and storing did not get faster with more threads.
- The two ploke crates link almost no types because their library is lost (F27).
- In the macro experiment, 572 of 881 crates expanded nothing. The prototype needed one pass for 735 and at most four.

**Suggested and set aside, except for macro expansion as a later pass:**

1. In parallel, turn each file into plain data: items with their conditions, `mod` lines, macro definitions and macro calls.
   This depends only on the file, so it can be cached by content and reused for another configuration.
2. Join once: apply the configuration, follow `mod` from each root, match calls to definitions.
3. Expand the matched calls in parallel and treat each result as a small file. Repeat 2 and 3 only if something new appears.
4. Link and store.

## Parked

- Building step 1 of the proposal: waits for question 1.
- Removing `docs/archive/todos`, `docs/archive/plans/todos` and `docs/archive/misc`: unrelated to ingestion, needs the owner.

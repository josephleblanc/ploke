# Ingestion decisions: where the discussion stands

One question is open at a time. Side topics go under "Parked", so they can be dropped without being lost.
The proposal under discussion is [ingestion-design.md](ingestion-design.md). Nothing in it is agreed yet.

"Get the configuration from Cargo, start at each target's root file, and find the rest from there" contains
several decisions. The questions asked on 2026-12-27 all follow from them.

| # | Question | Depends on | Settles | State |
|---|---|---|---|---|
| 1 | **What is the graph a picture of?** One build, or the source a person edits? | - | Whether one configuration is enough, and which | **open, discussing** |
| 2 | Which roots count? Libraries, binaries, tests, examples, benches, build scripts, files nothing reaches | 1 | Targets, test code | waiting |
| 3 | What happens when ploke cannot know? Hidden modules, unexpanded macros, missing `cfg` values | 1, 2 | Rejecting crates, and what a failed lookup may claim | waiting |
| 4 | What may ploke run to find out? `cargo metadata`, `cargo check`, build scripts | 3 | Permission, offline use, failure when a build fails | waiting |

The working definition is the result of these four, not a separate question.

## Decided

Nothing yet. Each entry gets the decision, the reason, and what was rejected.

## Parked

- Building step 1 of the proposal: waits for question 1.
- Removing `docs/archive/todos`, `docs/archive/plans/todos` and `docs/archive/misc`: unrelated to ingestion, needs the owner.

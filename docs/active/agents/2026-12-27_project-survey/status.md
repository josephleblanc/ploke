# Project status

As of 2026-12-27, branch `nomon/project-survey`. Status words are defined in the
[README](README.md). Numbered findings are in [findings.md](findings.md).

Evidence is the test suite, compiler checks, 936 published crates, small probe crates, and
code reading. "Read only" marks claims that were not run.
Nothing has been run against a live model, and no UI has been opened.

## Core: used by both the TUI and the improvement loop

| Capability | Status | Evidence |
|---|---|---|
| Parse a crate | partly works | 918 of 936 published crates parse without an error, but that hides large losses: `serde_core` comes out empty and `tokio` keeps 45 of 286 files. Against rustc, 85% of files are kept ([compilation-model.md](compilation-model.md)) |
| Parse a package with a library and a binary | works | Every library and binary is kept (F27, fixed 2026-12-28). A binary's imports are not yet linked to its library |
| Parse a crate, edition 2015 | partly works | Lost files fixed (F23). Generic parameters and associated items are still missing (F10) |
| Parse a workspace | partly works | Parses ploke itself. `ploke-egui` still loses about a third of its functions to `cfg` (F28). One failing member fails everything (F13) |
| Resolve type names to definitions | partly works | Misses are not reported (F31). Tests pass on fixtures. Five real-crate snapshots could not be tested here |
| Trait resolution | partly works | Names resolve in 18 of 19 probe shapes; one glob re-export case fails (F37). Matching impls to bounds or method calls does not exist |
| Call resolution | not on this branch | PR 74 resolves 24% of calls on real crates and counts the rest honestly (F45) |
| Write the graph to the database | partly works | Tests pass, and F36 and F38 are fixed. Many kinds of edge are still not stored (F39, F40) |
| Query the database | works on fixtures | `ploke-db`: 171 pass. 34 of 35 failures need missing real-crate snapshots |
| Local embeddings | partly works | A fixture database builds with a local model. Methods are never embedded (F41, read only). Many tests skip silently |
| Search and context building | works on fixtures | In the TUI, keyword search sees names only (F42, read only). `ploke-rag`: 44 pass, 8 fail; 7 need missing snapshots, 1 is out of date |
| Checked file reads and edits | works | `ploke-io`: 40 of 40 pass |

## TUI

| Capability | Status | Evidence |
|---|---|---|
| Commands, tools, edit proposals | works in tests | `ploke-tui`: 429 pass, 3 fail; 2 need a provider, 1 is out of date |
| Conversations with a model | untested | Needs a key |

## Improvement loop

| Capability | Status | Evidence |
|---|---|---|
| Loop state machine, records, history | works in tests | `ploke-eval`: 1,524 pass, 22 fail, mostly missing local data |
| Local walk server | partly works | Socket ownership check is unreliable (F17) |
| A full generation of the loop | untested here | A July review records three generations and two handoffs. See [improvement-loop.md](improvement-loop.md) |
| Eval database schema | partly works | 77 relations; contents of 30 are used. Concurrent writers can lose rows (F47, read only). See [eval-storage.md](eval-storage.md) |
| Logs and record files | partly works | At least 40 kinds, with duplicate and unread ones. See [eval-storage.md](eval-storage.md) |
| `ploke-egui`, `ploke-walk-ui` | untested as apps | Unit tests pass (96 and 68). Not opened. Slow loading has a likely cause: [ui-performance.md](ui-performance.md) |

## Unused

- 633 unused items in `ploke-eval` and 153 in all other library crates together (F14).
- Four libraries nothing depends on (F3).

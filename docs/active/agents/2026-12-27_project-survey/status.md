# Project status

As of 2026-12-27, branch `nomon/project-survey`. Status words are defined in the
[README](README.md). Numbered findings are in [findings.md](findings.md).

Evidence so far is the test suite, compiler checks, and parsing 936 published crates.
Nothing has been run against a live model, and no UI has been opened.

## Core: used by both the TUI and the improvement loop

| Capability | Status | Evidence |
|---|---|---|
| Parse a crate | partly works | 918 of 936 published crates parse without an error, but code is lost silently: most `cfg` conditions (F28), `extern` blocks (F29), macro calls (F34) |
| Parse a package with a library and a binary | **broken** | The library is dropped, including in `ploke-tui` and `ploke-eval` (F27) |
| Parse a crate, edition 2015 | partly works | Lost files fixed (F23). Generic parameters and associated items are still missing (F10) |
| Parse a workspace | partly works | Parses ploke itself without an error, but keeps almost nothing of its main crates (F27). One failing member fails everything (F13) |
| Resolve type names to definitions | partly works | Misses are not reported (F31). Tests pass on fixtures. Five real-crate snapshots could not be tested here |
| Trait resolution | not surveyed | Owner reports it is poor. Phase 2 |
| Call resolution | not on this branch | Only in PR 74. Owner reports it is poor |
| Write the graph to the database | works | `ploke-transform`: 33 of 33 tests pass |
| Query the database | works on fixtures | `ploke-db`: 171 pass. 34 of 35 failures need missing real-crate snapshots |
| Local embeddings | works | Built a fixture database with a local model. Many tests skip silently |
| Search and context building | works on fixtures | `ploke-rag`: 44 pass, 8 fail; 7 need missing snapshots, 1 is out of date |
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
| A full generation of the loop | untested | Needs a key |
| Eval database schema | not surveyed | About 70 relations. Owner reports it is poor. Phase 3 |
| Logs and record files | not surveyed | Dozens of file types named in code. Phase 3 |
| `ploke-egui`, `ploke-walk-ui` | untested as apps | Unit tests pass (96 and 68). Not opened; speed not measured |

## Unused

- 633 unused items in `ploke-eval` and 153 in all other library crates together (F14).
- Four libraries nothing depends on (F3).

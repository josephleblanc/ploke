# Test baseline

Run on 2026-12-27 at `b4bad0a45`, on a fresh Linux machine (4 cores, 7.8 GB) with no
model keys. Binaries came from `cargo test --workspace --no-run --locked`. Tests ran
with a separate `HOME`. Every failure was run again on its own.

**3,325 passed, 274 failed, 109 ignored.** No test hung.

## Why tests failed

| Cause | Tests |
|---|---:|
| Database snapshots not on this machine | 208 |
| Paths hard-coded to `/home/brasides/...` | 17 |
| No model provider key or project ID | 17 |
| No recorded eval run for `BurntSushi__ripgrep-2209` | 13 |
| Missing checkouts of serde, axum and memchr | 8 |
| Missing files under `crates/ploke-tui/data/models/` | 4 |
| Code problem: walk-server socket ownership (F17) | 4 |
| Flaky: pass alone, fail together (F18) | 2 |
| Caused by this test setup | 1 |

A passing or failing count for the 208 snapshot tests is not known until they can
run. They cover most of `ploke-rag` and much of `ploke-tui` and `ploke-db`.

## By crate

| Crate | Passed | Failed | Ignored |
|---|---:|---:|---:|
| ploke-core | 19 | 0 | 1 |
| ploke-db | 135 | 71 | 17 |
| ploke-egui | 96 | 0 | 1 |
| ploke-embed | 58 | 5 | 12 |
| ploke-error | 2 | 0 | 0 |
| ploke-eval | 1,522 | 24 | 28 |
| ploke-io | 40 | 0 | 1 |
| ploke-llm | 168 | 15 | 5 |
| ploke-mbe | 4 | 0 | 0 |
| ploke-protocol | 25 | 0 | 0 |
| ploke-rag | 12 | 40 | 0 |
| ploke-records | 88 | 0 | 14 |
| ploke-selection-score | 88 | 0 | 0 |
| ploke-test-utils | 7 | 4 | 0 |
| ploke-transform | 33 | 0 | 0 |
| ploke-tree | 71 | 0 | 6 |
| ploke-tui | 341 | 91 | 12 |
| ploke-ty-mcp | 6 | 0 | 0 |
| ploke-walk-ui | 68 | 0 | 0 |
| syn_parser | 497 | 20 | 12 |
| xtask (integration only, see F19) | 45 | 4 | 0 |

## Limits of these numbers

- `syn_parser` ran with `typed_type_graph` on, because the workspace build turns it on.
- 28 of the 55 `ploke-embed` library passes print "skipping" and check nothing unless
  an environment variable is set. `ploke-eval` has similar code that was not counted.
- The 103 tests in F4 are not compiled, so they do not appear as ignored.

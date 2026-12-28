# Proposed order of work

For the owner to change. Finished items are struck through. "Size" is a rough guess at the change.

## Design work needed first

**Superseded 2026-12-28:** the owner chose to keep the current pipeline and fix faults inside it, in the order F27, F28, then
search (F41, F42). See [decisions.md](decisions.md).

Library plus binary (F27), `cfg` (F28), macro calls and `extern` blocks (F29, F34) were first listed here as
separate choices. They are one connected problem: which items exist before linking starts.
See [compilation-model.md](compilation-model.md) for the evidence and open questions. Re-export linking
belongs with it; shortest public path can wait.

PR 74 should wait for this work: its results depend on F27, F28, F34 and F36.

Backup fixtures can be regenerated when the schema changes (owner, 2026-12-27).

## 1. Stop losing code

| Fix | Finding | Size |
|---|---|---|
| ~~Library and binaries of one package~~ | F27 | done; saved databases must be rebuilt |
| ~~`cfg` conditions on items~~ | F28 | done; saved databases must be rebuilt |
| Repeated macros share an ID | F52 | small |
| Macros, `extern` blocks | F29, F34 | large: a later pass |
| ~~Valid crates that cannot be stored~~ | F36 | done |
| ~~Table keys~~ | F38 | done; old saved databases must be rebuilt |
| Count unresolved imports and types by cause | F30, F31 | medium |
| ~~Turn unused fallbacks into errors~~ | F33, F35 | done |
| `?Sized`, const arguments | F32 | small |
| Edition 2015 gaps | F10 | medium |

Keep `tools/ploke_audit.rs` and `tools/db_audit.rs` as a check: turn them into a test that compares
source items with stored rows on a few pinned crates. That would have caught F23, F27, F28
and F38.

## 2. Make search see it

~~Methods in the index (F41), code text in keyword search (F42), re-embedding after edits (F43)~~ (done), method
parameters and generics (F40), import links (F39).

## 3. Trust the tests

Make `cargo test -p syn_parser` build (F5), port the 46 useful disabled tests, delete the 35 covered or dead ones,
remove the four permanent flags (F16).

## 4. Improvement loop

Owner database writes and lost run records (F47, F48), then reduce storage
([eval-storage.md](eval-storage.md)), then one live generation once there is a key.

## 5. UI speed

Buffer the run-record reader and load off the UI thread ([ui-performance.md](ui-performance.md)).

# Proposed order of work

For the owner to change. Nothing here is started. "Size" is a rough guess at the change.

## Decisions needed first

1. **Library and binary in one package (F27).** Give each its own root and path space (right,
   larger, changes IDs or paths), or prefer the library for now (small, drops the binary).
2. **`cfg` (F28).** Evaluate for one target and report anything unknown, or keep every branch and
   mark its condition. The second also helps the 7 crates that fail on `cfg` twins (F25).
3. **How strict to be.** When a macro call or `extern` block is found, fail the crate, or store a counted
   "not modelled" record with its location? Failing would reject most published crates:
   167 of 294 in the sample have a module-level macro call. The record is recommended.
4. **Shortest public path and re-export linking.** Finish or remove? 33 disabled tests wait on this.
5. **PR 74.** Merge before or after the ingestion fixes? After is recommended: its results depend on
   F27, F28 and F36.

## 1. Stop losing code

| Fix | Finding | Size |
|---|---|---|
| Library and binary | F27 | large, or small stopgap |
| `cfg` evaluation | F28 | medium |
| Valid crates that cannot be stored | F36 | small, three separate fixes |
| Table keys | F38 | small, but changes the schema and every fixture |
| Count unresolved imports and types by cause | F30, F31 | medium |
| Turn unused fallbacks into errors | F33, F35 | small |
| `?Sized`, const arguments | F32 | small |
| `extern` blocks, macro calls | F29, F34 | medium |
| Edition 2015 gaps | F10 | medium |

Keep `tools/ploke_audit.rs` and `tools/db_audit.rs` as a check: turn them into a test that compares
source items with stored rows on a few pinned crates. That would have caught F23, F27, F28
and F38.

## 2. Make search see it

Methods in the index (F41), code text in keyword search (F42), re-embedding after edits (F43),
method parameters and generics (F40), import links (F39).

## 3. Trust the tests

Make `cargo test -p syn_parser` build (F5), port the 46 useful disabled tests, delete the 35 covered or dead ones,
remove the four permanent flags (F16).

## 4. Improvement loop

Owner database writes and lost run records (F47, F48), then reduce storage
([eval-storage.md](eval-storage.md)), then one live generation once there is a key.

## 5. UI speed

Buffer the run-record reader and load off the UI thread ([ui-performance.md](ui-performance.md)).

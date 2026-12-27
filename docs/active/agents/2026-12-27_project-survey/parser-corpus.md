# Parser run on published crates

`xtask parse phases-merge` (unoptimized build) on all 936 crates in this machine's
cargo cache, 2026-12-27, with a 60-second limit each.

**918 parsed, 18 did not.** Parsing without an error does not mean the graph is
complete; see F23 and KL-007.

| Edition | Crates | Parsed |
|---|---:|---:|
| 2015, or none given | 71 | 68 |
| 2018 | 295 | 289 |
| 2021 | 502 | 493 |
| 2024 | 68 | 68 |

## The 18 failures

| Cause | Crates |
|---|---|
| Two modules with the same path, chosen by `cfg` | async-std, libc 0.2.192, linux-raw-sys (2 versions), portable-atomic, rustix (2 versions) |
| `#[path]` target not found | native-tls, regex-automata 0.1 |
| Assertion fails while pruning (panic) | serde_with, term |
| Stack overflow (process abort) | typenum (2 versions) |
| Over 60 seconds | ash (128k lines), aws-lc-sys (413k lines) |
| Duplicate import ID | ahash |
| One file fails, so the crate fails | erased-serde |
| Old syntax not accepted | fxhash |

## Relations kept after merging

On a random sample of 200 crates, merging keeps this share of the relations found in
individual files (median): 45% for edition 2015, 100% for 2018 and 2021, 77% for 2024
(only 12 crates). Some loss is correct, because code for other platforms is dropped.
The edition-2015 loss is F23.

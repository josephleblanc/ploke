# `syn_parser` tests: what to do with the disabled ones

From reading test bodies on 2026-12-27; none of these tests were run. A sub-agent did the
grouping, and a few entries were spot-checked.

**114 tests are disabled by `not(type_bearing_ids)`.**

| Group | Tests | Meaning |
|---|---:|---|
| Already covered | 6 | An enabled test checks the same thing. Delete |
| Port | 46 | The behaviour exists and nothing else checks it |
| Delete | 29 | Empty, contradictory, about removed behaviour, or could never pass |
| **Owner decision** | 33 | They test shortest public path (28) and re-export linking (5), which are not wired in |

## Worth porting first

- Discovery errors: missing or invalid crate manifest, missing `src`, missing crate path.
- Parsing the same crate twice gives identical IDs. The rest of the system relies on this.
- IDs differ between crates and between scopes.
- Struct field names, visibility and types.
- Macro nodes: 18 tests that could be a handful of table-driven cases.

They need porting, not only un-gating: helpers they import are no longer part of the build.

## Other disabled tests

12 ignored, 29 behind `not(typed_type_graph)`, 2 behind `convert_keyword_2015`, 5 commented out.

## Enabled tests that prove little

- `tests/cfg_handling/parse_cfg_attempt.rs:187` tests a copy of the `cfg` evaluator defined in
  the test file. The real one is wrong (F28) and no test showed it.
- `tests/full/mock_serde_parse.rs` accepts any error, or passes early on known ones (7 tests).
- `tests/full/github_clones.rs`: 9 tests only print. 2 of them pass when the checkout is missing.
- 23 tests check only that parsing returned `Ok`, which F23 and F27 satisfy.

## Code behind the four permanent flags

| Flag | Lines removable in `src` | Note |
|---|---:|---|
| `type_bearing_ids` | 2 | About 7,600 more in tests, after porting |
| `reexport` | 88 | Off branch does not compile |
| `not_wip_marker` | 102 | Off branch is mostly `todo!()` |
| `cfg_eval` | 439 | Off branch keeps items from every `cfg` branch. That idea is worth keeping when F28 is fixed; the code is not |

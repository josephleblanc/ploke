# Lane `tools`: what agents are told of macros

Branch `wren/m-tools`, 2026-12-30.

## Answers and what they cost

Tokens are estimated as characters / 4. Lists are cut (40 names, 10 files or reasons, 5 calls for each reason), counts are not.

| Question | Where | Tokens |
| --- | --- | --- |
| Who made this item, which text to edit, what else did the call make | `code_item_edges`, `macros.made_by` | 65 to 200 |
| Where is this macro used, what would change | `code_item_edges` of the macro, `macros.used_by` | 100 to 175 in the tests; grows to 10 files |
| What is missing in this module or type | `code_item_edges`, `macros.missing` | 35 to 40 for one reason |
| Why is this item not found | the errors of `code_item_lookup` and `code_item_edges`, the note of `request_code_context` | about 60 and 20 for each more reason |
| What did my edit do to made items | `macro_effects` in the result of an applied edit | 40 and more |

Without macros around an item, nothing is added. A derive counts as a call, but not in `macro_effects`, and not as a reason why a struct or
function is not found.

The search note only comes when a search has no result at all. A dense search nearly always has one.

## Time

Debug build, `syn` 2.0.100 (2,057 calls, 2,427 made items, 1 gap):

| Query | Time |
| --- | --- |
| all gaps | 28 ms |
| packages with outdated macros | 4 ms |
| changes after an edit that changed nothing | 129 ms, reads one row of each macro call |
| uses of a macro that makes 795 items | 5.4 s before the limit of 100 addresses, not measured since |

An address costs about 7 ms in this build. Nothing was measured in a release build, and nothing on ploke's own workspace: indexing it in
a debug build did not end in the time there was. `lookup_cost.rs` checks that the allocations do not grow with the crate.

## When a macro of another package changes

- A loaded package: `used_macro` has the hash of each used macro. If the stored macro has another hash, the user is outdated.
- A package that is not loaded: `used_macro` has the hash of the file with the macro, and the file is read to compare.
- A macro that is gone from a loaded package, or was missing and is there now: its users are read again once, in the scan that
  changed the package. If that scan fails in between, they keep the old items until their own files change.
- `Cargo.lock` is now one of the files that a package is made from.

Not seen: a file of an unloaded package that matters without having the macro (a `use` that is added or removed, or the maker of a macro
that is itself made by a macro).

## Existing queries that treat made items by accident

Read, not changed:

1. `insert_rust_item` looks for the trait, impl or module in the text of the file. For a made one it says "No .. container found", and does
   not say that a macro made it.
2. `CommonFields::try_from_query_result` in `ploke-db/src/get_by_id/mod.rs` needs a place in a file, so it fails for a made item. I found no
   caller.
3. The comment above made code (`show_items` in `ploke-io`) and the refusal of an edit say "`Clone!`" for what `derive(Clone)` made.
4. `request_code_context` can show a module whose text has a call that is not expanded, and does not say so.

## Checks

- App check D15.12 (`tools/app-checks`) was wrong in all four versions and is right now. D15.4 is still wrong: vectors of the old text (lane
  `vectors`). To build the checks, `type_context_degraded` in `parts/driver.rs` has to become `type_context_gap`.
- The full suites ran before lane `deps` was merged in. After it: the tests of rows and links in `ploke-db`, `lookup_cost`, and 51
  integration tests of `ploke-tui`.

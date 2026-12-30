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

A search with results names only gaps that bear on it: those in a found impl, trait or type, and those whose call has a name of the search (a
word with `_` or a capital letter, or the only word). A gap in a found module does not count, since a root module has all of them.

Where a derive that is not expanded counts: for its type (`macros.missing`), for a method that is not found in its type, and in the message
after indexing, in a part of its own. It does not count for a module, for what a call made, for the uses of a macro, or for a search: it makes no
item of these, and in ploke 4,276 of 4,278 gaps are derives, so they hid the two calls.

## Files that `include!` brings

The items stand in the module with the `include!`, so a lookup still names the file with that call. What to edit is told with the file that is
brought: "The text of the item is in src/parts.rs:2. Edit that file." If the file is below `OUT_DIR`: "An edit there is lost: edit `build.rs`
or what that reads." The comment above the text and the refusal of an edit say the same. A call in such a file, a gap and a use of a macro have
its place too, and `used_macro.file_path` is that file for a macro that it defines.

New columns of `macro_call` (databases have to be made again): `outer_span` (where the call stands in what another call made), `included_file`,
`is_built` and `included_lines` (the lines of that file, since `made_text` has its tokens without spaces and comments). No ID changes.

## Containers for `insert_rust_item`

If the text of the file has no such module, trait or impl among its items, the graph is asked. A container that a call has word for word is
used like any other. For one that a macro made, the error names the call. If a gap there could make it, the error says so.

## Time

Release build, one run, medians of three calls. "Before" is `e57235e76` for ploke and part 1 (`fcca56055`) for `syn`; "after" has the gaps
picked first, the labels of impls read at once, and 40 addresses instead of 100.

ploke's workspace (20,593 calls and derives, 33,517 made items, 4,278 gaps, of which 4,276 are derives):

| What | Before | After |
| --- | --- | --- |
| gap message after indexing | 606 ms | 19 ms |
| a lookup that finds nothing | 550 ms | 27 to 32 ms |
| `code_item_edges` of `define_eval_schema!` (76 calls, 2,074 items) | 775 ms | 69 ms |
| `code_item_edges` of an item that it made | 747 ms | 57 ms |
| `code_item_edges` of the root module of `ploke-db` | 698 ms | 61 ms |
| which packages to read again after a change of `ploke-db` | not measured (the lane `speed` has 498 ms for the scan) | 6 ms |
| what macros make differently, nothing changed / 63 items changed | 41 / 97 ms | 40 / 100 ms |

`syn` 2.0.100 (2,059 calls and derives, 2,429 made items, 2 gaps):

| What | Before | After |
| --- | --- | --- |
| `code_item_edges` of `define_keywords!` (795 items) | 174 ms | 82 ms |
| `code_item_edges` of an item that it made | 187 ms | 90 ms |
| `code_item_edges` of `ast_struct!` (97 calls) | 269 ms | 30 ms |
| lookup of `Target` of one of many types | 44 ms | 25 ms |

## When a macro of another package changes

- A loaded package: `used_macro` has the hash of each used macro. If the stored macro has another hash, the user is outdated.
- A package that is not loaded: `used_macro` has the hash of the file with the macro, and the file is read to compare.
- A macro that is gone from a loaded package, or was missing and is there now: its users are read again once, in the scan that
  changed the package. If that scan fails in between, they keep the old items until their own files change.
- `Cargo.lock` is now one of the files that a package is made from.

Not seen: a file of an unloaded package that matters without having the macro (a `use` that is added or removed, or the maker of a macro
that is itself made by a macro).

## Left

`CommonFields::try_from_query_result` in `ploke-db/src/get_by_id/mod.rs` needs a place in a file, so it fails for a made item. I found no
caller.

## Checks

- App check D15.12 (`tools/app-checks`) was wrong in all four versions and is right now. D15.4 is still wrong: vectors of the old text (lane
  `vectors`). To build the checks, `type_context_degraded` in `parts/driver.rs` has to become `type_context_gap`.
- The full suites ran before lane `deps` was merged in. After it: the tests of rows and links in `ploke-db`, `lookup_cost`, and 51
  integration tests of `ploke-tui`.

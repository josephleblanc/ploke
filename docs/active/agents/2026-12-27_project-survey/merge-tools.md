# Lane `tools`: what agents are told of macros

Branch `wren/m-tools`, 2026-12-30.

## Answers and what they cost

Tokens are estimated as characters / 4. Lists are cut (40 names, 10 files or reasons, 5 calls for each reason), counts are not.

| Question | Where | Tokens |
| --- | --- | --- |
| Who made this item, which text to edit, what else did the call make | `code_item_edges`, `macros.made_by` | 65 to 200 |
| Where is this macro used, what would change | `code_item_edges` of the macro, `macros.used_by` | 100 to 175 in the tests; grows to 10 files |
| What is missing in this module or type | `code_item_edges`, `macros.missing` | 35 to 40 for one reason, about 45 for the line `on_items` of a module |
| Why is this item not found | the errors of `code_item_lookup` and `code_item_edges`, the note of `request_code_context` | about 60 and 20 for each more reason |
| What did my edit do to made items | `macro_effects` in the result of an applied edit | 40 and more |

Without macros around an item, nothing is added. A derive counts as a call, but not in `macro_effects`, and not as a reason why a struct or
function is not found.

A search with results names only gaps that bear on it: those in a found impl, trait or type, and those whose call has a name of the search (a
word with `_` or a capital letter, or the only word). A gap in a found module does not count, since a root module has all of them.

Where a derive that is not expanded counts: for its type (`macros.missing`), for a method that is not found in its type, and in the message
after indexing, in a part of its own. It does not count for what a call made, for the uses of a macro, or for a search: it makes no item of
these, and in ploke all but 2 of about 4,280 gaps are derives, so they hid the two calls. A call in the place of a type is treated the same.

A module does not list them either, but says how many there are, so that nobody reads "nothing is missing" (`missing.on_items`):

> The items in this module have macros that are not expanded (derives: 1982). Most frequent reason: `Serialize` is a procedural macro of the
> package `serde_derive 1.0.228`. `code_item_edges` of an item has the details.

`gaps_in` answers this. It goes up from the calls that are not expanded. For 328 items and root modules of ploke's packages, and for every item
of a small workspace (`gaps_of_items.rs`), its lists and numbers are equal to those of a walk down from the item.

## Files that `include!` brings

The items stand in the module with the `include!`, so a lookup still names the file with that call. What to edit is told with the file that is
brought: "Its text is in src/parts.rs:2, which the call brings in. Edit that file." If the file is below `OUT_DIR`: "An edit there is lost: edit `build.rs`
or what that reads, and build again." The comment above the text and the refusal of an edit say the same. A call in such a file, a gap and a
use of a macro have its place too, and `used_macro.file_path` is that file for a macro that it defines.

Columns (databases have to be made again, no ID changes):

- `macro_call.outer_span`: where a call stands in the text of an included file. Null for all others.
- `included_file.lines`: the line of each part of the included text, once for each file, since `made_text` has no spaces and comments.

The path is `macro_call.included_path` (lane `seams`), and whether a build script wrote the file follows from `build_script.out_dir`. So three of
my four columns are gone. What they cost in a saved database, in KB (each measured alone, over the rows of `macro_call`):

| Package | Calls | `outer_span` for all, as before | now | path | is built | lines at each call |
| --- | --- | --- | --- | --- | --- | --- |
| `syn_parser` | 2,652 | 36 | 12 | 12 | 16 | 16 |
| `libc` 0.2.175 | 1,888 | 56 | 8 | 8 | 12 | 12 |
| `serde_core` 1.0.228 | 1,928 | 56 | 12 | 12 | 16 | 16 |
| `syn` 2.0.100 | 2,194 | 52 | 8 | 8 | 12 | 12 |

A column that is null everywhere costs 8 to 12 KB there, which is what `outer_span` costs now. None of these packages has an `include!`.

## Containers for `insert_rust_item`

If the text of the file has no such module, trait or impl among its items, the graph is asked. The tool inserts nothing into a macro call, as before,
but the error now says why: the container stands in the call `as_is! src/lib.rs:31` (edit that call), or a macro made it (edit the call or the macro).
For an impl, another impl block in the file is the way out. If a gap there could make the container, the error says so.

The owner can decide whether inserts into containers that a call has word for word should be allowed. The place of the text is known.

## Time

Release build, medians of three calls. "Before" is `e57235e76` for ploke and part 1 (`fcca56055`) for `syn`, on fewer lines of code than "after".

ploke's workspace (20,815 calls and derives, 33,918 made items, 4,294 gaps, of which 4,292 are derives):

| What | Before | After |
| --- | --- | --- |
| gap message after indexing | 606 ms | 19 ms |
| a lookup that finds nothing | 550 ms | 26 to 30 ms |
| `code_item_edges` of `define_eval_schema!` (76 calls, 2,074 items) | 775 ms | 93 ms |
| `code_item_edges` of an item that it made | 747 ms | 78 ms |
| `code_item_edges` of the root module of a package | 698 ms (`ploke-db`) | 68 to 80 ms |
| `code_item_edges` in a module with 896 items (`ids/internal.rs` of `syn_parser`) | not measured | 132 to 167 ms |
| which packages to read again after a change of `ploke-db` | 498 ms for the scan (lane `speed`) | 6 ms |
| what macros make differently, nothing changed / 65 items changed | 41 / 97 ms | 37 / 92 ms |

`syn` 2.0.100 (2,194 calls and derives, 2,429 made items, 2 gaps):

| What | Before | After |
| --- | --- | --- |
| `code_item_edges` of `define_keywords!` (795 items) | 174 ms | 76 ms |
| `code_item_edges` of an item that it made | 187 ms | 92 ms |
| `code_item_edges` of `ast_struct!` (97 calls) | 269 ms | 36 ms |

"After" is `240c0b0f1`, with the links between packages of lane `reach`. Before these links and the counts of a module came in, `code_item_edges` took
10 to 33 ms less.

Over 100 ms is only the module with 896 items. Of its time, the neighbors take about 60 ms (each has to be named), `gaps_in` 28 and the search
for the call that made the item 20; the rest is for edges and links.

`gaps_in` alone, on 14 packages of ploke: about 28 ms for an item and 35 ms for a module, with the number and the reason. For the root module
of `ploke-eval` (1,982 derives inside) it is 36 to 41 ms. The mark was 18 ms, which an earlier form took for the list alone. A walk down takes
190 ms. About 13 ms of every form go into reading the rows of 3,900 gaps in `macro_call`.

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
- On `240c0b0f1`: ploke-db 332 passed and 3 failed, ploke-tui 565 and 2, ploke-transform 43 and 0, ploke-rag 48 and 8.
- On `e617f0425`, with lanes `leftapp`, `derives` and `reach`: syn_parser 1024 and 20, core, io and mbe 93 and 0, ploke-transform 43 and 0, ploke-db
  336 and 3, ploke-tui 577 and 2, ploke-rag 48 and 8. The last commit after it was checked with ploke-db (336 and 3) and the integration tests of ploke-tui (245 and 0).
- The failures are known: checkouts of serde and axum that are not on this machine, semver `matches`, a memchr checkout, two tests that need a Google
  account, and the 8 of ploke-rag in `MERGE.md`. `the_data_format_is_known` fails until the line for the joined schema is written.
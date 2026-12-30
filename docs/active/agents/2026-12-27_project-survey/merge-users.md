# Lane `users`: what keeps "who uses this" from being all of them

`users_of` answers with `ploke_core::Answer`: `All`, or `AtLeast` with the gaps. It says who *names* an item in a type, an
impl or a `use` line. Who uses an alias or an associated type that stands for it is a question about that alias or type.

| Gap | From | What would resolve it |
|---|---|---|
| What code names | always | `code_uses::users_of`, which has its own gaps: it would have to be asked here too |
| Names like the item, with a cause (the possible users) | `outside_gap`, `open_name` | the package loaded, the macro expanded, the feature decided |
| Other open names, which an unknown `use .. as ..` could give the item | the same | the same |
| Macro calls that are not expanded, in packages that can have the item | `crate_ids` of `macro_gap` | the macro expanded |
| Items that could not be read | `crate_ids` of `unread_item` | the parser |
| Packages that are not loaded and can have the item | `dependency` | loading them |

## The table `open_name`

Names that stay inside a package and have no link were counted in a log line and then forgotten: `NotFound`, `Missed`,
`MaybeFromMacro` and such. syn_parser itself has four `NotFound`, so an answer without them could be `All` and be wrong.

Shapes that were compared:

1. **Rows in `outside_name` that start with `crate`.** No new table, but the stage that links packages would have to skip
   them, and every reader of `outside_name` takes its first name for a package.
2. **Only a number for each crate.** Enough for "at least", but the function that names the item is then not told.
3. **A table of its own (built).** `open_name { namespace, source_id => kind, cause, path }`, one row for each name.

rustc has no such state: `rustc_resolve` keeps a name undetermined (`Determinacy::Undetermined`) only until all macros are
expanded, and what is left is an error. rust-analyzer looks for the text of the name and resolves each place it finds
(`ide-db/src/search.rs`, `FindUsages`); a place that it cannot resolve is left out without a word.

## Three tables so that a question starts from the item

`users_of` read every name without a link, and `gaps_in` and `gaps_at` every call that is not expanded, for each question.

| Table | Key | For |
|---|---|---|
| `open_name_at` | crate, name, source | which open names are called like the item. The crate comes first, as in `outside_user` |
| `open_total` | crate, package, cause, detail | how many open names there are, without reading them |
| `gap_at` | item, call | which calls that are not expanded stand in an item or on it |

Shapes that were compared:

1. **The name first in the key.** One lookup in place of one for each crate that can have the item (at most 40 in ploke).
   But all rows of a crate are found, replaced and removed by the ID that they start with; it would need a way of its own.
2. **`open_name_at` with cause and path in it.** Saves a join by the source, and repeats what `outside_gap`, `outside_name`
   and `open_name` have. The join is by their key, so it is not built.
3. **The calls that are not expanded as a list in the row of each item.** Changes 12 tables.

rustc keeps such maps in its metadata by definition (`rustc_metadata/src/rmeta/mod.rs`, `CrateRoot::tables`), one for each
kind of question. rust-analyzer keeps `ItemScope::unnamed_trait_imports` and the calls of a module in its `DefMap`.

For a module, `gaps_in` still goes up from all calls: what is in a module can be most of a package.

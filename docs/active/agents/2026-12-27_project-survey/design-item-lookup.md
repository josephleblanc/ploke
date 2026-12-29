# Finding one item without reading the crate: design

2026-12-29, for task 3b (F112). Proposed by a sub-agent that read ploke and the source of Cozo 0.7.6 without a solution of mine. Nothing here has been run yet; the queries are untested.

## Cause

Cozo looks a row up by key only if the known columns are the first ones of the key, without a gap (`query/ra.rs:1509`). Otherwise it copies the whole table into memory. `@ 'NOW'` keeps to the same rule. Two traps follow:

- A value written inside the braces counts as a known column. `*syntax_edge{source_id: x, target_id, relation_kind: "K" @ 'NOW'}` knows columns 0 and 2, and so reads the whole table. `relation_kind @ 'NOW'}, relation_kind == "K"` does not.
- With `:disable_magic_rewrite true` every rule is computed in full, so each must start from the wanted item.

`graph_resolve_exact` reads all of `file_mod` (by path, not a key), then everything in the file before it filters by module. `neighbors` reads all of `syntax_edge` twice, every impl, all of `type_relation`, and every module.
The same fault: `type_label`, `keep_modules_at`, `graph_resolve_edges`.

## Chosen: better queries, then tables for the other direction

    syntax_edge_in { target_id, source_id, relation_kind, at }
    module_at      { path, file_path, module_id, at => file_id }
    type_impl      { type_id, impl_id, at }

One more row for each edge and module, and one for each impl of a type in the crate. Written in the same place as the rows they mirror. rustc keeps the parent in each definition and the impls of each type; rust-analyzer keeps the container of
each item, the names of each module, and the impls by type. (From memory of the sub-agent.)

My own candidate had the first table too, and names by module in place of `module_at`. That one needs the open decision on F59 (matching at any depth), and is left for later.

## Alternatives that lose

- Only better queries: needed, but steps up, from a type to its impls, and from a path to a module stay scans.
- One `parent` for each item, as rustc: fewer rows, but it does not serve imports or `mod` lines, and a second parent would replace the first without a word.
- An index of Cozo: wrong rows and panics together with time travel.
- A map in Rust: fast, but a second state to keep right, without history.

## Steps

1. Failing tests: allocations at 20 and 80 generated files have a ratio near 1, for a lookup, a free function, a method and a struct with impls; also with many unrelated impls. Count allocations for each rule.
2. Better queries alone, measured. **If that is enough, stop here.**
3. `replace_crate.rs` assumes that the first key column is an ID of the crate. Each table names its owner column instead.
4. The tables, first tested on a history with deletions, since they are laid out almost as an index is.
5. The queries use them. Test databases are made again; the note on Cozo gets the trap above.
6. `file_mod.items` is decoded at every read, and no query seems to use it.

Guards: `syntax_edge_in` equals `syntax_edge` with the columns swapped, after storing, a rescan with deletions, removing a crate, export and import. Old and new queries give the same for every item of the fixtures.
Risks: queries for thousands of items may get slower with many lookups than with one scan (measure; keep the scan under its own name if so). A rescan compares these tables too.

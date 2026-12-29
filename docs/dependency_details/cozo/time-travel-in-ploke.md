# Time travel in ploke's Cozo tables

How `Validity` behaves in our tables, and the mistakes it invites. Checked on Cozo 0.7.6 on 2026-12-28 by running
[`cozo_time_travel.rs`](../../active/agents/2026-12-27_project-survey/tools/cozo_time_travel.rs).
Cozo's own description is in [`types/time-travel.md`](types/time-travel.md).

Every table that `ploke-transform` creates, and every embedding table, ends its key with `at: Validity`. Nothing is
overwritten: an update adds a row, and a deletion adds a `RETRACT` row. The old rows stay.

## Reading

| Written as | Gives |
|---|---|
| `*function{id, name @ 'NOW'}` | current rows |
| `*function{id, name}` | the whole history, **including deleted rows and old values** |
| `*function{id, at: 'NOW'}` | nothing, and no error: it compares `at` with the text `NOW` |

- Write `@ 'NOW'` on every table in a query unless you want history. Each table needs its own.
- `?[count(id)] := *t{id}` counts history rows, not items.
- The time after `@` must be a constant, not a variable from the query.
- `@` on a table without a `Validity` key is an error.

## Names and paths: pass them as parameters

**A `#` starts a comment, even inside quotes.** `name == "r#match"` or a file in the folder `c#` is a parse error, however well
the text is escaped. Use `name == $name` with `raw_query_params`. An item that is written `r#match` has the `r#` in its
stored name; `spellings` in `ploke-db/src/helpers.rs` finds it with and without.

## "Has no row": use a rule

**Never write `not *table{.. @ 'NOW'}`. Cozo panics** (`entered unreachable code`, `query/ra.rs`). Running it under `::explain`
is worse: every later query on that database panics too.

Leaving out `@ 'NOW'` avoids the panic but gives a wrong answer: a deleted row still counts as present.
That is how edited items lost their embeddings without anyone noticing (F43).

Give the current rows a name and negate that:

```text
embedded[id] := *vectors{node_id: id @ 'NOW'}
?[id] := *function{id @ 'NOW'}, not embedded[id]
```

`script_embedded_rule` in `ploke-db/src/multi_embedding/db_ext.rs` does this for embeddings.

## Writing

- `at` has no default in our tables. Pass `'ASSERT'` or `'RETRACT'`.
- To retract, `:put` a row with `at = 'RETRACT'`. The other columns still have to be given, so read them first,
  with `@ 'NOW'`.
- Retracting something that was never there succeeds, and leaves a row that queries without `@` will see.
- `:rm` needs the exact `at` and erases history. Deleting an item means retracting it, not `:rm`.
- One script has one timestamp, and at the same timestamp `ASSERT` wins. So retract then assert in one script works, but
  **assert then retract in one script leaves the row in place**. Use separate scripts for that.
- A later statement in the same script sees earlier writes at `'NOW'`.

## No indexes on these tables

**Do not create an index (`::index create`) on a table with time travel.** Cozo 0.7.6 picks the index by itself for queries
that do not mention it, and some of them then go wrong. Tried on `syntax_edge` on 2026-12-29, with an index by `target_id`:

- `?[p, k] := *syntax_edge{target_id: $id, source_id: p, relation_kind: k @ 'NOW'}` gave five rows with values from another table,
  where one row is right. There was no error.
- The same with `source_kind`, a column outside the key, panicked.

The result differs with the columns of the index and of the query, so a query that works proves nothing about the next.

## Vector indexes

A vector index holds rows of a table, not items, and knows nothing about time. Read in the source of Cozo 0.7.6, and tried, on
2026-12-29:

- A search gives the rows of replaced and deleted items too. Join each hit with its current row:
  `~t:idx{id, vector | ..}, *t{id, vector @ 'NOW'}`. What is dropped then has already taken one of the `k` places.
- `import_relations` does not touch the index. A row that is retracted by an import stays in it. `:put` adds the row, a `RETRACT` row
  too.
- `:rm` takes a row out of the index, and erases history. `while_deleted` in `ploke-db/src/multi_embedding/hnsw_ext.rs` uses
  both: it deletes the row and imports it again.
- `::hnsw create` indexes the whole history. `create_embedding_index` leaves out what is not current.

## Speed

A row is found quickly only by the first columns of its key. For `syntax_edge` that is `source_id`; a lookup by `target_id` reads
the whole table.
For the other direction there is a second table with the same rows and another key, written with the first: `type_use_by_root`,
`type_contains_by_child` and `type_relation_by_target`. The test `type_graph_queries::reach` compares each pair.

- Start from the items that are wanted, not from all items: `ABOVE_WANTED_RULES` and `FILE_CONTENTS_RULES` in
  `ploke-db/src/multi_embedding/db_ext.rs`.
- By default Cozo makes a copy of a rule for each place that uses it, and each copy reads the table again.
  `:disable_magic_rewrite true` (`READ_LINKS_ONCE`) computes each rule once. Then no rule may list more rows than are needed, since
  Cozo no longer narrows them.
- Bind an ID in the table itself: `found[id], *function{id, name @ 'NOW'}` looks each ID up.
  `found[n], *function{id, name @ 'NOW'}, id == n` reads the whole table for each one: 328 ms against 9 ms for 200 IDs.
- Compare other columns after the row is found: `*type_relation{source_id, relation_kind: kind @ 'NOW'}, kind == "Ordinary"`.
  With `relation_kind: "Ordinary"` in the row Cozo reads the whole table, since `target_id`, which is before it in the key, is
  not given. The same with a column outside the key, as in `*reference_type{type_id, is_mutable: true @ 'NOW'}`.
- The row of `file_mod` lists all items of the file. Joined to each item of the file, it is read again for each one, and the time
  grows with the square of the file: `ABOVE_FILES_RULES` reads it once.
- Measure in a release build. For these queries a debug build is six to seven times slower.

# Time travel in ploke's Cozo tables

How `Validity` behaves in our tables, and the mistakes it invites. Checked on Cozo 0.7.6 on 2026-12-28 by running
[`cozo_time_travel.rs`](../../active/agents/2026-12-27_project-survey/tools/cozo_time_travel.rs).
Cozo's own description is in [`types/time-travel.md`](types/time-travel.md).

Every table that `ploke-transform` creates, but for `crate_ids`, and every embedding table, ends its key with `at: Validity`. Nothing is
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
- `@` on a table without a `Validity` key is an error. `crate_ids` is one: it lists the IDs that each crate has now.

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
- **A script takes its time before it waits for its turn to write.** If another script writes in between, `@ 'NOW'` in the waiting one
  does not see that. A script that reads and then writes what follows from it, while others write, has to read `@ 'END'`, the newest
  row (`vector_index.rs`, seen on 2026-12-30).

## No indexes on these tables

**Do not create an index (`::index create`) on a table with time travel.** Cozo 0.7.6 picks the index by itself for queries
that do not mention it, and some of them then go wrong. Tried on `syntax_edge` on 2026-12-29, with an index by `target_id`:

- `?[p, k] := *syntax_edge{target_id: $id, source_id: p, relation_kind: k @ 'NOW'}` gave five rows with values from another table,
  where one row is right. There was no error.
- The same with `source_kind`, a column outside the key, panicked.

The result differs with the columns of the index and of the query, so a query that works proves nothing about the next.

## Speed

A row is found quickly only by the first columns of its key. For `syntax_edge` that is `source_id`; a lookup by `target_id` reads
the whole table. What is stored for the other direction:

| From | To | Read |
|---|---|---|
| an item | the module, impl or trait around it | `module_id` or `owner_id` in its own row (`outer_rules!`, `ABOVE_WANTED_RULES`) |
| the module of a file | the `mod` lines that lead to it | `file_mod.declared_by` |
| the path of a module | the module | `module_at`, with the `namespace` of the crate first |
| an item of the crate | who uses it in a type, and its impls (role `ImplSelf`, depth 0) | `type_user` |
| an item | the `use` lines and types of other packages that lead to it | `outside_user`, whose key starts with `crate_id`: join it with all of `crate_context` |
| such a type | who uses it | `type_user`, with the ID of the type as `target_id` |
| an item | the `use` lines for it in its package | `syntax_edge` with `ImportedBy`, from the item |

- A value inside the braces counts as a known column. `*syntax_edge{source_id: x, target_id, relation_kind: "Contains" @ 'NOW'}` knows
  the first and the third column, and for that gap reads the whole table. Write `relation_kind @ 'NOW'}, relation_kind == "Contains"`.

- Start from the items that are wanted, not from all items: `ABOVE_WANTED_RULES` and `FILE_CONTENTS_RULES` in
  `ploke-db/src/multi_embedding/db_ext.rs`.
- By default Cozo makes a copy of a rule for each place that uses it, and each copy reads the table again.
  `:disable_magic_rewrite true` (`COMPUTE_ONCE`) computes each rule once. Then no rule may list more rows than are needed, since
  Cozo no longer narrows them.
- Bind an ID in the table itself: `found[id], *function{id, name @ 'NOW'}` looks each ID up.
  `found[n], *function{id, name @ 'NOW'}, id == n` reads the whole table for each one: 328 ms against 9 ms for 200 IDs.
- Measure in a release build. For these queries a debug build is six to seven times slower.

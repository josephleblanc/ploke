# Links between packages in the tools: what the answers cost

2026-12-30, lane `reach` of [MERGE.md](MERGE.md). Release builds on a build machine, ploke's own workspace, a token counted
as 4 characters. To measure again: `cargo build --release -p ploke-tui --example link_answers` (its first lines say how).

## The tool `code_item_edges`

Its answer has a new part `links`: what the item uses of other packages, who uses it in all loaded packages, and for a
root module what its package depends on. Queries: `ploke-db/src/package_links.rs`.

| Item | Users / imports | Time, who uses it | Time, what it uses | Tokens of `links` | Whole answer, tokens | Whole answer, time |
|---|---:|---:|---:|---:|---:|---:|
| struct `Database` | 362 / 52 | 48 ms | 5.8 ms | 1,830 | 3,986 | 173 ms |
| struct `TrackingHash` | 41 / 32 | 11 ms | 0.8 ms | 920 | 1,435 | 87 ms |
| trait `Tool` | 11 / 24 | 9 ms | 6.3 ms | 519 | 2,299 | 75 ms |
| struct `TypeContextOptions` | 17 / 2 | 8 ms | 0.8 ms | 172 | 784 | 81 ms |
| fn `neighbors` | 0 / 4 | 5 ms | 0.7 ms | 142 | 730 | 45 ms |
| root module of `ploke-db` | 0 / 1 | 5 ms | 1.3 ms | 281 | 2,865 | 79 ms |

The time follows the number of users, on top of about 5 ms. Users and imports were counted before the last merges.

The whole answer took 600 to 740 ms before. 550 to 580 ms of that was `macro_calls::gaps_in`, which read everything about
all 4,063 macro calls that are not expanded, and then kept those of the item. It now picks the calls of the item first. On
300 items (60 each of modules, structs, enums, traits and functions) both versions gave equal lists; 94 were not empty. Mean
562 -> 32 ms. After the merge of macro calls in types, the lists of 420 items were equal again. It still looks at the owner of every such call, so this part grows with the workspace.

## Related items of other packages in a search

Ten keyword searches with the limits of the app: 15 results, 256 tokens for each part, 8,196 in all. Time is the best of 5.
All three were built from the merged code and searched the same workspace.

| | Own package only | Chosen | Also all that share a type |
|---|---:|---:|---:|
| Parts, mean | 57.6 | 57.8 | 57.9 |
| Tokens, mean | 7,914 | 7,960 | 7,944 |
| Time, mean | 88 ms | 91 ms | 86 ms |
| Parts that are new, in ten searches | | 46 | 177 |

The limit on related items is full before, so each new one takes the place of another.

- **Chosen:** what a result names in other packages, and if a result is itself a type or trait, who uses it there.
  "retrieval scope of a search" gets `RetrievalScope`, "transform error" gets `TransformError`, "embedding set of the active
  model" gets the parts of `ploke-rag` and `ploke-tui` that hold one.
- **Not chosen:** items of other packages that only share a type with a result. `ArcStr` and `ploke_error::Error` are used all
  over the workspace, and items that share such a type filled 42 places of one search. Lane `seams` had these too.

A search limited to one package gets nothing from others. Whether the new items help an agent more than those they replace
was judged by reading the lists, not measured with a model.

## What is stored for this

- Table `outside_user`: for each crate, from an item to the imports and types there that lead to it. 8,816 rows.
- `type_user` also has the users of types that lead to another package: 12,672 of its 92,911 rows.
- Column `import.module_id`.

Lanes `reach` and `seams` built the way back at the same time, in two forms. Compared on ploke's workspace, release build,
median of 5, two rounds:

| | `seams` | `reach` | Combined (kept) |
|---|---:|---:|---:|
| Tables | `outside_user`, `outside_source` | `outside_user` | `outside_user` |
| Has imports and gaps | no | yes | yes |
| Rows written, whole workspace | 1,155,899 | 1,155,875 | 1,155,875 |
| In memory | 251.1 MB | 251.7 MB | 252.0 MB |
| Saved file | 263.4 MB | 264.2 MB | 264.5 MB |
| Storing the workspace | 6.5–6.9 s | 6.3–6.4 s | 6.1–6.2 s |
| Storing `ploke-error`, new / unchanged | 267–328 / 45–50 ms | 275–290 / 46 ms | 276–318 / 43–48 ms |
| Storing `ploke-eval`, new / unchanged | 2.9 / 3.9 s | 2.7–2.8 / 3.7–3.8 s | 2.7 / 3.6–3.8 s |
| Users of `Database` in types | 67 ms | 69–70 ms | 65–68 ms |
| Related types of 15 items | 19–20 ms | 21–22 ms | 22–26 ms |

The search for related types is 2 to 5 ms faster in the form of `seams`; all else is within the noise, and part of the size is
`import.module_id`, which that form does not have. So the reasons are others. The form of `reach` had the item first in the key and belonged
to no crate. It lost its rows for a package that `/load crates` took from another database if its links were right already:
`an_imported_member_is_linked` shows it. With the crate first, the rows are replaced, removed and copied like all others of
the crate, and 50 lines of special code are gone. A lookup asks for the item in each crate, which costs about 1 ms with
this many crates. From `reach` come imports and gaps, and one table for the users of types.

## What the answers do not know

- Calls and paths in function bodies are not recorded. The tool says so for functions, constants and statics.
- Names behind a feature that is off have no link.
- Glob imports are counted, not listed.
- Associated items have no `used_by`.

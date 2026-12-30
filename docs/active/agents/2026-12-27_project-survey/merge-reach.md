# Links between packages in the tools: what the answers cost

2026-12-30, lane `reach` of [MERGE.md](MERGE.md). Release builds on a build machine, ploke's own workspace, a token counted
as 4 characters. To measure again: `cargo build --release -p ploke-tui --example link_answers` (its first lines say how).

## The tool `code_item_edges`

Its answer has a new part `links`: what the item uses of other packages, who uses it in all loaded packages, and for a
root module what its package depends on. Queries: `ploke-db/src/package_links.rs`.

| Item | Users / imports | Time, who uses it | Time, what it uses | Tokens of `links` | Whole answer, tokens | Whole answer, time |
|---|---:|---:|---:|---:|---:|---:|
| struct `Database` | 362 / 52 | 41 ms | 5.9 ms | 1,830 | 3,983 | 148 ms |
| struct `TrackingHash` | 41 / 32 | 10 ms | 0.7 ms | 920 | 1,435 | 81 ms |
| trait `Tool` | 11 / 24 | 8 ms | 5.8 ms | 519 | 2,299 | 67 ms |
| struct `TypeContextOptions` | 17 / 2 | 6 ms | 0.8 ms | 172 | 847 | 68 ms |
| fn `neighbors` | 0 / 4 | 4 ms | 0.6 ms | 142 | 730 | 36 ms |
| root module of `ploke-db` | 0 / 1 | 4 ms | 1.2 ms | 281 | 2,865 | 68 ms |

The time follows the number of users, on top of about 4 ms. Users and imports were counted before the last merges.

The whole answer took 600 to 740 ms before. 550 to 580 ms of that was `macro_calls::gaps_in`, which read everything about
all 4,063 macro calls that are not expanded, and then kept those of the item. It now picks the calls of the item first. On
300 items (60 each of modules, structs, enums, traits and functions) both versions gave equal lists; 94 were not empty. Mean
562 -> 32 ms. After the merge of macro calls in types, the lists of 420 items were equal again. It still looks at the owner of every such call, so this part grows with the workspace.

## Related items of other packages in a search

Ten keyword searches with the limits of the app: 15 results, 256 tokens for each part, 8,196 in all. Time is the best of 5.

| | Own package only | Also what a hit names in other packages (chosen) | Also all others that use the same |
|---|---:|---:|---:|
| Parts, mean | 58.4 | 57.8 | 58.5 |
| Tokens, mean | 7,665 | 7,690 | 7,941 |
| Time, mean | 88–90 ms | 88 ms | 90 ms |
| Related items that are new, in ten searches | | 22 | 169 |

The limit on related items is full before, so each new one takes the place of another.
The first two columns were measured again with `11683457a` merged: 57.9 -> 57.6 parts, 7,950 -> 7,932 tokens, 90 -> 89 ms,
20 new items in 7 searches.

- **Chosen:** 8 of the 10 searches get definitions that the results name: `RetrievalScope` for "retrieval scope of a search",
  `TransformError` for "transform error", `FileHash` and `FileData` for "read a file and check its hash". They replace items
  such as `Vec::Error` or `NodeType::keys`. The other two searches stay as they were.
- **Not chosen:** items that only share a type of another package. `ArcStr` and `ploke_error::Error` are used all over the workspace,
  and items that share such a type filled 42 places of one search.

A search limited to one package gets nothing from others. Whether the new items help an agent more than those they replace
was judged by reading the ten lists, not measured with a model.

## What is stored for this

- Table `outside_user`: from an item to the imports and types of other packages that lead to it. 8,785 rows.
- `type_user` also has the users of types that lead to another package: 12,507 of its 90,811 rows.
- Column `import.module_id`.

The numbers of rows are from before `11683457a`.

## What the answers do not know

- Calls and paths in function bodies are not recorded. The tool says so for functions, constants and statics.
- Names behind a feature that is off have no link.
- Glob imports are counted, not listed.
- Associated items have no `used_by`.

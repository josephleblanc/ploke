# Things to patch in Cozo someday

Asked for by the owner on 2026-12-30: a list to come back to, not planned work. Version: `cozo` 0.7.6 from crates.io, unpatched.
Each entry says what we do instead today. Add to it when Cozo gets in the way; say how it was found (read, measured).

## Vector index (HNSW)

| # | Problem | Seen in | What it costs us | Today |
|---|---|---|---|---|
| 1 | **Removing a vector cuts others off.** `hnsw_remove_vec` deletes its links and does not join its neighbors. Cozo's own remark there: "this still has some probability of disconnecting the graph" | `runtime/hnsw.rs:763-804`; measured in 16 of 18 runs | Unedited items missing from search after edits | Search compares with every current vector (`e32f16877`) |
| 2 | **The index knows no `Validity`.** It holds every row, old ones too, and a search takes no time. `@ 'NOW'` can only filter its hits. The maintainer: "This is not possible now" (cozo issue 92) | `hnsw_knn`; measured: after 20 edits of one file, 139 of 160 hits were old | Too few current hits | As 1 |
| 3 | **`filter` runs after the `ef` candidates are collected**, not while the graph is walked | `hnsw_knn`, end | Filtering out old rows inside the index does not help either | Not used |
| 4 | **More than 64 equal vectors become an island** and hide other items; a dropped link is never deleted. An item in such a group costs about 65 times the distances | measured, `vector-index-wren.md` | Slow building, lost items | Equal vectors are stored once |
| 5 | **About 5 to 25 times slower than a plain HNSW** (25 at 384 numbers, 5 to 6 at 4,096) for the same number of distances, since links and vectors are read and decoded from tables. A user reported nearly 5 minutes for 50,000 vectors of 48 numbers, Milvus under 10 s (cozo issue 128, no fix) | measured, 384 numbers | Building takes minutes; a search gains less than HNSW should | None |
| 9 | **Making an index blocks every query** in the in-memory store: `transact` takes one write lock on the whole store until it ends. An index cannot be copied over from a second database either: `import_relations` and `import_from_backup` refuse index tables | `storage/mem.rs`; measured, queries waited 11 to 47 s | The app would stand still for 2 to 5 minutes at 33,000 items | No index is needed while searches compare with every vector |

Joining the neighbors again (1), as Weaviate and pgvector do, is the one that would let the index hold only current vectors.

## Queries and tables

| # | Problem | Seen in | What it costs us | Today |
|---|---|---|---|---|
| 6 | **`not *table{.. @ 'NOW'}` panics** (`entered unreachable code`). Under `::explain`, every later query on that database panics too | `query/ra.rs`; `docs/dependency_details/cozo/time-travel-in-ploke.md` | A trap in each new query | Rule in `AGENTS.md`: name the current rows in a rule of their own first |
| 7 | **A normal index gives wrong rows and panics together with time travel** | `design-item-lookup.md` | No second key for a table | Tables of our own with the other key |
| 8 | **A lookup copies the whole table** if the known columns are not the first of the key, without a gap | `query/ra.rs:1509`; confirmed by `::explain` (`stored_mat_join`) and timing: a lookup after the vector search made 12 hits 7 to 29 times slower | Slow lookups on large tables | Keys and queries ordered for it |

Reports with the measurements: `2026-12-27_project-survey/vector-index-wren.md`, `design-item-lookup.md`.

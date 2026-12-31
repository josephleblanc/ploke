# Dependencies as full packages, and links between packages

2026-12-30, lane `deps`. Links between members of one workspace are built. Packages from outside are not stored in the graph. Their macros are read, and the measuring tools make records of their signatures ([design-package-records.md](design-package-records.md)).

## What is stored

Each package is parsed and stored alone, as before. IDs of items do not change. New tables:

| Table | One row for | Used for |
|---|---|---|
| `dependency` | a line of the manifest: name in code, kind, package, requirement, locked version, source, folder, optional, features | what depends on what |
| `crate_feature` | a feature of a crate: whether it was read with it, and whether the build of the workspace turns it on (null: not known) | the cause of a gap; what the build has and the graph does not |
| `exported_name` | a public name of a module of a library, with its item, or the outside path of a `pub use other::X` | finding an item from outside |
| `exported_more` | a glob of another package, or a macro call that is not expanded | names that may exist without a row |
| `outside_name` | a `use`, or a type in a signature, that leaves the package, with its full path | the question |
| `outside_link`, `outside_gap` | the answer: the item, or the cause | queries |
| `outside_user` | the way back: for each crate, from an item to the imports and types there that lead to it | who uses an item |

**How B finds a type of A.** The path starts with a name in B's `dependency` rows. That gives A, and A's `exported_name` is followed module by module. A `pub use` of a third package goes on through A's own dependencies. The link holds A's normal ID, so nothing is hashed again.

**When.** A stage after storing (`replace_crate/link.rs`). Storing B again links B again. If A's exports, dependencies or features change, all that depend on A are linked again, also through others. Otherwise only A is. After each change in the tests, the links equal those of a new database.

**Gaps keep a cause**: `NotStored`, `NotExported`, `MaybeFromFeature`, `MaybeFromMacro`, `MaybeFromGlob`, `StandardLibrary`, `Ambiguous`, `NoLibrary`, `InsideItem` (`Enum::Variant`), `OtherKind`, `Circle`.

## What others do

- **rustc** compiles each crate alone and writes metadata with the children of each public module, re-exports included. Another crate looks names up there. An item is a crate number and an index; the crate's own ID also covers its version and features. This design does the same with tables.
- **rust-analyzer** has a graph of crates and one name table for each, made when first asked for. Sources of libraries count as rarely changing, and it does not rename in them.

## Alternatives that lose

1. **Join by simple name in a query.** No new tables. It would find about 2,000 of ploke's 3,854 imports, and a name like `Error` or `Event` leads to several items. A wrong link looks like a right one.
2. **Resolve the whole workspace as one unit in the parser.** One pass and no stage after storing. But every rescan of one member then needs the parsed form of all others, 3 s for ploke instead of one package, and it cannot reach packages that are only in the database.
3. **Work the exports out in Cozo from the existing tables.** Nothing stored twice. But globs, shadowing and visibility would be written a second time as recursive queries, next to the parser's rules, and the two would drift apart.
4. **Follow the links at query time, from the first two groups of tables.** Saves the stage. But each query on types or callers would have to walk paths, and a gap would have no row to show.

## Measured

Release build, 4 cores.

Links, ploke's 30 crates. Before, all were 0.

| Names another member | All | Linked | Behind a feature that is off, perhaps | In `std` | Other |
|---|---:|---:|---:|---:|---:|
| `use` | 3,854 | 3,552 (92 %) | 301 | 0 | 1 |
| type in a signature | 5,603 | 4,714 | 328 | 561 | 0 |
| trait in a bound or `impl` | 123 | 86 | 4 | 33 | 0 |

Counted before the last merges. At `48983fb21`, which has the lanes `links` and `types`: 3,559 of 3,860 `use` lines, 4,785 types and 86 traits.

The third column means the package has some feature that is off; it is not proof that this one brings the name. The `std` column is for names like `Vec` in a module with a glob of a member. In 40 links drawn at random, none led to a wrong item.

Cost for the 30 crates, three runs each, middle value:

| | Before | After |
|---|---:|---:|
| Parse | 3.4 s | 3.3 s |
| Store | 2.8 s | 3.4 s (+19 %) |
| Rows | 646,612 | 671,017 (+4 %) |
| Memory | 444 MB | 452 MB (+2 %) |

A rescan of one member adds 9 ms of linking (at most 53), or 180 ms (at most 223) if its exports changed.

Packages from outside:

| | Packages | Text | Parse | Store | Rows | Memory in all |
|---|---:|---:|---:|---:|---:|---:|
| ploke, members | 30 | | 3.4 s | 3.4 s | 0.67 M | 450 MB |
| ploke, direct dependencies added | 103 | 44 MB | 9.1 s | 11.0 s | +1.40 M | 718 MB |
| ploke, all locked, without the new tables | 869 | 264 MB | 57.5 s | 38.4 s | 8.1 M | 2,478 MB |
| `tokio` 1.52.3 with all locked, without the new tables | 66 | 13 MB | 3.7 s | 1.8 s | 0.53 M | 246 MB |

Not on the machine, so not counted: 207 packages of ploke's lock file and 101 of tokio's. Of the direct ones, `fxhash` could not be read, and 10 are left out because another version was stored first (decision 1). With the direct ones stored, linked `use` of members go from 3,552 to 5,059 of 6,735, types in signatures from 4,714 to 7,435.


## Dependencies outside the workspace: proposal

- **Which:** direct dependencies first, libraries only, each locked version once. Indirect ones only when a `pub use` or a type leads there. All at once does not fit a machine with 8 GB next to other work, and most of it would never be asked for.
- **When:** on demand, when a query or link first reaches the package, then kept. A registry folder never changes, so it is never scanned again.
- **Read-only:** only members can be edited. The edit path must refuse an item whose crate is not a member, by type and not by a check that callers have to remember. Not built.
- **Coverage:** items, signatures and docs yes. Bodies as text ranges only, as now. No embeddings. Keyword search only when asked for, or results from libraries drown the user's own.
- **Build scripts and procedural macros** are read as text and never run. What they make is missing.

## Known limits

- Without the other members, only the default features of a package are known. Those of a member are the ones of `cargo build --workspace`, see `merge-users.md`.
- A changed `Cargo.lock` alone does not count as a change of a member, so `locked` can be old until a file of the member changes.
- A library whose name differs from its package (`md-5` is `md5`) is not found.
- Without a lock file, a dependency from a registry has no link, since the version is not known.
- Build dependencies are not in `dependency`; discovery drops them.
- Method calls and paths inside bodies are linked since 2026-12-30: in the row `body` of the item (`outside`, `in_members`), not in the tables of this page.

## Decisions for the owner

1. **Two versions of one package.** The namespace comes from the name alone, so both versions would have the same IDs. Proposal: for packages that are not members, put the version in the namespace. IDs of members stay. Without this only one version of a package can be stored. Of the packages of ploke's lock file that are on the machine, 118 are there in several versions.
2. **Features of members.** Proposal: read a member with the features that the other members ask for, as `cargo build --workspace` does. More items appear, and `cfg(not(feature))` items disappear. This touches the parked question of build targets, so nothing was changed. Built and pushed on 2026-12-30; the owner said yes the same day.
3. **Outside packages:** direct ones on demand, as proposed, or not at all for now?

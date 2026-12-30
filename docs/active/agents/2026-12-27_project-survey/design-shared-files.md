# A source file that is used in several places

2026-12-30, lane `shared`. The design, before the code. [What came out](#what-came-out) is at the end.

## The fault

`mod common;` in two test programs, `mod cli;` in the library and in the program, or two `mod` lines with one `#[path]`: rustc has a module of its own for each, with its own items.
ploke has one set of items for the file, and the file's own `mod` lines are followed from its first place only.

```rust
// lib.rs                                        // twice.rs
mod safe  { pub fn save() {}                     pub fn run() { super::save() }
            #[path = "twice.rs"] mod inner; }
mod risky { pub fn save() { delete_all() }
            #[path = "twice.rs"] mod inner; }
```

`run` is one function in ploke, and `super::save` leads to `safe::save`. That `risky::inner::run` reaches `delete_all` is not said anywhere. The same happens to `crate::`, to macros of the text above, and to
files that only the second place declares.

## How often, and what separate items cost

Counted by following the `mod` lines of each target. Nodes are items, modules and imports.

| | Packages with such files | Files, now / one for each place | Nodes | Types |
|---|---|---|---|---|
| 938 downloaded packages | 68 | 15,859 / 16,483 (+3.9%) | 589,334 / 616,702 (+4.6%) | +7.3% |
| ploke, 26 packages | 3 | +26 | `xtask` 2,228 / 3,731 (+67%), `ploke-tui` +30, `ploke-embed` +6 | `xtask` +75% |

- **Shared by tests and benches:** nearly all. The most is `tests/debug/gen.rs` of `syn` 2.0.100, in 23 programs: that package grows threefold, the largest growth of all. `tests/**/mod.rs` and the like: 63 files in 40 packages, 4,001 more nodes.
- **ploke has no shared `tests/common/mod.rs`** (`syn_parser` has one test program). Its case is `xtask`, whose program and library both declare the same 24 files.
- **Twice in one target:** 3 files in 2 packages (`wayland-backend`, `tower`).

## What others do

- **rustc** reads the file again for each `mod` line (`rustc_expand::module::parse_external_mod`), with the list of files around it to find a circle. A `DefId` is the path of definitions from the crate root. Each target is a crate of its own.
- **rust-analyzer** reads the text once (a file has one syntax tree and one `ItemTree`), and has a module for each place: `ModuleOrigin::File` holds the `declaration` and the `definition` (the file). An item is identified by the module around it and its place in the
  `ItemTree`. The way back, from a file to its modules, gives several (`file_to_module_defs`), and most features of the editor take the first.

Both: **an item belongs to a module, and a module to one `mod` line.**

## Way A (taken): a second reading, with the `mod` line in the ID

- A place is a `mod` line. One place **keeps** the IDs that the file has today. For each other place the file is read once more, and the ID of its root module is made with **the ID of the `mod` line as its parent**, where today there is no parent.
- Every other ID already holds the ID of the item around it, so all of them follow. No other ID code changes, and a kind of node that is added later cannot be forgotten.
- A copy that has `mod` lines gives them new IDs, so files below are copies too, as in rustc.
- **Which place keeps the IDs:** the first that is found by following the written `mod` lines, library first, then programs, then the other targets by path. `mod` lines that a macro makes come after. This is the order that gives a file its module path today.
- Macros are expanded in each copy with the macros of that place. `ExpandedForFirstMount` ("made by the macro of another place") is no longer needed for these.
- A `mod` line that leads back to a file around it is an error in Rust and stays without a copy.

## Way B: one set of items, and a table of places

As rust-analyzer: items keep one ID, and a row says `(item, module)`. No new ID and no second row for the text. It loses:

- Everything that leaves an item (calls, types, imports, users) depends on the place. Each of those tables would need the place at both ends, and each query a further join. One that forgets it gives the wrong answer of today, without a sign.
- Items that macros make differ by place, so they would need copies anyway.
- rust-analyzer can do it because the place is part of every ID in memory. Here an ID is one number, so the place belongs into it. That is way A.

## Way C: read once, then copy the finished graph under new IDs

Saves the second parse. It needs code that renames each ID in each kind of node and has to be kept complete, and it copies what the macros of the *first* place made. A second parse of 4% of the files is cheaper than that risk.

## A rescan

A scan reads the whole package and compares its rows with the stored ones, so only what differs is written.

| Edit | Written |
|---|---|
| A file starts to be used a second time | The copy's rows are added. The first place keeps its IDs, vectors and history |
| It is no longer used a second time | The copy's rows go |
| The place that kept the IDs goes, or a new one comes before it | The next in order takes the old IDs; its own go. Texts are the same, so vectors are not asked for again if one of the two is still there |
| The file itself changes | Both sets change |

The last but one is the price of leaving IDs of files with one place alone: an item can take over the ID of its twin. For the study of history that is a jump; the text is the same.

## What reads the graph

- **Editing and lookups** ask for file, module path and name, and refuse more than one hit. Copies in two programs have all three in common. They are one text, so for reading and editing the hits with the same place in the file count as one.
- **Search** can return the same text several times. Hits with the same place in a file are shown once.
- **Links and users** stay apart for each copy: that is the point.

## Two targets with the same root file

The first version of this text said that nothing can differ. That was wrong. Checked with rustc 1.101:

- **Another edition for one target:** with a module `foo` and a dependency `foo`, `::foo::run()` is the module in edition 2015 and the dependency in 2021. Both compile.
- **A library called like a crate of the standard library:** in the program, `core::mem::size_of` is that of the package's own library `core`; in the library, that of the standard library. Both compile.
- A `dev-dependency` with such a name does the same between a program and a test [A].
- No difference: `required-features` (only says whether the target is built), `proc-macro = true` (without it, `proc_macro::` does not compile), and `package_name::..` (does not compile in the library itself).

They still have one set of items. The target that is not read is listed with the ones that are left out (`SynParserError::SameRoot`), so it is told after each scan. Cargo warns about such a file too. In 938 packages: `ahash` in 3 versions, 2 benches each; none in ploke.

## What came out

Before is `86b450a5d`, after `c4d0d484c`. All stored rows compared, by text.

| | 938 downloaded packages | ploke, 27 packages |
|---|---|---|
| Packages with other rows | 68, the ones with such files | `xtask`, `ploke-tui`, `ploke-embed` |
| IDs of items, types or calls that are gone or differ | **0** | **0** |
| Files | 15,859 to 16,483 | 909 to 935 |
| Rows of all tables | 13.37 to 14.02 million (+4.9%) | 737,740 to 770,213 (+4.4%) |
| Functions and methods | +5.1% | +4.1% |

In the 68 packages, the rows that differ for old IDs are links: the `mod` line, the imports and the types of the second place now lead to its own items. For example, 69 types of the program of `xtask` led to items of the library.

Parse and store on one machine with 4 threads, best of 5, and the peak of memory:

| | Before | After |
|---|---|---|
| `xtask` (24 files twice) | 840 ms, 114 MB | 1,030 ms, 151 MB |
| `syn` 2.0.100 (one file in 23 programs) | 1,044 ms, 184 MB | 2,992 ms, 456 MB |
| `tokio` 1.47.1 | 507 ms, 111 MB | 532 ms, 111 MB |
| `anyhow` 1.0.100 (`tests/drop/mod.rs` in 4) | 82 ms, 37 MB | 85 ms, 38 MB |

**`syn` is the price of the usual case at its worst:** the tests of one package with a large helper file. It is read and stored once for each of 23 programs.

**Tests:** `syn_parser/tests/uuid_phase3_resolution/shared_files.rs` (modules, macros, IDs), `ploke-db/tests/unit/shared_files.rs` (the example above with real calls: who calls `delete_all` leads to `risky::inner::run` and not to `safe::inner::run`; the takeover of IDs leaves no row, link, user or vector of the old owner), `ploke-tui/tests/integration/shared_files.rs` (read, edit, find once; links for each target).

**The same text and the model:** in one run each text is asked for once, also for two modules of one file. If a second place appears *later*, its items are asked for again although their text has a vector. Changing that means changing how vectors are stored, which is parked.

**Open:**
- If a macro call in such a file makes *different* texts in two targets, a lookup by name is refused and says why, since file, module and name are the same. Search finds both. Before, only the text of the first target existed, with a note. It would need the target in the question. No downloaded package has this.
- Search takes its best hits first and puts equal texts together after that, so copies can push other results out.
- The list of users in the tools does not say in which target a user is. Two programs with the same file at the same path show the same name twice.
- A database from before has no copies, and a scan of an unchanged package does not add them. So the data format has to change. The fingerprint does not notice, since its package has no such file.

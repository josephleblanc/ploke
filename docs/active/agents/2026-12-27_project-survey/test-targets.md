# Indexing `tests/`, `examples/` and `benches/`

Design for task 9 in [RUN-2026-12-28.md](RUN-2026-12-28.md) (F68), 2026-12-28, and built the same day. The counts were measured.

## Why they are left out

Discovery already lists these files and their targets (`discovery/mod.rs`). `build_parse_inputs` and `selected_target_roots` then drop every target that is not a library or a program,
if the package has one of those. The commit that did this (`49257c860`) calls it "legacy parse mode". The owner calls it expediency, not design.

## What is there

| | 936 packages | ploke |
|---|---|---|
| Packages with at least one such target | 538 | 10 of 28 |
| Test, example and bench targets | 2,369 + 867 + 407 | 38 + 0 + 9 |
| Files in subfolders of these three folders | 1,873 | 168 |
| Targets that name their own library in a path | 3,365 of 3,643 | 39 of 47 |
| Most targets in one package | 169 (`tokio`) | |

In ploke the text of these files is 12% of the text in `src/`.

## What fits already

Each target has its own module tree over one shared graph, and since task 7 a tree starts at the target's root file and follows `mod` lines. A test program is one more root. IDs come from
the path inside the package, so they do not clash. A file that several targets declare, such as `tests/common/mod.rs`, is a module of its own for each (since 2026-12-30, [design](design-shared-files.md)).

## What has to change

1. **Choose all targets.** Remove the filter in both functions. The path of a root outside `src/` is made up today (`crate::test::name`); it must be `crate`, as rustc and the code in the file say.
   Lookups also compare the file, so two targets with an item `crate::main` stay apart.
2. **A test, example or bench that cannot be read is left out, and named.** The first version of this design returned an error. On 936 packages that refused 12 that are indexed today, among them `anyhow`, `bitflags`, `serde_json`
   and `syn`, all for valid Rust that ploke does not know: `#[rustversion::nightly]` on one of two functions of the same name, `impl !Trait`, a file left out of the published package. Now the target is listed in `skipped_targets` with the error, and the user gets a message, also after an edit. A file that no
   target uses, as in `tests/ui`, is only logged. A library or a program that cannot be read is an error, as before (question 3).
3. **Build a tree from the files it reaches, not from a copy of the whole package.** `merge_for_root` copies the graph of all files for each target. With 169 targets that is 169 copies. The walk needs only the
   module nodes, so it can run first, and the tree can be built from what it found.
4. **Link names that go through the library.** Nearly every test writes `use its_library::Item`. In that path, the first name is the library target of the same package. The library's tree is built first, and the path is
   continued in it from its root, for public names only. Without this, tests can be found and edited, but nothing says which items a test uses. The same step links programs to their library (task 6.5).

Steps 1 to 3 belong together. Step 4 is a separate commit. `resolve_types_of_trees` takes all trees of a package at once, and there is no other public way to resolve types, so no caller can forget the library.

What stays without a link: names whose items are written by a macro, as for 391 imports in `tokio` 1.52.3, and names from other packages, also from other members of the same workspace.

## Effects

- Search results will contain tests. Every item already has its file path, so a reader can tell. Leaving them out of a search by default would be a new option, and is not part of this.
- Indexing takes longer, by about the share of the text: more to parse, store and embed.
- Results of `ploke-eval` from before and after cannot be compared, since the agent sees more. Its protected paths are lists of files and do not change.

## Questions for the owner

1. Should a search show tests next to other code, or only when asked? This design shows them.
2. Dependencies of a package would bring their tests too, if ploke indexes dependencies one day. Should that be limited to the workspace?
3. Should a file in `src/` that does not parse and that no `mod` line reaches still make a package fail? rustc never reads it. Accepting it would loosen a check, so it is left as it is.
4. Is leaving out a broken test, with a message, right? This also covers a test with two items of one ID. For that case "an ID clash does make a package fail" was decided, and the code now does it only for libraries and programs. The other way is to refuse the package until the test is repaired. Then an agent that breaks a test cannot use the code graph at all, as is the case for the library today.
5. A file can start with a condition for all of it, such as `#![cfg(feature = "full")]`. rustc leaves such a file out if the condition is false. ploke does not look at it. In 936 packages 793 files have one, 633 of them in `tests/`, and many name a feature that is off by default. Following rustc would hide those tests from an agent.
   Should ploke follow rustc here, keep the file and mark it, or let the user choose the features to index with? The last is the full answer, for all code.
   The last two touch what the owner said on 2026-12-28 about several build targets resolved at query time: more complex, and mistakes could pass silently and be hard to catch in retrieval. **Decided by the owner on 2026-12-31:** calls leave such a file out, search keeps it. Built the same day.
6. `ploke-eval` stores a package and drops the list of targets that were left out (`runner/mod.rs`, `runner/replay.rs`). A run could then work with a graph that lacks a test, and nothing in its records would say so. It was not changed, since that crate needs the owner. Should a run record the list, or stop?
7. Should ploke read a file outside the package that `#[path]` names, as rustc does (F99)?

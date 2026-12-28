# Indexing `tests/`, `examples/` and `benches/`

Design for task 9 in [RUN.md](RUN.md) (F68), 2026-12-28. Not built yet. File names and line references were read in the code; the counts were measured.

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
the path inside the package, so they do not clash. A file that several targets declare, such as `tests/common/mod.rs`, is stored once, and has one link from each `mod` line.

## What has to change

1. **Choose all targets.** Remove the filter in both functions. The path of a root outside `src/` is made up today (`crate::test::name`); it must be `crate`, as rustc and the code in the file say.
   Lookups also compare the file, so two targets with an item `crate::main` stay apart.
2. **In these three folders, a file that does not parse matters only if a target reaches it.** 33 of the 936 packages have a folder such as `tests/ui` with files that are wrong on purpose. The error must be kept with
   its path, and returned when a `mod` line leads there; otherwise it is logged. For `src/` nothing changes: a file there that does not parse makes the package fail, reached or not (question 3).
3. **Build a tree from the files it reaches, not from a copy of the whole package.** `merge_for_root` copies the graph of all files for each target. With 169 targets that is 169 copies. The walk needs only the
   module nodes, so it can run first, and the tree can be built from what it found.
4. **Link names that go through the library.** Nearly every test writes `use its_library::Item`. In that path, the first name is the library target of the same package. The library's tree is built first, and the path is
   continued in it from its root, for public names only. Without this, tests can be found and edited, but nothing says which items a test uses. The same step links programs to their library (task 6.5).

Steps 1 to 3 belong together. Step 4 is a separate commit.

## Effects

- Search results will contain tests. Every item already has its file path, so a reader can tell. Leaving them out of a search by default would be a new option, and is not part of this.
- Indexing takes longer, by about the share of the text: more to parse, store and embed.
- Results of `ploke-eval` from before and after cannot be compared, since the agent sees more. Its protected paths are lists of files and do not change.

## Questions for the owner

1. Should a search show tests next to other code, or only when asked? This design shows them.
2. Dependencies of a package would bring their tests too, if ploke indexes dependencies one day. Should that be limited to the workspace?
3. Should a file in `src/` that does not parse and that no `mod` line reaches still make a package fail? rustc never reads it. Accepting it would loosen a check, so it is left as it is.

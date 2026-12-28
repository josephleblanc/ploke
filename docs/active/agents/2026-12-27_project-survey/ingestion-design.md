# Proposal: ingest each target the way rustc does

**Not the plan of record (2026-12-28).** The owner chose to keep the current parsing pipeline and fix faults inside it; see
[decisions.md](decisions.md). Kept for its evidence and rejected options.

**For the owner to accept or change, 2026-12-27. Nothing here is built.** Evidence is in
[compilation-model.md](compilation-model.md); past attempts are in [design-history.md](design-history.md).

## In short

Today ploke parses every `.rs` file it finds, guesses the configuration, and removes files that nothing
links to. The proposal turns that around, as rustc does it:

1. **Ask Cargo** which targets, features and platform values apply.
2. **Start at each target's root file.** Drop inactive items, expand local macros and load `mod` files, in one loop.
3. **Build items and link names** from the result.
4. **Fail with a cause** if step 1 or 2 cannot be trusted.

Files that no target reaches are never parsed, so nothing has to be pruned afterwards.

## Decisions

### 1. Each target is its own crate in the graph

This follows rustc, and needs no new shape in the graph. A workspace is already stored as several crates.
A package's binary becomes one more, with a dependency on its library.

- There is no tree with two roots. `crate::` keeps one meaning in each crate.
- Library items keep their current namespace. A binary's namespace adds its target name.
- `use my_lib::X` in a binary links to the library's item. The same step can link workspace crates to each other.
- **Cost:** a file mounted by both targets appears twice, as it does in rustc. That was 1 of the 20 packages studied
  (`xtask`, 24 files). Search should merge results that have the same file and span.
- **First:** libraries and binaries. Tests, examples and benches are the same mechanism and can follow.

### 2. The configuration comes from Cargo, not from a guess

| Needed | Source | Runs the repository's code? |
|---|---|---|
| Targets, features | `cargo metadata` (1.4 s for ploke) | no |
| Platform values | `rustc --print cfg` (0.03 s) | no |
| `cfg`s set by a build script | `cargo check --message-format=json` | **yes** |

This also fixes F28. Today, on Linux, ploke drops a `cfg(unix)` function and keeps the `cfg(not(unix))` one (tested).

Build scripts cannot be ignored. Of 881 published crates, 43 have one that sets a `cfg`. Without those values,
27 crates get the wrong items and 377 files are lost: `rustix` keeps 74 of 141, `winit` 13 of 76.

It can be detected without running anything: the package has a build script, and its source uses a `cfg` name that
neither Cargo nor rustc defines. That rule flags 85 of the 881 crates, including all 43. **For a flagged package,
use Cargo's output, and fail if there is none.** Only packages being ingested count, not their dependencies.

Two limits. `cargo metadata` needs the dependencies' manifests, so they must be downloaded or cached. It also merges features
across the whole workspace, including those used only by tests, so it can enable more than one plain build would.

**Test code (ADR-021) stays.** An item is kept if it is active with `test` off or on. Where both define the same name, the
non-test item wins and the other is reported. `cfg(not(test))` appears in 13 of the 936 crates.

### 3. One loop finds the items

For each target, in source order: evaluate `cfg` and `cfg_attr`, expand calls to local `macro_rules!`, load the
file for each `mod`, and repeat until nothing new appears. In the experiment this found 98.9% of rustc's files,
or 99.9% with `cfg_if!` and `include!`, and no file that rustc had not compiled.

- The existing visitors stay. They receive files that are already configured and expanded.
- `ploke-mbe` does the macro matching, as the March notes proposed.
- **Withdrawn: one thread per target.** `syn` trees cannot move between threads, but plain data can. See question 0 in
  [decisions.md](decisions.md) for a version that keeps parallel parsing.

### 4. An item knows whether you can edit it

```text
Origin = Source   { file, span }          written in place, or passed through a wrapper such as cfg_rt!
       | Expanded { call, definition }    built by a macro: linked and searchable, not editable
```

A semantic edit accepts only `Source`. For an expanded item, the tool names the macro and the call to edit instead.

### 5. IDs stop depending on position

In one configured target, module path, kind and name already identify most items, so expanded items need nothing extra.
Impl blocks, `const _` and repeated `macro_rules!` names are the exceptions.

Impl IDs contain the byte span today (F51). Adding one comment above an impl changes its ID and those of its methods (tested).
Replace the span with the impl's header, plus a counter for identical headers. This does change every impl's ID once.

### 6. Names are resolved by repeating until stable

Build one table of names for each module. Apply every `use`, then repeat until nothing changes. Explicit names hide glob
names. That covers chains of re-exports, which fail today when a glob is involved, and replaces following each import
separately. Names from crates outside the batch are recorded as external. They are not failures.

### 7. `extern` blocks

Their functions and statics become items of the enclosing module, marked with their ABI.

### 8. What fails, and what is reported

| Case | Result |
|---|---|
| A build script's `cfg`s are needed and missing | Fail: names the package and `cfg` |
| An unexpanded macro may contain a `mod` | Fail: names the macro and call. 34 of 881 crates, 13 with `include!` |
| `mod x;` is active and has no file | Fail |
| Another item-level macro is not expanded (from another crate, or procedural) | Reported: module, call, macro, reason |
| A local import or type does not resolve | Reported, with cause |

The reports are facts about a call or a name in the source. They are never stand-in items. A lookup that finds nothing can then say
"not found, and 2 macros in this module were not expanded".

The mod check is a text scan. It misses a `mod` inside a function body.

## What this removes

Directory scanning, module paths guessed from file locations (ADR-005), pruning, staged collisions (ADR-025, which expected this),
`#[path]` repair after the fact, the hand-written `cfg` evaluator, and the union graph with masks (`PLOKE_COMPILATION_UNION`),
which cannot show inactive items because parsing has already dropped them. The `CompilationUnitKey` type stays.

## Steps

Each step ends with a comparison against rustc on fixed crates: `serde`, `serde_core`, `tokio`, `hyper`, `reqwest`, `rustix`,
`syn`, `libc` and ploke's own. Files must match exactly. Items are compared by name.

| Step | Gives | Passes when |
|---|---|---|
| 1. Configuration from Cargo | F28 | Active `cfg`s equal rustc's |
| 2. Walk from each target's root | F25, F27 | No extra files; every missing file is explained by a macro |
| 3. Expand local macros, record origins | most of F34 | Files match, or the crate fails with a cause |
| 4. Name tables, re-exports, binary to library | F30, part of F39 | Local imports resolve or are reported |
| 5. `extern` blocks, `include!`, macros read from dependencies' source | F29 | The remaining gaps are listed |

Step 2 changes what is stored for almost every crate, so it is the point to regenerate fixtures and re-index.
Steps 3 to 5 change it again.

## Rejected here

- **Every `cfg` branch in one graph:** linking needs one answer per path, and rustc can check only one configuration at a time.
- **Two roots in one module tree:** the current union mode does this and fails on 10 of 21 packages.
- **Expanding macros inside the visitor:** a macro can add files, and those files can define macros.
- **rustc's expanded output as the input:** it loses the source positions that edits need. It is good as a check.
- **rust-analyzer as a library:** not evaluated beyond the March notes, which judged its token and database layers too much to bring in.

## Later, and not blocked by this

A second configuration would be a second run. Linking took 0.02 to 3.7 s in the 13 crates timed, and parsing another 0.05 to 0.5 s.
Storage was not measured.

## Needs the owner

1. May ploke run `cargo check`, and so the repository's build scripts, in order to index it? Recommended: yes, only for flagged packages.
   rust-analyzer does so by default. Without it, about 10% of crates would be refused.
2. Is one configuration, Cargo's default, enough for the TUI at first? Recommended: yes.
3. Reject a crate when an unexpanded macro may hide a module, in the TUI as well as in evals? Recommended: yes.

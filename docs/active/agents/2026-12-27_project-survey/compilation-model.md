# Targets, cfg and macros are one problem

Written 2026-12-27 after the owner questioned the first three decisions in
[priorities.md](priorities.md). It replaces those options. No design is chosen here.

## What rustc does

- Each Cargo target is its own crate. A binary uses its package's library as an external crate.
  A file named by `mod` in both is compiled twice, as two sets of items.
- For one crate and one configuration, rustc removes inactive `cfg` items, expands macros and
  loads `mod` files **together**, repeating until nothing changes. Each step can produce work for
  the others: a macro can emit `mod x;`, and that file can define more macros.
- Paths, imports and types are resolved against that one configuration, never several at once.

So targets, `cfg` and macros all decide the same thing: which items exist before linking starts.
ploke already has a name for that unit: `CompilationUnitKey` (target, triple, profile, features).

## What ploke has tried for cfg

| When | Approach | State now |
|---|---|---|
| Spring 2025 | Keep every branch; put the `cfg` text in the item ID (`syn_parser` ADR-002, accepted). ADR-001 planned to evaluate conditions after a database query | IDs still include it. Storing and evaluating conditions was never built |
| July 2025 | Evaluate `cfg` while parsing and drop inactive items (`3ebb4859b`), but always keep `cfg(test)` (ADR-021) | The default. The code calls itself work in progress |
| March 2026 | Compilation units: store one union graph, plus a mask of active nodes and edges per unit (`746c2dab7`) | Only the TUI uses it, behind `PLOKE_COMPILATION_UNION=1` |
| March 2026 | ADR-025: one definition per path. It puts a graph of all `cfg` branches out of scope, as needing richer keys | Accepted |

The last two do not fit with the second. Parsing drops inactive items **before** the union graph is
built, so a mask can never bring them back. In `fixture_cfg_cu`, `only_when_foo` never reaches the
graph, even for the unit with `foo` enabled. The mask test passes because it computes its expected
counts with the same code.

## Why "keep every branch, labelled" is not simple

- **Linking needs one answer per path.** `path_index` maps a path to one definition. With all branches
  present, `use sys::File` may have several targets, each valid under a different condition.
- **Masking after linking is too late.** A mask can hide an edge. It cannot create the edge that the
  other configuration would have had. Links have to be made per configuration, or carry conditions.
- **Conditional links need logic, not labels.** A link is valid only if the conditions on the import, the
  target and all their parent modules can hold together. Features imply other features, and target
  values exclude each other. Glob imports and types multiply the cases.
- **Correctness is hard to check.** rustc can confirm one configuration at a time, not all of them.

How often it matters, in 398 published crates that rustc compiled on this machine:

| Measure | Result |
|---|---:|
| Items with a `cfg` | 10,705 of 136,900 (8%) |
| Names defined more than once in a module under different conditions | 686 of 118,518 (0.6%), in 162 crates |
| Distinct conditions per crate | median 3, 90th percentile 14, maximum 55 |

The conflicts are few but spread over 41% of crates, and they sit at platform and feature boundaries that
other code imports from. Checking every combination is not possible for the larger crates.
Not measured: the cost of linking per configuration.

## How far macros spread

ploke's files compared with the files rustc compiled, same 398 crates:

| | Files |
|---|---:|
| Compiled by rustc | 4,730 |
| Also in ploke's graph | 4,003 (85%) |
| Missing because a macro call hides the `mod` | 281, in 21 crates |
| Missing because of `cfg` | 214, in 53 crates |
| Cause unclear or other | 232 |

The `cfg` row is partly a difference in features: rustc used the features ploke's own build enables.
A missing file takes its items, its imports and its child modules with it.

| Crate | Files kept | Effect |
|---|---:|---|
| `serde_core` 1.0.228 | 3 of 18 | **0 functions, 0 impls, 0 traits**, and no error. rustc's expanded source has 624 impls and 23 traits. `Serialize` and `Deserialize` do not exist in the graph |
| `serde` 1.0.228 | 2 of 5 | Its `pub use` of `serde_core` is inside `crate_root!`, so the re-export is lost too |
| `reqwest` 0.12.15 | 4 of 26 | Almost the whole library is inside `if_hyper! { .. }` |
| `tokio` 1.52.3 | 45 of 286 | `cfg_rt!`, `cfg_net!` and similar wrappers |
| `hyper` 1.7.0 | 29 of 46 | `cfg_feature!` (KL-007) |

**Import errors do not reveal this.** Those crates report few or no failed imports, because the
files containing the imports are missing. A counted "not modelled" record, as first proposed,
would describe `serde_core` as a crate with one unexpanded macro. That is true and useless.

Two kinds of macro behave differently:
- **Wrappers** such as `if_hyper!`, `cfg_rt!` and `cfg_if!` pass items through, usually adding a `cfg`.
- **Generators** such as serde's `primitive_impl!` or `crate_root!` build items from a definition,
  often in another file.

`crates/ingest/ploke-mbe` (March 2026) parses `macro_rules!` definitions but does not expand them, and
no crate uses it. The adaptation notes from that month already propose the fixed-point loop
above, and failing on what cannot be expanded. Procedural macros, `include!` and build scripts
are outside that plan.

`extern` blocks are simpler: 17 of the 398 crates have one at item level, and the syntax is visible to
`syn`. But in `-sys` crates they are the whole API, some are made by macros, and imports of them cannot
resolve. `libc` could not be measured: the audit did not finish on it.

## Library and binary

In 20 packages with both (3 from ploke), 15 binaries import the library by name. Only `xtask` shares
files, 24 of them, all mounted at the same path. Union mode fails on 10 of 21 packages, because both roots are
stored at the path `crate`. `ploke-eval` did not finish in time.

Following rustc does mean one module tree per target while linking, because `crate::` means
something different in each. It need not mean two copies in the graph: IDs come from the file, module path and item, so
a shared file gives the same nodes. What the graph needs is a root per target, and a link from the binary to its
library, which is the same link needed between any two crates.

## Re-exports and public paths

These are two features:
- **Re-export linking** is part of resolving names. `pub use b::*` at the root followed by `use crate::G`
  fails today (reproduced). 2,837 of 47,227 local imports fail for reasons other than macros, `cfg` or
  missing files. Re-exports explain some of them; the share is not measured. serde needs it as well.
- **Shortest public path** is a query on top, for telling a model what to import. Nothing outside tests calls it.

## Experiment: finding files the way rustc does

Question: if ploke removes inactive items, expands macros and loads files in one loop, how many of the files
rustc compiled does it find? Measured on 881 published crates (11,877 files), using the features, custom
`cfg`s and file lists from real builds on this machine.

| Expanded | Files found | Crates complete |
|---|---:|---:|
| Nothing | 10,735 (90.4%) | 814 |
| Wrappers only | 11,653 (98.1%) | 831 |
| All local `macro_rules!` | 11,750 (98.9%) | 844 |
| All local, plus `cfg_if!` | 11,801 (99.4%) | 862 |
| Same, plus `include!` | 11,867 (99.9%) | 874 |

No run included a file that rustc had not compiled. The totals were recomputed from the raw results.

- **Named crates:** with local macros expanded, `serde`, `serde_core`, `reqwest`, `tokio`, `hyper` and `libc` are all complete.
  Wrappers alone recover nothing in `serde`, `serde_core` or `libc`.
- **Items, checked for `serde_core` only:** all 23 traits, 600 impls and 1,682 methods match rustc by name. The
  24 derived impls are not produced.
- **Features matter as much as macros.** On ploke's 398 crates, today's parser finds 4,003 files. The loop with real features and no
  expansion finds 4,313, and with everything local 4,715 of 4,724. With default features it finds 4,234. That last
  row is a different configuration from the one rustc built, so it is not a failure rate. It does show that the
  right configuration has to come from Cargo, not from a guess.
- **Failing on what cannot be expanded is affordable.** Rejecting a crate when an unexpanded macro may hide a module
  would reject 34 of 881 crates (3.9%), or 13 with `include!`. With no expansion it would reject 325. This is an
  estimate from a text scan. It would miss a `mod` inside a function body (`getrandom`) and a file `syn` cannot parse
  (`signal-hook-registry`).
- **Cost:** about 10 ms for a typical crate, about 0.1 s at the 90th percentile, a few seconds at worst.
  The prototype re-parses everything on each pass.

What is still not expanded: macros from other crates (1,849 calls in 121 crates), procedural macros (327 calls), and
macros inside function bodies, which were not counted. The matcher has no hygiene and accepts slightly more than rustc.

What it would change in `syn_parser` (from reading, not tried):
- Finding files must come first, in source order and per target. A file must be visited on the thread that parsed it, so whether that can stay parallel is discussed in [decisions.md](decisions.md).
- Files that no target reaches would never be parsed, so pruning after the fact mostly goes away.
- IDs need the macro call site and a position within the expansion. Impl IDs use the byte span today.
- A generated item needs two locations, the call and the definition, and must not be editable as ordinary source.

Code: local branch `nomon/mbe-experiment`, commit `e5802871d`. It is a measurement, not a design.

## Direction this suggests

Make one compilation unit correct first: configure, expand and load files in a loop, then link. Use
rustc's own file list and expanded source as the check. Treat other configurations as further units, or
as unlinked text for search, only after that works.

Open questions, in the order they should be answered:
1. How many of the missing files does expanding wrappers and local `macro_rules!` recover? **Nearly all; see above.**
2. What does linking one more configuration cost, in time and rows, and how much of it is shared?
3. What should ingestion do when a macro that may hide modules cannot be expanded?
   Failing is safest, and would reject about 4% of crates. Whether the TUI should also reject is a question for the owner.
4. Could rustc or rust-analyzer provide the expansion, and at what cost in setup and source locations?

Tools: `tools/reach_audit.rs`, `tools/targets_audit.rs`.

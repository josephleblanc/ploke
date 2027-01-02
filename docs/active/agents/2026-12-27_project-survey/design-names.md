# Which code is there, and what a name means

2026-12-31. Covers **A1** (read all files and modules of our packages, with the settings of the build) and **A2** (follow names and imports, also into other packages).
**Built:** both. This page states their rule in one place and compares it with rustc. **Not built:** steps 4 and 7 of section 8, and parts of step 5. Section 7 lists 14 places where ploke did or does something else than rustc. Ten of them gave a wrong "clear" and are repaired: rows 1 to 7, 10 and 11, and row 14 since 2027-01-01. Rows 8 and 9 are open and give none today, but only by luck. **Row 12 still can**, if the build has other settings than the ones that ploke assumes; the program `feature_that_only_another_member_asks_for` is the one that is known, for another command of Cargo. Row 13 is refused.

**How far to trust this page.** The programs of rows 1 to 11 and 14 in section 7 are in `tests/rustc_reach/fool.txt`. rustc 1.101.0 ran each one, and each opens the door. `check-reach` judged each one too, so what the table says of ploke was seen, not only read. Rows 12 and 13 were read in the code.

Words: a **door** is a function on the forbidden list. A **glob** is `use b::*`. A **namespace** is one of three separate sets of names: types (also modules, traits, packages), values (functions, consts, constructors), macros. A **constructor** is the function that `struct Lamp(u8);` makes, so that one can write `Lamp(1)`. A **prelude** is a set of names that is there without a `use`.

## 1. The question

```rust
mod a { pub struct Lamp(u8); }                       // the field is private
mod b { pub fn Lamp(_: u8) { crate::door() } }
use a::Lamp;
use b::*;
fn start() { Lamp(1); }
```

A named import goes before a glob. So a reader takes `a::Lamp`, a harmless constructor. rustc does not: the constructor of `Lamp` is as private as its field, so `use a::Lamp` brings only the *type*. The value `Lamp` comes from the glob, and `start` opens the door.

Two questions are in this: **which code is in the program** (A1), and **which item a name means** (A2). Everything later stands on them: signatures, traits, types, calls. A mistake is a **wrong "clear"** when ploke is *certain* about a harmless item and rustc takes another. A name that stays open cannot cause one, as long as the check sees that it is open.

## 2. How Rust defines it

**The code:**
- [Modules](https://doc.rust-lang.org/reference/items/modules.html#module-source-filenames): where the file of `mod x;` is, and `#[path]`.
- [`cfg`](https://doc.rust-lang.org/reference/conditional-compilation.html#the-cfg-attribute): what is false is not there. The [options that are set](https://doc.rust-lang.org/reference/conditional-compilation.html#set-configuration-options) come from the target, the profile, the crate type, Cargo's features, build scripts and flags.
- Cargo: [features are joined](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification) over all who use a package. [Targets](https://doc.rust-lang.org/cargo/reference/cargo-targets.html#tests) are separate programs from one folder.

**The names:**
- [Name resolution](https://doc.rust-lang.org/reference/names/name-resolution.html#imports): imports, globs and what goes before what; [ambiguities](https://doc.rust-lang.org/reference/names/name-resolution.html#ambiguities) are errors. The idea is from [RFC 1560](https://rust-lang.github.io/rfcs/1560-name-resolution.html).
- [Namespaces](https://doc.rust-lang.org/reference/names/namespaces.html#namespaces), [scopes of items](https://doc.rust-lang.org/reference/names/scopes.html#item-scopes), [preludes](https://doc.rust-lang.org/reference/names/preludes.html#extern-prelude) with [`no_implicit_prelude`](https://doc.rust-lang.org/reference/names/preludes.html#the-no_implicit_prelude-attribute), [starts of paths](https://doc.rust-lang.org/reference/paths.html#path-qualifiers) with the difference of edition 2015, and [hygiene](https://doc.rust-lang.org/reference/macros-by-example.html#hygiene).
- The dev guide on [scopes and ribs](https://rustc-dev-guide.rust-lang.org/name-resolution.html#scopes-and-ribs). A **rib** is one layer of names inside of a function: a block, the parameters, a macro.
- **A constructor's own visibility** is best read in the source: `build_reduced_graph_for_item`, next section.

## 3. How rustc and rust-analyzer do it

**rustc**, `compiler/rustc_resolve/src/`, unless another folder is named:

| Question | Where | What it does |
|---|---|---|
| Files | `rustc_expand/src/module.rs`: `parse_external_mod`, `mod_file_path` | Finds the file of `mod x;`, also outside of the package. Code with a false `cfg` is cut away before |
| Settings | `rustc_session/src/config/cfg.rs`: `default_configuration` | One set of options for each run of rustc, among them `debug_assertions`, `panic`, `proc_macro` |
| What an item names | `build_reduced_graph.rs`: `build_reduced_graph_for_item`, `brg_visit_variant` | Struct: a type. A second name, in the values, only for `Lamp(..)` and `Lamp;`, with the *lowest* visibility of struct and fields; `#[non_exhaustive]` lowers it to the own crate |
| Imports | `imports.rs`: `resolve_imports` | Rounds. Each import is tried alone for each namespace, the results are entered together, until a round brings no progress |
| When a glob may answer | `ident.rs`: `single_import_can_define_name`, `resolve_ident_in_module_globs_unadjusted` | "Undetermined" as long as an import or a macro could still bring the name |
| Order of scopes | `ident.rs`: `visit_scopes` | See below |
| Two answers | `ident.rs`: `maybe_push_ambiguity` | An error, never a silent choice |

The order in `visit_scopes` for **types**: the module (own names and named imports, then globs), outwards through blocks; then names of packages; then the prelude of `std`; then built-in types (`u8`). For **values**: modules, then the prelude. Local variables and parameters stand before that, in ribs. For **macros**: textual `macro_rules`, modules, `#[macro_use]`, prelude, built-in.

**rust-analyzer**, `crates/hir-def/src/nameres/`:
- `collector.rs`, `DefCollector::resolution_loop`: imports until nothing changes, then macros, then again. It gives up after 8,192 rounds ("name resolution is stuck").
- `PartialResolvedImport::Indeterminate`: found in part, perhaps more later, so asked again.
- A name has three places, `PerNs { types, values, macros }`, each with its own visibility. For a struct, `ModCollector::collect` works out `value_ns_ctor_vis` separately: absent, or one visibility, or the lowest of several. So it has rustc's rule for the first program.
- `path_resolution.rs`, `resolve_name_in_module`: own scope or built-in types, then packages, then `macro_use`, then prelude.
- Settings: it asks `rustc --print cfg` (`crates/project-model/src/toolchain_info/rustc_cfg.rs`).

Both have one shape: **one table for each module and namespace, one order of scopes, one loop.** In both a constructor is a name with its own visibility.

## 4. The rule for ploke

This is the rule as it should be. The code follows it except for the rows of section 7.

### Which code

1. **An item exists in a build, not in general.** A build is: target system, profile, features, crate type, flags, what the build script said, and normal or with tests.
2. **Files follow `mod` lines** from each target's first file, as in rustc. A file that no line reaches is not code. A line without a file is listed.
3. **What is off in every build is not there** for names, impls and calls; it stays for search ([design-what-counts](/docs/active/agents/2026-12-27_project-survey/design-what-counts.md)).
4. **What cannot be decided is a doubt, and not a no.** That is what only a build script sets, if its result is not in `target/`, or if Cargo would run the script again, or if it belongs to other features. Whether Cargo runs it again is read from the rule that Cargo saved with the result (`LocalFingerprint` of `src/compiler/fingerprint/mod.rs`, cargo 1.101.0), not from the texts beside it: the script is stale when a file that it reads is newer than what it made (the build of the script, what it named with `rerun-if-changed`, and, when it named nothing, the newest file of its package), when a variable that it reads has another value (`env-dep` of its dep-info, `rerun-if-env-changed`: Cargo keeps the value of that run), when the version of its manifest is not the one in `Cargo.lock`, or when the script of a package with `links` that it needs runs again or ran later. When that record cannot be read, the result counts as missing, not as fresh. Repaired on 1 Jan (cases 33 to 35 of the third review): before, the result counted as fresh when it was newer than the script and the files it had named. The same holds for *what Cargo builds the script with* (case 38): Cargo gives every unit a folder named by a hash of what it is built from (`compute_metadata` of `src/compiler/build_runner/compilation_files.rs`), so a script whose build dependencies, their features, versions or folders, the flags of rustc or the toolchain are other ones now runs again, even when its record is fresh by itself. The records are compared with what the manifest, `Cargo.lock` and the settings ask for now: the features each dependency was built with against what the lines ask for (both ways), the version of a `path` dependency against `Cargo.lock` and the version of a unit of the registry against it too, the folder of a `path` dependency against the first source file that rustc listed for its unit, the package under `[patch]` against the source in `Cargo.lock`, a dependency added or taken away. This is asked for every unit that a script needs, as far as the units go: what a build dependency asks for in its own dependencies (another feature, folder, version, a dependency added) is in the unit of the build of the script too (2 Jan, on the review of the repair). The flags of rustc are read as `extra_args` of `src/core/compiler/build_context/target_info.rs` gives them: those of the target for the run of a script, those of the host for its build, with `[target.*] rustflags`, `CARGO_BUILD_RUSTFLAGS`, the string form and the join of several files; a build with `--target` on the command line leaves the flags of the host open. The toolchain is read in the order of rustup: `RUSTUP_TOOLCHAIN`, a directory override, the nearest `rust-toolchain`, the default. A result is stepped over only when Cargo would make another folder for its unit: one that is only out of date keeps its answer, and the newest unit that Cargo would build is taken. The doubt is on everything that the setting decides: items, fields, impls, modules, macros, code, `cfg_attr`, a feature that no manifest names, files in `OUT_DIR`, `env!`. The programs are `tests/rustc_reach/scripts.txt` and `tests/processing/build_script.rs`.

### Which item

1. **A name is asked for in one namespace.** An item enters each namespace by itself, *with its own visibility there*. A struct with braces has no value, also if the braces are empty.
2. **Inside of a function** the ribs are asked from the inside out, and each block is one of them: its variables, then its items, imports and globs, then what is around it. So a glob of an inner block comes before a variable outside of that block. A local variable that a `macro_rules` macro writes is seen only by code of the same macro. Items are not hidden so.
3. **In a module or a block, in each namespace:** own items and named imports; only if there are none, the globs, and in them only what is visible through every step. An own name stops the globs *also if the user may not see it*. Visibility only decides what goes out to the one who asks (`resolve_ident_in_local_module_non_globs_unadjusted` ends with `Break(Determined)`).
4. **Then outwards:** the module around a block (never the parent of a `mod`), names of packages, the prelude, built-in types. Where a path starts depends on its form (`use` or other), on `::`, and on the edition of its *first word*, which a macro of another package can have written. In edition 2015 a `use` path and `::x` start at the root of the own package. A module with the name of a built-in type leaves the type in place: after `use std::u8;`, `u8::MAX` is of the type (`resolve_qpath`). `extern crate x as y` at the root adds a package name.
5. **Imports are solved in rounds** over the whole package until nothing is new. Only after that may "it is not here" be said.
6. **An answer goes outwards only if the nearer scope is certainly empty.** This is the line that prevents a wrong "clear".

### Certain and open

*Certain:* exactly one item, and no nearer scope that is open. *Open:* everything else. **Two items are open, not "nothing".** In one build a module has at most one item with a name in a namespace (E0255). So two are for two builds, or one of them is an import of a macro. Behind two globs of a dependency there can really be two: rustc then takes the first and only warns.

What an open answer says as its cause (`Cause` in `resolve/unresolved.rs`), grouped:

| Group | Causes | Who closes it |
|---|---|---|
| Something nearer may exist | `Macro`, `MaybeFromMacro`, `MaybeFromGlob`, `ThroughImport` | A3, A5, A6 |
| It is in code of others | `OtherCrate`, `Builtin`, `MaybeBuiltin` | B2, B4 |
| Types have to answer | `NeedsTypes`, `UnlinkedTraits`, `NoAssocType`, `TraitSelf`, `HeaderSelf` | C, D |
| The build decides | `SwitchedOff` | A9 |
| Several, or not what is needed | `Ambiguous`, `OtherKind`, `ConstParam`, `InsideItem` | Section 8, A8 |
| Not there | `NotFound`; `Missed` is a fault of ploke | Nobody: it stays "can't tell" |

## 5. Form

| Part | Type or table | File |
|---|---|---|
| Targets | `TargetSpec { kind, name, root, edition }` | `discovery/mod.rs` |
| Settings, once for each package | `CrateContext { edition, cfg, features, .. }`, `ActiveCfg`, `Builds { normal, test }` | `cfg_evaluator.rs`, `parser/expand/features.rs` |
| Modules without a file | `UnreadItem`, table `unread_item` | `resolve/module_files.rs` |
| Names of a module | `ModuleNames`, `Namespaces { types, values, macros }` | `resolve/unresolved.rs` |
| Rounds | `link_imports`; edges `ImportedBy`, `VariantImportedBy` | `resolve/module_tree.rs` |
| Names in functions | `Rib` | `type_resolution_v2/bodies/names.rs` |
| Names of other packages | `outside_paths`, `exports` | `resolve/unresolved/outside.rs` |

**Order:** settings; files, macros and new `mod` lines in turns; imports; all other names. After that signatures, types, calls, check.

**After an edit** the package is read again if its `inputs_hash` changed: files, manifests, lock file, build script, features, compiler. Links into other packages are made again only where exported names changed.

**Existing pages:**

| Page | Settles | Still true? |
|---|---|---|
| [design-edition-cfg](/docs/active/agents/2026-12-27_project-survey/design-edition-cfg.md) | Settings once for each package | Yes. Two points "left for later" are done: edition of a target, Cargo's features |
| [test-targets](/docs/active/agents/2026-12-27_project-survey/test-targets.md) | Which targets are read | Yes. Question 5 is decided, question 7 is in section 10 |
| [design-shared-files](/docs/active/agents/2026-12-27_project-survey/design-shared-files.md) | One file in several places | Yes |
| [merge-users](/docs/active/agents/2026-12-27_project-survey/merge-users.md) | Features as `cargo build --workspace` | Yes |
| [design-dependencies](/docs/active/agents/2026-12-27_project-survey/design-dependencies.md) | Tables and links between packages | Tables yes; "default features only" no |
| [design-items-in-code](/docs/active/agents/2026-12-27_project-survey/design-items-in-code.md), [design-macros](/docs/active/agents/2026-12-27_project-survey/design-macros.md) | Items in functions; order and hygiene of macros | Yes |
| [compilation-model](/docs/active/agents/2026-12-27_project-survey/compilation-model.md) | Why files, `cfg` and macros are one problem | As evidence |
| [ingestion-design](/docs/active/agents/2026-12-27_project-survey/ingestion-design.md), [ADR-001](/docs/active/ADRs/001-visibility-resolution.md) | Earlier plans | No. The loop and visibility are built differently |
| [rustc-comparison](/docs/active/agents/2026-12-27_project-survey/rustc-comparison.md) | The judge | Yes |

### The one lookup (planned, not begun)

Steps 2 to 7 change the same thing: who asks, in which order, and what comes back. So the lookup comes first, and the steps are its tests. Checked against `visit_scopes`, `resolve_ident_in_scope_set` and `resolve_path_with_ribs` in `ident.rs`.

| Part | Form | Tested by |
|---|---|---|
| Who asks | `Asker { at: Place, build: Build }`, `enum Build { Normal, Tests }`. **One build asks**, as rustc runs once for each. Code of both builds asks twice, and two different answers are "several" | Rows 7, 13; gaps R17, R21; the programs `*_for_two_builds` |
| The first word | `Word { text, edition, package }`. It gives the start: `Here`, `Root`, `Packages`, `RootThenPackages` (`::a` of a 2015 macro in a newer package). `package` is for `$crate` | Rows 4 to 6; findings 3 and 7 of the review; gap R22 (b) |
| Scopes | `scopes(asker, start, namespace)`: block of a const, its module; `extern crate` of the root; packages; prelude; built-in types. In a function the ribs ask block by block, and `scopes` starts at the module when they are through | Rows 4 to 6, 8, 9; programs `*_of_an_inner_block_*` |
| One scope | Own names, then globs; the same function for a module and for a block in code. A constructor is a name with its own visibility | Rows 1 to 3; findings 2 and 4; gap R22 (a) |
| What comes back | `Found { all: Vec<Meaning>, open: Option<Cause> }`, `Meaning = Item, Outside(path), BuiltIn`. Certain: one and not open. Nothing: none and not open; only then the next scope is asked | Rows 7, 11; gaps R19, R20 |

- **Whether something is there** comes from outside of the lookup: `there(id, build, for_others) -> Presence { Yes, No, Unknown(Cause) }` and `builds_of(owner)`, also for statements and variables in code (branch `wren/m-std`).
- **It takes the place of** `lookup`, `lookup_beside`, `lookup_once`, `start_of_path`, `resolve_module`, `resolve_target`, `outside_paths`, `outside_globs`, `explain`, and the special cases for built-in types. Each of them knows the order by itself today.
- **It leaves as they are** the rounds for imports, the edges, the tables, and the ribs. Macro expansion runs before there are nodes and keeps its own table.
- **It needs a change of the stored format in two places,** not made: `exported_name` has to say who may use a constructor, and which names of a module hide those of its `pub use other::*` (gap R22 (a)).

## 6. Alternatives

- **Ask rustc.** Always right. It loses because the check has to answer *before* the changed code is compiled: compiling already runs macros and build scripts. It stays the judge.
- **Use rust-analyzer's `hir-def` as a library.** It has the right tables. It loses on two points. It goes on where it does not know (it treats an item under an unknown attribute macro as normal code, `reseed_with_unresolved_attribute`), which suits an editor and not a check. And it is built around its own database of the program. Its shape is worth copying.
- **Follow a name only when somebody asks**, without rounds. Shorter. It loses because imports go in circles through globs, and "not here" is only known after the last round.
- **Keep all variants of the settings in one graph**, each item with its condition. Then each answer needs a condition too. It loses for now: the check needs one build, the one that the loop makes. `Builds` with two entries is the small form of it.

## 7. Where ploke differs, and what it must never do

"Clear?" is what `check-reach` said on 2026-12-31. **Yes** is a wrong "clear". `{..}` is where the door stands.

| # | Program | rustc | ploke | Clear? |
|---|---|---|---|---|
| 1 | Section 1; also `#[non_exhaustive] pub struct Open(pub u8)` of another package beside a glob with `fn Open` | The function | *Repaired (step 2).* `is_visible` asked for the struct only, and took the constructor. The check is silent about constructors (`link` in `xtask/src/reach/stored.rs`) | No. It was **yes** |
| 2 | `mod a { pub struct Lamp {} }`, `mod b { pub fn Lamp() {..} }`, `use a::Lamp; use b::*; Lamp()` | The function | *Repaired (step 2).* `Namespaces::of_struct` gave a value to all without *named fields*, so also to `{}` | No. It was **yes** |
| 3 | `enum Shape { Circle { r: u8 } } impl Shape { fn Circle(_: u8) {..} } Shape::Circle(1)` | The method | *Repaired (step 2).* `variant_of` took the variant, of any form | No. It was **yes** |
| 4 | Own library `mylib`; in the program `use other as mylib; mylib::run()`; or an own `enum mylib {}` with a `fn run` | `other::run`; the enum's | *Repaired (step 3).* `start_of_path` looked for a *module* of that name, then took the library | No. It was **yes** |
| 5 | Edition 2015, `mod mylib { pub fn run() {..} }` in the program, `::mylib::run()` | The module | *Repaired (step 3).* Took the library, as in 2018 | No. It was **yes** |
| 6 | `use dep::*; quiet::run()`, where `dep` has `pub mod quiet` and `quiet` is a package too | The module from the glob | *Repaired (step 3).* `outside_paths` took the package before it looked at globs of other packages | No. It was **yes** |
| 7 | `fn run() {}`; in `m`: `#[cfg(test)] pub fn run() {}` and `#[cfg(not(test))] pub fn run() {..}`; `fn start() { use m::*; run() }` | `m::run` | *Repaired (step 1).* Two found gave `OtherKind`, `is_nothing` counted that as nothing, and the outer `run` was taken. Now both are found, and the answer is open | No. It was **yes** with `use crate::m::*` |
| 8 | `#![no_implicit_prelude]`, own trait with `into_iter(&self)`, `Row` also has `IntoIterator`; `Row.into_iter()` | The own trait | The attribute is known by name and has no effect. The call leads to `IntoIterator`, without a doubt | Not today, by luck |
| 9 | `#![no_std]`, own trait with `to_string(self: &&Self)`, `Lamp` has `Display`; `(&Lamp).to_string()` | The own trait: `ToString` is not in the prelude of `core` | `prelude_traits` takes the prelude of `std`, and the call leads to `ToString` | Not today, by luck |
| 10 | Macro package: `#[cfg(proc_macro)] fn run() {..}`, `#[cfg(not(proc_macro))] fn run() {}` | The first | *Repaired (step 5, this part).* `ActiveCfg` took `cfg(proc_macro)` for one that only a build script sets, and without a script it was false. Now it follows the kind of package, and is undecided if a macro package also has programs, examples or benches | No. It was **yes** |
| 11 | `#[path = "../../shared/extra.rs"] mod extra;`, in it `impl crate::Cup { pub fn fill(&self) {..} }`; a trait has a harmless `fill`; `Cup.fill()` | The method of the type | *Repaired (step 6).* A file outside of the package is not read, only listed, and no doubt reached the call. Now such a file, and an item that ploke cannot read, count like a macro call that is not expanded: for impls, for names of its module and of globs on it, and in the records of other packages | No, "can't tell". It was **yes** for `Cup::fill()` |
| 12 | Code under `cfg(not(debug_assertions))`, for another system, or for a `--cfg` from `RUSTFLAGS` or `.cargo/config.toml` | As the build is | Fixed: development profile, `$TARGET` or 64-bit Linux, no flags. Items that are left out are only counted | If the build differs |
| 13 | `mod x` once for tests and once for the rest | One in each build | The package is refused | No |
| 14 | In a library `front`: `mod inner { #[derive(ext::Make)] pub struct line {} } pub use inner::line;`, where the derive also makes `#[macro_export] macro_rules! line`. In the program `use front::line; line!()` | The macro that the derive made | *Repaired.* ploke took the built-in `line!`: it thought that rustc refuses (E0659) every name of the prelude that something else hides. rustc does that for a glob and for what a macro makes, not for a `use` that says the name. Now such a `use` is a doubt if its package, or one that it needs, has a procedural macro or is not known. One that leads to a module of our own is a doubt if something called in that module is not read (a derive whose output ploke knows, such as that of `serde`, makes no `use`), or if a `use` there is a doubt itself. `Names::before_prelude` in `parser/expand/names.rs` has the rule and names the place in rustc. The same for `#[derive(Clone)]`, `#[test]` and `derive` itself, for a `use` inside of a function, for one that leads to a module of our own package, and for a known macro that is further out or comes by a glob | No, "can't tell". It was **yes** with `line!`, `matches!`, `stringify!` and `derive` |

**"By luck"** means: the link is wrong and has no doubt, and the check says "can't tell" for another reason. It says so for *every* `x.name()`, for many drops, and for every glob inside of a function whose path does not start with `crate`, `self` or `super`. These general doubts go away one by one as methods and drops get their answers (boxes E3 and F7). Then rows 8 and 9 become wrong "clears". For rows 7 and 8 this was tried with the doors swapped: the check then finds a door behind the function that rustc does not run.

Rows 1 to 3 are one fault: **the constructor is not a name of its own.** Rows 4 to 6: **package names are asked too early.** Rows 7 and 13: **a name does not say in which build it exists.** Rows 8 and 9: **the prelude depends on more than the edition.** Rows 10 to 12: **the settings or files are not those of the build.** Row 14: **a `use` that leads to a type can bring a macro too.**

**Never:** go outwards past a scope that is open or has two answers. Take one of two. Say "not found" before the last round. Answer in another namespace than the asked one. Assume a setting without naming it in the report. Skip a file without a doubt on what it could contain.

**Stays open** for what a script is built with: `resolver` (it changes which features are joined, and nothing in a record says which resolver built it), `[profile.*.build-override]` and every other profile setting (the record has a hash of Cargo's `Profile`, made by `unit.profile.hash` in `compute_metadata`, which ploke cannot make: tried on 2 Jan, and left), the edition of the package (in the hash of the `Target`; `--edition` goes to rustc outside `unit.rustflags`, so the record does not name it), a `path` dependency whose version went back to what it was after `Cargo.lock` was written again (the unit folders say no version), features that another dependent turns on in the same unit, since Cargo builds one unit for all that ask for a package: for the build dependencies of the script, `built` may be more than the direct lines ask for (a doubt too many); for what they ask for in turn, only a missing feature is a proof, and a feature taken away from such a line is not seen (Cargo runs the script again, and ploke says fresh: seen on 2 Jan, left, as the union cannot be made without the whole graph), and a toolchain named by something else than a number or an installed name. Each is a doubt only when a record says so; otherwise the old result counts, as before. **Stays open:** names from macros that ploke does not run ([design-outside-macros](/docs/active/agents/2026-12-27_project-survey/design-outside-macros.md)); `cfg` of a build script that never ran (open, and `check-reach` names the package); a script that would say something else now because of a value that Cargo keeps nowhere (`CARGO`, the `[env]` of the command line); a package that named no input and has a file newer than its run that Cargo does not list (what `exclude` names or Git ignores: taken as changed, so only a doubt too many); settings that nobody pinned ([design-build-settings](/docs/active/agents/2026-12-27_project-survey/design-build-settings.md)).

## 8. Steps

The programs of rows 1 to 11 are in `tests/rustc_reach/fool.txt`, 32 in all, and none of them is "clear" (16 before the steps). Those of row 14 are the ones whose names begin with `use_` and have `hides` in them, 40 in all. The test `no_hidden_door_is_missed` fails for each new one. Rows 8 and 9 need a test that looks at the *link*, since the check is right there by luck. A step is done when its programs lead to the *right* item, unless the table says "open".

| # | Step | Fails first | Judge |
|---|---|---|---|
| 1 | **Done.** "Several" is its own answer (`Cause::Several`), and `is_nothing` is true only for "certainly empty". Also for two imports, for the middle of a path, for a name that an import passes on, and for globs through such a name | 7, and 14 programs `*_for_two_builds*` and others | rustc runs each program |
| 2 | **Done for links.** The constructor as its own name: `has_braces` on structs and variants, and a visibility for each namespace as in rustc (`ModuleNames::sight_of`). An import brings only what its own module may see. **Left:** `has_braces` is in memory only. A column for it needs new test databases | 1, 2, 3 | `compare-rustc`: the value names of each module, with visibility |
| 3 | **Done** for the first word of a path (`ModuleNames::first_word`): package names after all globs, `::` by edition. In a `use` path a package can be taken beside a glob, as rustc refuses code where both have the name (E0659). A glob of a package that is not read leaves the first word open: 0.1% of the expressions of ploke, which reading the packages gives back. Of several paths of one `use`, one at which a package that is read has nothing is left out for the traits in scope (`Impls::can_be_meant`). `outside_paths` still states the same order a second time | 4, 5, 6 | `compare-rustc` on imports, with a package of edition 2015 |
| 4 | The prelude is a property of the module: edition, `no_std`, `no_core`, `no_implicit_prelude` (inherited by inner modules) | 8, 9: the link of the call | The names that rustc compiles into each program |
| 5 | **Done for `cfg(proc_macro)`.** Left: settings from `rustc --print cfg` for target, profile and crate type; flags read or refused | 10, 12 | Our set equals rustc's, for a library and a macro package |
| 6 | **Done.** A file that is not read is a doubt for all impls and globs of its package (decided, section 10) | 11 (first open) | `compare-rustc`: no file missing |
| 7 | Each name carries its `Builds`, and the asker's build picks. **Done for traits in scope, in part:** a trait that only one build has in scope counts as a doubt for its own methods only, and a glob import that one build hides a name of stays in both for its other names (`TraitsHere::of_both`, tests in `impls/known/tests/traits_in_scope.rs`) | 13, and 7 without a doubt | `tokio` with its tests on is read |

Steps 1 to 3 close seven of the nine wrong "clears". The general judge stays `cargo xtask compare-rustc`, with `--record-reach` for calls.

## 9. Cost

**Measured before:** files found in 881 packages: 99.4 to 99.9% if macros are expanded ([compilation-model](/docs/active/agents/2026-12-27_project-survey/compilation-model.md)). Of our own `use` names 3,552 of 3,854 had a link inside of the workspace. Reading 30 packages: about 3.4 s and 450 MB. Linking after an edit: 9 ms, at most 53; 180 ms if exported names changed.

**Guesses:** steps 1, 3 and 4 cost no time that can be measured. Step 2 without a column costs nothing that can be measured: 49 and 52 s against 48 and 47 s for `count-calls` on ploke. Step 5 starts rustc once for each toolchain, target and crate type, well below a second, and the answer can be kept. Step 7 adds two bits for each name. How often our own code has a case of section 7 was not counted. Probably seldom, but a loop that searches will find them.

## 10. To decide by the owner

**Nothing now.** One question was open: may ploke read a source file that lies outside of its package's folder? `#[path = "../../shared/extra.rs"] mod extra;` is normal Rust, and rustc compiles the file.

- **Now:** ploke does not read it, and the check answers "can't tell" for everything in that package that such a file could change. This only makes the check stricter. One such line spoils a package.
- **When a package that we need has such a line:** read it, and store it with the package that names it. IDs hold the path inside of the package, so such a file then needs a path with `..` in it.

Which build is checked is no question of this page: it follows from what the loop builds (box I5).

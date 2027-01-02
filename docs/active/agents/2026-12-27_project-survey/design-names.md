# Which code is there, and what a name means

2027-01-02. Covers **A1** (read all files of our packages with the settings of the build), **A2** (follow names and imports, also into other packages) and **A12** (when a build script's result counts). **Built:** A1, A12, and of A2 that names and imports are followed.
**Not built:** the one place that knows the order of names, which nobody can go around: steps L0 to L7 of section 8. Until then the rules of section 4 stand in many places, and some places lack one. Section 7 has the programs for which `check-reach` says "clear" today and rustc runs the forbidden function.
Words: a **door** is a function on the forbidden list. **"Clear"** means that no door can be reached. A **glob** is `use b::*`. A **namespace** is one of three separate sets of names: types (also modules, traits, packages), values (functions, consts, constructors), macros. A **constructor** is the function that `struct Lamp(u8);` makes: `Lamp(1)`. A **prelude** is a set of names that is there without a `use`. A **scope** is a place that has names, such as a block or a module. A **record** is what ploke keeps of an outside package or of `std`. A **member** is a package of our own workspace.

## 1. The question
```rust
mod a { pub struct Lamp(u8); }                       // the field is private
mod b { pub fn Lamp(_: u8) { crate::door() } }
use a::Lamp;
use b::*;
fn start() { Lamp(1); }
```
A named import goes before a glob. So a reader takes `a::Lamp`, a harmless constructor. rustc does not: the constructor is as private as its field, so `use a::Lamp` brings only the *type*. The value `Lamp` comes from the glob, and `start` opens the door. Two questions are in this: **which code is in the program**, and **which item a name means**. A wrong "clear" comes from being *certain* about a harmless item where rustc takes another. So each answer also says what could still change it.

## 2. How Rust defines it
- **Code:** [files of modules](https://doc.rust-lang.org/reference/items/modules.html#module-source-filenames), [`cfg`](https://doc.rust-lang.org/reference/conditional-compilation.html), Cargo's [features](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification).
- **Names:** the Reference on [name resolution](https://doc.rust-lang.org/reference/names/name-resolution.html), [scopes](https://doc.rust-lang.org/reference/names/scopes.html), [preludes](https://doc.rust-lang.org/reference/names/preludes.html) and [starts of paths](https://doc.rust-lang.org/reference/paths.html#path-qualifiers). The dev guide on [ribs](https://rustc-dev-guide.rust-lang.org/name-resolution.html#scopes-and-ribs): a **rib** is one layer of names inside of a function.
- **No text has** the visibility of a constructor, the order in which traits are in scope, or what a hidden name does to a glob. There only rustc's source counts. [The comparison of all name rules](names-from-rust/report.md) has each rule with a program.

## 3. How rustc (`compiler/rustc_resolve/src/`) and rust-analyzer do it
| Question | Where | What it does |
|---|---|---|
| Order of scopes, for a name | `ident.rs`, `visit_scopes`, `resolve_ident_in_scope_set` | One walk, which a name stops at the first scope that has it. Types: the module (own names, then globs), outwards through blocks; packages; prelude; built-in types. Values: modules, prelude. |
| Traits in scope | `lib.rs`, `traits_in_scope` | The *same* walk, and never stops: it collects from each scope. Before it, the trait of the innermost `impl`, if that has one (`late.rs`, `with_optional_trait_ref`) |
| Inside a module | `ident.rs`, `resolve_ident_in_local_module_non_globs_unadjusted` | An own name that may not be seen ends the search (`Break(Determined)`). The globs are not asked |
| Start of a path | `ident.rs`, `resolve_path_with_ribs`; `build_reduced_graph.rs`, `build_reduced_graph_for_use_tree` | By the edition of the `::` (`mod_sep_ctxt` in `rustc_parse/src/parser/path.rs` and `item.rs`). Only a `use x` without `::` goes by its first word. `$crate` is the root of the package that has the macro (`lib.rs`, `resolve_crate_root`) |
| What an item names | `build_reduced_graph.rs`, `build_reduced_graph_for_item` | A constructor is a second name, with the lowest visibility of struct and fields |
| Imports | `imports.rs`, `resolve_imports`, `import_decl_vis_ext` | Rounds until nothing is new. An import is as visible as the smaller of its line and what it leads to, in each namespace. Each glob brings what its own module may see |

**rust-analyzer**, `crates/hir-def/src/`: the same shape, one table for each module, one order, rounds (`nameres/collector.rs`, `resolution_loop`; `nameres/path_resolution.rs`, `resolve_name_in_module`; `resolver.rs`, `traits_in_scope`). It asks the edition of the crate and not of the `::` (`resolve_path_fp_with_macro_single`), so by reading it has the fault of our programs P7 to P9.

## 4. The rule for ploke
### Which code
1. **An item exists in a build, not in general.** A build is: target system, profile, features, crate type, flags, what the build script said, and normal or with tests.
2. **Files follow `mod` lines and `include!`** from each target's first file. A file outside of the package, or one that cannot be read, is a doubt for all that it could contain: names of its module and impls.
3. **What is off in every build is not there**; it stays for search ([design-what-counts](design-what-counts.md)).
4. **What cannot be decided is a doubt, and not a no.** The result of a build script counts only if Cargo would not run it again: its record is fresh (`LocalFingerprint` in Cargo's `fingerprint/mod.rs`: files, variables, versions, other scripts), *and* Cargo would build the same unit now (`compute_metadata`: dependencies with features, versions and folders, flags, toolchain). A record that cannot be read counts as missing. Code: `discovery/build_script.rs`. Programs: `tests/rustc_reach/scripts.txt`, `tests/processing/build_script.rs`. Each case: [narrow-fixes](../2026-12-31_narrow-fixes.md), 33 to 35 and 38.

### Which item
1. **A name is asked for in one namespace,** and an item or import has its own visibility in each. A struct with braces has no value. An import is as visible as the smaller of its line and what it leads to. `use m::thing::{self}` brings only the type.
2. **Inside one scope:** own items and named imports; only if there are none, all globs, and of each only what the module with the `use` may see. An own name stops the globs *also if the asker may not see it*, in the namespaces in which it is something. If globs lead to a name by several ways, it comes through if *one* way lets it. All this holds in a block too, and for traits.
3. **Outwards:** in a function the ribs, block by block, each with its variables, generic parameters, items and imports. Then the module around (never the parent of a `mod`), packages, prelude, built-in types. A module called like a built-in type leaves the type in place: `u8::MAX` after `use std::u8;` (`late.rs`, `resolve_qpath`).
4. **Where a path starts** depends on its form and on the edition of its `::`. A `use x` without `::` has that of its first word. A macro of another package can have written either, and the word behind the `::` can be from somebody else:

   | Path | Edition | Starts in |
   |---|---|---|
   | `crate`, `self`, `super` | any | That module. `self` passes all blocks |
   | `$crate` | any | The root of the package that has the macro, whatever its name means here |
   | `x`, not in a `use`; or `use x` | any; 2018 or later | The scope of the asker |
   | `::x` | 2018 or later | Packages only: first `extern crate a as x;` of the root, then those that Cargo gives |
   | `::x`, or `use x` | 2015 | The root of the package that is compiled. If that one is of 2018 or later: its root, then packages |
5. **Prelude and names of packages belong to the module:** edition of the package, `no_std`, `no_core`. `no_implicit_prelude` takes away both (not `::x`), also in inner modules.
6. **Traits in scope** are those of *every* block and module outwards, then the prelude, and the trait of the *innermost* `impl` around. An inner `fn`, `mod` or `trait` keeps that trait, an inner `impl` without a trait takes it away. **Nothing further in hides one that is further out.** Rule 2 holds inside one scope, among types only.
7. **Imports are solved in rounds** until nothing is new. Only then may "it is not here" be said. What a record says is there before the first round.
8. **An answer is certain only if each nearer scope is certainly empty.** This is rustc's `Undetermined`, and the line that prevents a wrong "clear". Whoever goes on past an open scope keeps its doubt, and what is found further out is then only possible. In a function we do so (`in_ribs`), as a door that is found with a doubt says more than a doubt. From the module on, the first open scope ends the search.

*Certain:* exactly one meaning, and no nearer scope that is open. *Open:* everything else, with a cause. Two meanings are open and never "nothing": they are for two builds, or one is a macro. Two globs of a *dependency* can really both have the name. rustc refuses its use (`ambiguous_glob_imports`, deny) unless the lint is allowed, which any code can write; then it takes one. So this is open too. The cause (`Cause` in `resolve/unresolved.rs`) says who can close it. Something nearer may exist: `Macro`, `MaybeFromMacro`, `MaybeFromGlob`, `ThroughImport` (A3, A5, A6, A10). It is in code of others: `OtherCrate`, `Builtin`, `MaybeBuiltin` (B2, B4). Types have to answer: `NeedsTypes`, `UnlinkedTraits`, `NoAssocType`, `TraitSelf`, `HeaderSelf` (C, D). The build decides: `SwitchedOff`, `InOneBuild`. Several, or not what is needed: `Several`, `Ambiguous`, `OtherKind`, `ConstParam`, `InsideItem`. Not there: `NotFound`; `Missed` is a fault of ploke.

## 5. Form
**Today.** `ModuleNames` and `GraphIndex` (`resolve/unresolved.rs`) hold own names, globs and what is not read, for each module and each block that has items. Edges (`ImportedBy`) hold where imports lead. The tables are private already. What is open to all is the single *step*: "has this module this name?" (`Place::lookup`). So whoever has a path puts the steps together and states the order again. 59 functions ask for a name or help with it. 38 of them go, and 5 others with them (section 8):

| Group | Functions | What becomes of them |
|---|---|---|
| **Ask for a name** | The step: `lookup_once`, `lookup`, `resolve_module`, `perhaps_there`. Imports: `import_targets`, `module_of_glob`, `glob_targets`, `ends_of`, `outside_of_import` (`outside.rs`), `perhaps_used`. Small: `crate_root`, `library_root`, `has_several`, `not_in`, `has_more`, `why_empty`, `knows_globs`, `crate_named_by`, `outside_the_crate`, `is_path_word` | These 20 stay, private in `names` |
| **Ask one block** | `in_graph` (`bodies/names.rs`) asks `items_in_block` and `doubt_in_block`; `site_at` asks `traits_of_block` | Stay. They know one block and no order |
| **Fill the tables, or something else** | Before or while names are asked: `GraphIndex::new`, `ModuleNames::new`, `perhaps_there.rs` (what an unread item can be called), `link_imports` (rounds), `macro_before`, `add_macros`. About an item and not a name: who may see it (`sight_of`, `sees_constructor`, `sees_variant`), in which build (`builds_of`, `undecided_for`), variants of a known enum (`variant`, `can_have_more`). Words of a signature that are no items (`param_at_start`, `resolve_self`, `explain` in `type_resolution_v2.rs`) | Stay. That `explain` loses what it says about names and takes the cause from `Found` |
| **Follow a path into members** | `Lookup` in `ploke-transform` (`replace_crate/link.rs`), which `link_crate`, `link_code`, `NamesIn` and `items_named` use | Stays: it reads stored rows, when no graph is in memory. L0 repairs it |
| **Look names up elsewhere** | `parser/expand/names.rs`, and `in_blocks` in `expand/bodies.rs`: macros, before there are nodes. `Shelf` in `impls/known/names.rs`: while a record is made. `Known::there`: reads a finished record | Stay. Section 6 says why macros do |

**The form.** One question, one answer, one walk:
```rust
/// A path as it is written. `new` works out the start by rule 4. Private fields.
pub struct Asked<'p> { start: Start<'p>, path: &'p [String], namespace: Namespace }
enum Start<'p> { Scope, Module(ModuleNodeId), Root, Packages, Crate(&'p str) }   // `Crate`: of `$crate`
/// The answer. Private fields, made only in `names`: one lead and no cause, or a cause.
pub struct Found { leads: Vec<Lead>, open: Option<Cause> }
pub enum Lead { Item { id: Importable, rest: usize }, Outside(OutsidePath), BuiltIn { rest: usize } }  // `rest`: words left, `new` in `Lamp::new`
impl Found {
    pub fn only(&self) -> Result<&Lead, &Cause>;        // certain, or why not. Certainly not there: `NotFound`
    pub fn all(&self) -> (&[Lead], Option<&Cause>);     // never the leads without the doubt
}
impl<'a> Place<'a> {
    pub(in crate::resolve) fn meaning(self, asked: &Asked) -> Result<Found, SynParserError>;
    pub(in crate::resolve) fn traits(self) -> Result<TraitsHere, SynParserError>;
    pub(super) fn scopes(self, start: &Start) -> impl Iterator<Item = Scope<'a>>;
}
```
- **The asker is `Place`,** which exists: module, block, item, and `only`, the one build that asks. `AskedBy` stays as the form of the path (`use`, signature, code).
- **`scopes`** is the order of rule 3 from the module outwards: blocks of a const, module, packages, prelude, built-in types. `meaning` stops at the first that is not certainly empty. `traits` takes all, and `lookup` goes as far as the module.
- **`there(path, namespace)`** asks a record and answers *items*, *nothing* or *unknown*. Without a record it is *unknown*, which is today's doubt; a member has none. `meaning` leaves out a path only for *nothing*. **The step inside a scope** is `lookup_once` after L1, with `outside_globs` in it, so that our globs and those into other packages are asked together.

**The compiler keeps it so.** `resolve/unresolved.rs` and its folder become `resolve/names.rs` with these parts:
- `names/scope/table.rs`: the tables, `named`, `globs`, all `pub(super)`. Only `names::scope` can use them.
- `names/scope.rs`: `Place`; the step and `scopes` are `pub(super)`, for the parts of `names`. The three for one block: all of `resolve`.
- `names/path.rs`, `names/traits.rs`: `Asked`, `Found`, `meaning`, `traits`, `traits_through`. All of `resolve`. `names/imports.rs`, `names/offers.rs`: the rounds; what a library offers to others. All of `resolve`, one call each.

A small model of these modules was compiled: outside of `names`, a call of the step is E0624, a field of `Place` or `Found` E0616, making a `Found` E0451. In `path.rs` the tables are closed too.

**Who needs more than `meaning`, and why.** These keep their own code; no new type is made for them.
- *Ribs* (`in_ribs`, `in_graph`, `site_at` in `bodies/names.rs`): variables stand between the items of two blocks, and `use` lines in code have no node. They walk the ribs as today and ask the three functions for one block. After the last rib they ask `meaning`, also for the path of a `use`. For the traits of `use m::*` there is `traits_through` (L1).
- *Imports* (`import_targets`): asked before all links are there, without the import itself, for the IDs of imports and not for where they end, with a doubt for each namespace. `Found` has none of that. So the function stays as it is and moves to `names/imports.rs`. It shares `lookup` and `resolve_module` with `meaning`, and its start comes from `Asked::new`. *Offers* have no name to ask for: they list.

**Order:** settings; files, macros and new `mod` lines in turns; merge; records; imports; all other names; then signatures, types, calls, check. **After an edit** the package is read again if its `inputs_hash` changed, which has the keys of the records in it. A member is read again when one that it uses offers other names (`signatures`, [R29](../2026-12-30_protection-gaps.md)).

**Ready for what comes later,** without building it now:
- **E3**, one method for each `x.name()`: needs the right traits in scope, without needless doubts. L1, L4b and L6 give that. **A6, A10**, unread macros: an unread thing is a doubt in its scope and stops the way out. One place, `perhaps_there` in the step. A macro that gets read needs no change here.
- **J1**, each stored row says what it asked ([design-gate](design-gate.md), 4.8): `meaning`, `traits`, `traits_through`, the three for a block and `there` are all the ways, with plain values in and out. J1 itself adds a stored column for `has_braces`, and three causes that `open_cause` (`transform/packages.rs`) stores as one word.
- **Names for each build:** `Place::only`. `meaning` then asks once for each build of the asker and joins the answers, as `traits_at` does today. Then `resolve/builds.rs` and `InOneBuild` can go.

**Other pages:** [edition and cfg](design-edition-cfg.md), [targets](test-targets.md), [shared files](design-shared-files.md), [features](merge-users.md), [items in functions](design-items-in-code.md), [macros](design-macros.md), [records](design-package-records.md), [the judge](rustc-comparison.md) settle what their names say. Three places there say it differently, and rules 4 and 8 count: that `$crate` is no text in the code (macros in bodies, 6; records, 3), that the edition is that of the first word ([comparison](names-from-rust/report.md), 2), and that no lookup goes on past an open block (items in functions). [ingestion-design](ingestion-design.md) and [ADR-001](../../ADRs/001-visibility-resolution.md) are earlier plans and no longer hold.

## 6. Alternatives
- **Ask rustc.** Always right. It loses because the answer is needed *before* the changed code is compiled: compiling already runs macros and build scripts. It stays the judge. **rust-analyzer's `hir-def` as a library.** It goes on where it does not know (an item under an unknown attribute macro counts as normal code, `reseed_with_unresolved_attribute`), and it is built around its own database.
- **Keep the separate places, and give them one list of test programs.** Less work. It loses: programs P1, P4, P5, P12 and P15 are each a rule that one place has and another lacks.
- **One lookup for macros too.** They have paths instead of IDs, a third answer ("read this package first"), and need one answer for one build. A common function would need about ten methods for 60 lines of rule (the study `2027-01-02_names-step-by-step.md`, section 3). They share the programs instead.
- **A type `Block` for the ribs, and a question of their own for imports.** A block would have to be told what its `use` lines bring, which only the ribs know, and imports need four things that `Found` lacks. More new code than the two functions that it would replace.
- **The number of the package in place of its name after `$crate`.** Paths to other packages are names everywhere, and `crate_name` (`expand/names.rs`) gives a unique one where the name of the library means another package. What was missing is only the sign that the module is not asked.
- **Follow a name only when asked, without rounds.** Imports go in circles through globs, so "not here" is known only after the last round. **One graph with a condition on each item.** Then each answer has one too; the check needs one build.

## 7. What is wrong today, and what stays open
**Wrongly "clear" or missed.** rustc 1.101.0 ran the door in each. `check-reach` judged each with the record of `std` on 2 January, code of `3c5c45342`: 50 programs are wrongly "clear", in all rows but P10. None is in `tests/rustc_reach` yet. Twelve more miss the door too and are "can't tell" only for another reason; that is no protection. `Shine` and `Glow` are traits with `shine` for `u8`, and only the one of `Shine` opens the door.

| # | Program | What ploke does | Step |
|---|---|---|---|
| P1 | `use t::{Shine, Glow}; fn start() { struct Shine; fn inner() { 1u8.shine() } inner() }`; the same in an `impl` in that function, and in one in `const _: () = { .. }` | The struct hides the trait | L1 |
| P2 | `impl m::Shape for X { fn a(self) { fn inner() { 1u8.b() } inner() } }`, where only `m::Shape::b` opens the door and `use m::Soft` has another `b`; also in `trait L { fn go() { 1u8.b() } }` in the method | `Shape` is not in scope in `inner` | L1 |
| P3 | `fn start() { use crate::m::*; 1u8.shine() }`, where `m` has a *private* trait with a harmless `shine` | Takes the private one | L1 |
| P4 | `use crate::v::*; use crate::m::thing::{self}; thing()` in a function, `m` has a module and a fn `thing`; also `{self as other}`, and `use crate::m::thing::self;` | Takes the fn | L1 |
| P5, P6 | `mod a { use crate::x::m; pub(crate) use crate::y::*; }`, elsewhere `use crate::a::*; use crate::c::*; m! {}`. Each `m!` makes a `fn go`, that of `c` opens the door. P6: `b::m! {}`, and `a` has a private import `b`, `mod b` or `struct b` | Takes that of `y` | L1 |
| P7, P8 | A 2015 macro writes `::quiet::run()`, `::quiet::L::go()`, `use ::quiet::run;` or `use quiet::run;` into a function of a 2021 package with an own `mod quiet`; also `::$x::run()` with `quiet` from the caller. P8: it makes the whole `fn`, one of these `use` lines between items, or a type in a signature | Takes the package, or the nearest module | L2b |
| P9 | A 2021 macro writes `::quiet::run()` into a 2015 package with an own `mod quiet`, or `use quiet::run;` into a module that has one | Takes the module of the root | L2b |
| P10 | `use std::format; use super::*;` with a module `format` above, `format::run()` | Looks in `std` | L4b |
| P11 | 2015 package with `#[macro_use] extern crate old as elder; mod old { pub fn run() {} }` and a call of `macro_rules! go { () => { $crate::run() } }` of `old`; also as a made `fn` or `pub use` | Takes the own `mod old` | L2a |
| P12 | `mod i { use first::*; pub fn f(x: help::T) { x.run() } }`. `help` is a member, `first` is not read and has a module `help`. Also in a field, a bound, the header of an `impl` | Takes `T` of the member | L0 |
| P13 | A member has `pub use first::*; pub use ours::*;`, both have `run`, and `mid::run()` is called below `#![allow(ambiguous_glob_imports)]` | Takes that of `ours` | L0 |
| P14 | A member has `make::make! {}`, a procedural macro that makes `pub fn run`, and `pub use ours::*;` with another `run`. No lint is needed | Takes that of `ours` | L0 |
| P15 | `fn start() { struct Own; use crate::m::*; 1u8.shine() }`, where `m` has a trait `Own` with a harmless `shine`; also `use crate::o::Own;` of a struct | The struct does not hide the trait | L1 |
| P16 | `use crate::a::*; use super::b::*; quiet::run()`. Both lead to one glob, and only the way by `b` may see its `mod quiet`. There is a package `quiet` | Asks only the first way, takes the package | L1 |
| P17 | `extern crate other as deep;` in the root, and `::deep::run()`. There is also a package `deep` | Takes the package | L2b |

**Older numbers, which other pages use.** *8:* `#![no_implicit_prelude]` with an own trait that has `into_iter`; *9:* `#![no_std]` with an own trait that has `to_string`. ploke takes the trait of `std`; "can't tell" for other reasons (L6). *12:* code under `cfg(not(debug_assertions))`, for another system or a flag: fixed settings are assumed, **wrong if the build differs** ([design-build-settings](design-build-settings.md)). Left to do: ask `rustc --print cfg` with *all* flags of the unit, also `--test` and `-C panic`. `feature_that_only_another_member_asks_for` is the known program (box I5). *13:* `mod x` once for tests and once for the rest: the package is refused (names for each build). Rows 1 to 7, 10, 11 and 14 hold; their programs are in `fool.txt`.
**Never:** give an answer from further out without the doubt of an open scope that was passed. Take one of two. Say "not found" before the last round. Answer in another namespace than the asked one. Skip a file without a doubt on what it could contain.

**Stays open:**
- *A macro-only import from another member* (`use ours::error; use super::*;` with a module `error`): a doubt also after L4b, as members have no record. It needs members linked in the order of their dependencies, libraries before tests (B6). *Names that differ between normal code and tests:* a doubt, never one of the two. Also gaps R11, R17, R21.
- *294 calls behind "this import has a function and no type", and about 1,700 doubted prelude names in code that macros made* ([open-calls](../2027-01-01_open-calls.md), 5b): the cause was not found. Look again after L5; they are doubts.
- *A module that a derive macro makes* also sees the module around it, in rustc by an old exception. The rule: found in both is open. Not built, and not checked what ploke says. *Hidden variables of procedural macros* (`Span::mixed_site`): [design-macros](design-macros.md) and A6. *Where a variable holds:* the ribs. *`use other::start as main;`* as the start of a program: nobody looks for it. *What a build script is built with:* `resolver`, profiles, the edition of the package, a `path` package whose version went back, a feature taken away further down, a toolchain with an unusual name. Cargo runs the script again and ploke can count the old result. *What no record keeps:* `CARGO` and `[env]` of the command line.
- *The step for re-exports of 2025* (`process_export_rels`, `resolve_single_export` in `module_tree.rs`) is called only by a switched-off test. It is no part of this lookup, and goes with the old path resolver. *`Shelf::inside_module` and `Known::inside_of`* give an item also where the module has unread parts, so a record can have the fault of P14. Read, not run: L4a.

**The reviews.** [First](reviews/design-names.md): 1 (tests) and 5 (hygiene) stay open; 2 is rule 2; 3 rule 4; 4 rule 6; 6 (two in a dependency) under "certain"; 7 in the rules and row 12. [Comparison](names-from-rust/report.md): 1 and 3 are rule 1; 2, 7 and 10 rule 4; 4 rule 2; 5 rule 6; 6 rule 3; 11 rule 5; 8 and 9 stay open. [Second](reviews/design-names-2.md), all tried again and taken over: 1 is rule 4 and L2a (by name and not by number: section 6); 2 rule 4 and L2b; 3 L0, where an import keeps its item, as rustc refuses it if both are there; 4 and 5 rule 2 and L1; 6 rules 2 and 6 and L1; 7 and 8: `site_at` and `import_targets` stay as they are (section 5), without a type `Block` (section 6); 9 L4a, with one sign for each name; 10 rule 8.

## 8. Steps
Each leaves ploke working and is one branch. Names after "gone" may not be in the code after the step, also not in `resolve/names/`, where the files are from L3 on. Older pages name steps 1 to 7: 1, 2, 3 and 6 are built, 4 is L6, 5 is row 12, 7 is names for each build. Where nothing may change, no test can fail first: there the comparison below is the test. L0, L1 and L2a can start now, in any order.

**L0. Members: no item without its doubt.** In `ploke-transform`, `replace_crate/link.rs`. Needs nothing of the others. *Rule:* items are certain only if every other path of the name is surely nothing, and nothing unread in the module could have the name.
- *`first_of`:* a gap counts also if another path gave items, unless `is_nowhere` (`link/code.rs`, moves to `link.rs`) says that nothing is there. `NamesIn::follow` does so already. The answer is then the gap that the code below picks, and `Ambiguous` where that would be `StandardLibrary`. Only an import (`Wanted::Anything` in `link_crate`) keeps today's answer: rustc refuses a `use` whose first word a glob and a package both have (E0659). `in_place_of_built_in` is right with it.
- *`through_globs`:* if the module has a macro call that is not expanded (`has_macros`), items too become `MaybeFromMacro`.
- *`Shelf::links_of`* (`syn_parser`, `impls/known/names.rs`): `at` returns `Found` with its `is_open`, and a source gets items only if none of its paths is open. It runs only while the record of `std` is made (`make.rs`), so no program shows it (read, not run), and its test is one of two small libraries in `impls/known/tests`.
- *Fails first:* P12, P13, P14. *Must not change:* several `pub use` lines of one name in `within` (each has its own namespace); `link_code`, which asks one path at a time; the tests `links_between_packages`, `types_between_packages` and `impls_between_packages` of `ploke-db`. New doubts are right only beside something unread: compare the causes in `outside_gap` and `body_outside` for our own workspace. How many there are was not counted. A door behind such a name is then "can't tell" and no longer found, as `Found` there is items or a gap; both are refused.

**L1. Repair what stays anyway.** Six repairs, a commit each.
- *Traits, P1:* `traits_of` (`traits_here.rs`) starts each scope with nothing hidden. Inside one scope, own names hide those of its globs as today. *P2:* `Impls::site` (`impls/methods.rs`) adds the trait of the `impl` around also for code of items inside of a method, by rule 6.
- *Globs in code, P3 and P15:* `site_at` asks a new `traits_through(place, asker, hidden)` in place of `traits_at(place)`. It is `add_traits` for that module, with the function as the one that looks, and with the types, traits and modules that the block has itself: items with and without a node, and what its `use` lines bring by name. If the block only *perhaps* has the name, the trait goes to `TraitsHere::perhaps`.
- *Ways through globs, P16:* `seen` in `lookup_once` and `add_traits` holds the imports on the way from the asker to here, and is taken back on return. It only stops circles. If that is too slow: remember each glob with the innermost module around all that look through it, as `pub(in m)` asks no more than that (a guess).
- *`self`, P4:* `Import` in code says "only the type", as `ImportNode::is_self_import` does. `imports()` (`code/lower.rs`) sets it with and without braces and with `as`; `in_ribs` skips such an import for values and macros. *Macros, P5 and P6:* in `macro_in` and `module_in` (`expand/names.rs`) a name that the asker may not see stops the globs, and is "not yet" while files are being read. For `macro_in` only if it leads to a macro, for `module_in` only to a module or type. `Contents` has no types yet: it gets their names.
- *Must not change:* an `impl` without a trait in a method (`Shape` is then not in scope); `mod a { use crate::x::m; pub(crate) use crate::y::*; }` with a *function* `x::m`, where `m!` of `y` comes through; private functions and constructors behind a glob in a block, which hide nothing further out.

**L2a. `$crate`.** Before L2b, which would break what is right today. *Rule:* `$crate::run` is `run` in the root of the package that has the macro. No module, glob or `extern crate a as x` of the place where it stands is asked.
- *Today:* `Tokens::with_crate_names` (`ploke-mbe`) writes `::old` for it, and the readers take that for a written `::old`. For paths of macros it is solved: `macro_path` (`visitor/state.rs`) asks `crate_at` and writes `$crate` as the first word. Extend that to all paths.
- *Who writes it,* where a path starts with the token, also inside of the braces of a `use`: `path` and `imports` in `code/lower.rs` (a case `PathStart::Crate`; `Import::has_colons` becomes such a start), `named_type` and `get_or_create_trait_ref` in `visitor/type_processing.rs`, and the `use` lines in `code_visitor.rs` and `code_visitor_syn1.rs`. The path is then `$crate`, `old`, `run`, where the empty word of `::` was. `old` is what `crate_name` gives. The own package stays `crate`. *Who reads it:* whoever asks for the empty first word: `start_of_path`, `outside_paths`, `start_of_perhaps`, `import_base`, `explain` in `unresolved.rs`, `written` and `path_of` in `bodies/names.rs`. After `$crate` comes the library of the own package (`crate_root`) or a path to another one, and nothing else.
- *Fails first:* P11. *Must not change:* the same 2015 macro in a 2021 package with its own `mod old`, by path and by `use`; `$crate` of a package that the caller does not know, or knows by another name; `extern crate other as deep;` beside `$crate` of `deep`. In `read-packages` only rows of code that macros of other packages made differ, by that first word. The format number of the records goes up.

| # | Step | Fails first | Gone |
|---|---|---|---|
| **L2b** | The rest of rule 4, once, in `Asked::new`. A path keeps its start if a macro of another edition wrote its `::`, or the first word of a `use` without one: `edition_at` of that token, in items `ItemMark`. Written as a first word like `$crate`, so other rows stay as they are. `::x` asks `extern crate a as x;` first | P7, P8, P9, P17. Right today: `$c quiet::run()` in a 2015 macro with `::` from a 2021 caller | `type_resolution_v2.rs`: `start_of_path`, `skip_keywords`, `start_of_import`. `traits_here.rs`: `start_of_perhaps`. `outside.rs`: `base_of`. `module_tree.rs`: `import_base`. The first part of `outside_paths` and of `explain` |
| **L3** | The modules of section 5, only moved. `git diff --color-moved` shows it | – | `resolve/unresolved.rs` and its folder |
| **L4a** | Records say of each name if it can be more: `Shelf::names_in` keeps `is_open`, also beside an item. `inside_of` gives the items of the asked namespace, with a doubt if the name or the module is open; without an item that is *unknown*. Inside of a trait: *unknown* | Two records: `pub use unread::run;` beside a glob that brings a module `run`; `there` for a value says *unknown*. The name of a method below a trait | – |
| **L4b** | Records before imports: `merge_targets` gives a value that cannot be asked for names, and `link(records)` makes today's output of it. The step asks `there`: an import with nothing of ours does not count in a namespace in which its package surely has nothing | P10; `paths_of_the_package_that_are_still_a_doubt` (has to say `u8`) | In `may_be_a_macro`: the rule that every `use std::..` hides a glob |
| **L5a** | `meaning`, used for signatures | A test that `meaning` gives one lead or a cause for each path of the fixtures | `type_resolution_v2.rs`: `resolve_target`, `resolve_path_target`, `end_of_path`, `is_primitive`, `in_place_of_built_in`, `is_beside_module`, `outside_of_type`. `outside.rs`: `in_place_of_built_in`. `unresolved.rs`: `doubt_about_start`, `is_from_std`. In `impls.rs`: leaving out absent paths |
| **L5b** | The same for code, after the last rib | – | `bodies/names.rs`: `module_named`, `library_at_start`, `in_modules`, `explain`, `outside`, `there`, `before_built_in`, `or_built_in`. `outside.rs`: `all_outside` |
| **L5c** | The same for what imports lead to outside, and for uses that an attribute macro could make. `import_targets` moves | – | `type_resolution_v2.rs`: `outside_of_import`, `explain_unlinked`. `unresolved.rs`: `lookup_beside` (`lookup` takes the set), `first_word`, `explain`, `explain_import`, `not_named`. `outside.rs`: `outside`, `outside_or_std`, `outside_paths`, `outside_globs`, `brought_from_outside`, `has_outside_globs`. `traits_here.rs`: `perhaps_module` |
| **L6** | Prelude by rule 5, read from the record; `traits` on `scopes`. Without a record the three lists (`PRELUDE` twice, `PRELUDE_VALUES`) stay, and a test compares them with it (case 43) | Rows 8 and 9, by a test that looks at the *link*, since the check is right by luck | `impls/known.rs`: `prelude_traits`. `traits_here.rs`: `traits_of`. `outside.rs`: `ends_of_import`. `impls/methods.rs`: `can_be_meant`, for which `site_at` then asks `there` |
| **L7** | Close it: only what section 5 names is visible outside of `names`. `offered_by` still lists by itself, so a test asks the step for each listed name | That test | What is then unused |

**Which answers may change.** L0: an item becomes a doubt beside something unread. L1, L2: only the programs above and their kind. L3: none. L4a: an item gets a doubt beside it. L4b: a doubt becomes an answer, and a path into `std` becomes an item of ours as in P10. No link goes from one item to another. L5: none for links; a doubt may go where a record says "nothing", and the *text* of causes and outside paths may change, each kind named in the commit. L6: modules without the prelude of `std`. L7: none. Anything else stops the step.

**How it is seen,** before and after each step:
- `cargo run --release -p xtask -- read-packages --out <b> --against <a>`: every stored row of every downloaded package. This is the main test for "nothing changed".
- `cargo xtask with-std check-reach --programs` (no program that opens a door gets "clear"), and `check-reach --pieces`/`--against` and `count-calls --uses` for our own code. P1 to P17 go into one file in the form of `fool.txt`, with the number in each name, for items and macros alike: one list for both lookups. A second one has the programs of "must not change". `--ask-rustc` lets rustc say what each runs.
- `cargo xtask compare-rustc` with `--links`, `--bodies --records`, `--methods --records`: no new wrong answer. The suites, and `cargo test -p ploke-db --test mod source_to_rows`.

**Risk.** L4b is the largest: a record that wrongly says "nothing" now gives a wrong link, where it gave a doubt. So only *nothing* counts, which after L4a no name with unread parts gets, and links have to be right with and without records. The study tried it: asking alone changes nothing, linking again after the records gives `u8`, and of 274 library tests only the one that pins the doubt fails. The whole workspace was not run. L5b is the longest to read. L2b is the one with the widest reach into what is stored: each reader of a first word has to know the new ones, or it takes them for a name. L1, L3 and L7 are small in effect.

## 9. Cost
**Measured before:** reading 30 packages: about 3.4 s and 450 MB. Linking after an edit: 9 ms, at most 53; 180 ms if exported names changed. **Counted:** the 59 functions have about 1,550 lines. What is left of them was not estimated. **Guesses:** L4b asks a record for each import without an item of ours, in each round: a look into a map. L5 should be faster than today, as link, cause and outside path are three walks now and one then. The others cost nothing that can be measured.

## 10. To decide by the owner
Nothing now. Which build is checked follows from what the loop builds (box I5).

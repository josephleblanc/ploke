# Review: which code is there, and what a name means (`design-names.md`)

2026-12-31. Read: the page as it was today (rows 1 to 11 already run), the code on `wren/m-all` (`0385e37db`), the sources in section 5. My programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/names/`. rustc 1.101.0 ran them. **ploke was not run**: what it does is read in the code. I did not repeat the 13 rows.

## 1. In short

The shape is right: one order of scopes, rounds for imports, and no step outwards past an open scope. Section 4 is **not yet right as written**. Rule 3 gives a wrong "clear" if step 2 is built from its text, and rule 4 is wrong for edition 2015 and for names from macros.
Section 7 lacks four things: the normal and the test build are one set for *everything*, not only for names from globs (finding 1); the edition belongs to a word and not to a package (3); traits in scope (4); hygiene of procedural macros (5).
Before more is built: rewrite rule 3, give steps 1 and 7 a wider scope, and make "edition" in step 3 the edition of the word.

## 2. Findings, worst first

### 1. Code for tests answers for normal code. Kind 1

`ActiveCfg::includes` is "in the normal build **or** in the test build". What passes is one set, and nothing asks later which of the two it was. The page has this for two names behind a glob (row 7) and for two modules (row 13). It holds for every kind of thing, and one test item is enough:

| Program (`door` is the forbidden function) | rustc, normal build | ploke, as read |
|---|---|---|
| `mod m { pub fn run() { door() } } use m::*; #[cfg(test)] fn run() {}`, then `run()` | door | The own name goes before the glob: the test function, certain |
| `#[cfg(test)] impl Cup { pub fn fill(&self) {} }`, trait `Fill` for `Cup` opens the door, `Cup::fill(&Cup)` | door | `Impls::new` leaves out test impls only for *other* targets (`at > 0`). In its own target the test method goes before the trait's, certain |
| The same with `#[cfg(test)]` on the method, or on a module around the impl | door | The same |
| `fn run() { door() }  fn start() { #[cfg(test)] fn run() {}  run() }` | door | `is_active` in `code/lower.rs` keeps the inner `run`, so it is taken |
| The same with `#[cfg(test)] let run = \|\| ();` | door | The local variable |

- **How sure:** rustc ran all five, and each also compiles with `--test`. ploke: read in the code.
- Features that only the tests turn on go the same way, since `includes` takes them for the test half.
- The list of gaps already says it for methods (R11: "calls outside of tests can be led to it"). This page and `design-what-counts.md` do not.
- **Rule in general form:** *a lookup is asked by code in one build, and sees only what that build has.* That covers names, imports, impls, methods, traits in scope, statements in bodies and local variables. Where the asker is in both builds, both are asked, and two different answers are open.
- **For the steps:** step 7 has this for names only and comes last. It should cover all of the above and come before calls become certain. `Impls` could be made twice per target; bodies need the mark on each statement. A cheap first form: anything that is not in both builds makes the answer open.

### 2. Rule 3 lets a glob answer where rustc forbids it. Kind 1, once step 2 is built from the text

The rule says: "own items and named imports that are visible to the user; only if there are none, the globs". In rustc an own name blocks the globs of its module **also if the user may not see it**.
```rust
mod c { pub fn Lamp(_: u8) {} }
mod a { pub use crate::c::*;  pub struct Lamp(u8); }   // private constructor
mod b { pub fn Lamp(_: u8) { crate::door() } }
use a::Lamp;  use b::*;
fn start() { Lamp(1) }
```
- By the rule, `a` has no *visible* value `Lamp`, so its glob gives the harmless `c::Lamp`. In rustc `a` gives no value, and `b::Lamp` runs. **rustc ran it: door.**
- In rustc: `resolve_ident_in_local_module_non_globs_unadjusted` ends with `Break(Determined)` for a name that is not accessible, and `best_decl` is `non_glob.or(glob)`.
- ploke's code is right today for other items: `lookup_once` sets `has_own` before it asks `is_visible`. The danger is a constructor whose visibility is checked early, so that it seems absent.
- **Rule in general form:** *in each namespace, a name of the module hides the same name from the globs of that module, visible or not. Visibility only decides what goes out to the one who asks.* This program belongs in `fool.txt` for step 2.

### 3. The edition belongs to the word, not to the package. Kind 1

`::x` depends on the edition of the *macro* that wrote it. ploke asks `paths_from_root()`, one answer for each target.

| Program: package `quiet`, and an own `mod quiet` in the root | rustc | ploke, as read |
|---|---|---|
| Edition 2021. A macro from a package of edition 2015 writes `::quiet::run()` | The own module | The package |
| Edition 2015. A macro from a package of edition 2021 writes `::quiet::run()` | The package | The own module |

- **How sure:** rustc ran both. ploke: `start_of_path` in `type_resolution_v2.rs`. Expansion keeps an edition with each mark (`edition_at` in `parser/expand/bodies.rs`), but no lookup of names uses it.
- Row 5 and step 3 say "`::` by edition", so the repair as planned keeps this hole.
- Rule 4 also says "This order is the same for the first part of each path". Not in edition 2015: there `use m::run;` starts at the root. rustc ran it: 2015 takes the root's `m`, 2018 the near one. The code does this (`base_of`, `path_of`); the rule does not say it, and step 3 rewrites that code.
- **Rule in general form:** *where a path starts depends on its form (`use` or other), on `::`, and on the edition of its first word.*

### 4. Traits in scope have no rule here, and the code hides too many. Kind 2 today, kind 1 when `x.name()` is judged

```rust
mod m { pub trait Go { fn go(self); }  impl Go for u8 { fn go(self) { crate::door() } } }
use m::*;
const Go: u8 = 1;                                      // a value of the same name
trait Soft { fn go(&self); }  impl Soft for u8 { fn go(&self) {} }
fn start() { 1u8.go() }
```
- **rustc ran it: door.** Also with `fn Go() {}` in place of the const.
- In ploke `traits_at` and `add_traits` (`unresolved/traits_here.rs`) hide a trait behind any own name of the same spelling. `own_names` does not look at the namespace. So `m::Go` is missing, and `Soft::go` is the only candidate.
- They also hide traits of an outer scope behind names of an inner one, for the block of a const or static. rustc's `traits_in_scope` collects from **all** scopes and hides nothing between them (rustc ran it for a function with `struct Go;` inside: door). For function bodies ploke does it right.
- Today the check says "can't tell" to each `x.name()`, so it is luck of the same kind as in rows 8 and 9.
- **Rule in general form:** *the traits in scope are those of every module and block from the inside out, plus the prelude. Only within one module, and only in the namespace of types, does an own name hide one from a glob.*

### 5. Local names from procedural macros can be hygienic too. Kind 1, when their output is used

- Rule 2 says so only of `macro_rules`. A procedural macro can write `let run = || ();` with `Span::mixed_site()`. Then a `run()` that the *user* passed in means the user's function. **rustc ran it: door.**
- The Reference says "Procedural macros are unhygienic". That is not all of it; `mixed_site` is stable since 1.45.
- If ploke takes such output as text, the mark is lost and the variable is taken. ploke does not run them today, so this is an argument about boxes A5 and A6.
- **Rule:** *the output of a macro is read with the hygiene of each word, or a local name that the macro wrote is a doubt for words that the user wrote.*

### 6. "Two answers: an error, never a silent choice" is not true in dependencies. Kind 3

- A library with `pub use a::*; pub use b::*;`, both with `run`: a user gets `ambiguous_glob_imports`. That is a lint. With `--cap-lints allow`, as Cargo passes for dependencies, **rustc compiled it and ran the first one.**
- ploke says "open" for two. That is safe and should stay. Only the reason in section 4 ("Rust that compiles has one") is wrong, so nobody may later take two as "cannot happen".

### 7. Smaller

- **Step 5, "once for each toolchain, target and crate type"**, is too few. `rustc --print cfg` also changes with `--test`, `-C panic`, `-C debug-assertions` and `-C target-cpu`. Cargo sets the profile for each package and for build scripts and macros. Tried: `-C panic=abort -C debug-assertions=off` changes both. Kind 1 if the profile differs. Key: all flags of the unit.
- **Built-in types:** with `use std::u8;`, rustc still reads `u8::max_value()` as the built-in type (`resolve_qpath` in `late.rs`; ran). The code has it (`or_built_in`), rule 4 does not. Kind 3 if step 3 forgets it.
- **Files:** `include!` is a second way for code to come in. ploke reads it, also from outside of the package, while a `#[path]` file from there is a doubt (section 10). Both are safe. Rule 2 should name both ways, so that the doubt of step 6 also covers an `include!` that could not be read.

## 3. Contradictions

| Here | There |
|---|---|
| Section 5: `merge-users` (features as `cargo build --workspace`) is "still true" | `design-gate.md` 4.2: one graph for each order, today `ploke-eval` alone. Section 6 here agrees with the gate: "the check needs one build, the one that the loop makes" |
| Section 7, "Never assume a setting without naming it in the report" | Row 12: profile, platform and flags are assumed, and left-out items are "only counted" |
| Rule 1: a build is also "normal or with tests" | Rule 3: "off in **every** build is not there". What is on in one of the two counts for both |
| Step 7 treats a name for tests as rare | `2026-12-30_protection-gaps.md`, R11 and R17: also methods and imports |

## 4. Departures from rustc

| What rustc does | What ploke does | Chosen or happened, why | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| One run, one set of settings (`default_configuration`, `config/cfg.rs`) | Normal and test build in one set (`includes`) | Chosen: tests stay in search, one graph | Half the reading and storing | Finding 1 | **change**: keep one graph, mark each thing, ask by build |
| Edition of the word (`ident.rs`, "`::a::b` from 2015 macro on 2018 global edition") | Edition of the target | Happened | A little less to store | Finding 3 | **change** |
| Traits from all scopes (`traits_in_scope`, `lib.rs`) | Hidden by spelling | Happened; the page is silent | None | Finding 4 | **change** |
| A constructor is a name with its own visibility (`build_reduced_graph_for_item`) | Same visibility as the type | Happened (rows 1 to 3) | None | Wrong "clear" | **change**, with finding 2 |
| One function for the order (`visit_scopes`) | Four places: `lookup_once`, `in_ribs`, `start_of_path`, `outside_paths` | Happened, grown with the parts | None | Rows 4 to 6, and each rule is written four times | **change** (step 3) |
| All globs of a scope are asked (`resolve_ident_in_module_globs_unadjusted`) | In a block, the first certain glob ends the search (`in_ribs`) | Happened | A little time | Harmless while only one can have it; with a test item in the first glob it is finding 1. A second glob of a function goes unseen | **change**: ask all, two are open |
| Prelude is a module of `std`, by edition (`prelude` in `ident.rs`) | Fixed lists `PRELUDE`, `PRELUDE_VALUES` | Chosen before the record of `std` existed | Works without `rust-src` | A new release adds names unseen | **change** in step 4: read it from the record |
| Two candidates: error, or a lint and the first (`maybe_push_ambiguity`) | Open | Chosen | Never a wrong pick | A few open calls | **keep** |
| Reads a `#[path]` file anywhere (`mod_file_path`) | A doubt for the package | Chosen, section 10 | IDs stay as they are | One line spoils a package | **keep** |
| Tables for each module and namespace, in memory | Edges (`ImportedBy`), followed later | Chosen: the graph is stored | Search, quick relinking after an edit | Lookup has to follow them again | **keep** |
| Asks the flags of the build | Development profile, one platform, no flags | Chosen, "for now" | No start of rustc | Row 12 | **change** (step 5, wider key) |

## 5. Sources

| Source | Read |
|---|---|
| Reference: `namespaces`, `scopes`, `preludes`, `name-resolution`, `items/modules`, `paths`, `use-declarations`, `extern-crates`, `conditional-compilation` | in full |
| Reference: `names`, `statements` | only these parts: a piece of each was cut off in my output |
| Reference: `visibility-and-privacy`, `macros-by-example` (hygiene), `procedural-macros` (hygiene) | only these parts |
| RFC 1560; dev guide, name resolution; Cargo book, `features` | in full |
| `rustc_resolve`: `ident.rs`, `build_reduced_graph.rs` | in full |
| `rustc_resolve`: `imports.rs` (from line 60), `late.rs` (patterns, `resolve_qpath`, blocks), `lib.rs` (traits in scope), `def_collector.rs` (list of definitions) | only these parts |
| `rustc_expand/src/module.rs` | in full |
| `rustc_session/src/config/cfg.rs` | only `disallow_cfgs` and most of `default_configuration` |
| rust-analyzer: `collector.rs`, `path_resolution.rs` | only the functions that the page names |
| ploke: `unresolved.rs`, `outside.rs`, `traits_here.rs`, `bodies/names.rs` (to line 1150), `cfg_evaluator.rs`, `impls.rs` (`Impls::new`), `lower.rs` (`is_active`) | only these parts |

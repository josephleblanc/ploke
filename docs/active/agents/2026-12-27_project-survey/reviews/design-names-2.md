# Review of design-names.md, second

2027-01-02. Reviewed: `9ff893a36`; the code is that of `3c5c45342`. The judge was built from `3c5c45342`. 71 own programs went through rustc 1.101.0 and `cargo xtask with-std check-reach --programs`; in 27 rustc runs the door and ploke says "clear". Some of these are forms of P1 to P9, the others are named below. rustc refused 4 more programs. No suite was run, nothing was changed.

## 1. In short

The direction is right: one answer that cannot be had without its doubt. Most of L1 is the right rule. But **L2 as written makes new wrong "clear"** (findings 1, 2), L1 lacks three sides of its own rules (4, 5, 6), and a second lookup in another crate, which drops the doubt today, is on no list (3). The form cannot serve `site_at` and the imports (7, 8), and records lose a doubt that L4 needs (9).

## 2. Findings

"Clear" below means: ploke said "clear", rustc ran the door.

**1. `$crate` has no row in rule 4, and L2 would break it. Kind 1.** ploke writes `$crate` of another package as the text `::name` (`Tokens::with_crate_names`, `ploke-mbe/src/tokens.rs`). After that it looks like a written `::name`.
- Wrong today. Package and macro of 2015, `#[macro_use] extern crate old as elder; mod old { pub fn run() {} } fn start() { go!() }`, and `old` has `macro_rules! go { () => { $crate::run() } }` with the door in `old::run`: **clear**. So is a 2021 macro in the 2015 package, the same in a made `fn`, and a made `pub use $crate::run;`.
- Right today, wrong after L2. The same macro of 2015 in a package of **2021** with its own `mod old`: ploke finds the door, also for `use $crate::run;`. By the last row of rule 4, `::old` with edition 2015 starts at the root of the compiled package, and the own harmless `old::run` is certain.
- Sure: rustc ran all six; ploke ran on all six; what L2 does is an argument from the page's table.
- **Rule:** `$crate` is the root of the package that has the macro, whatever the edition and whatever the name means here (`resolve_crate_root`, `ident.rs`). It needs a `Start` of its own that holds the package and not a text. **Page:** a row in rule 4, a case in `Start`, P11, and this before the rest of L2.

**2. The edition is that of the `::`, not of the first word. Kind 1.** rustc takes the context of the `::` token (`mod_sep_ctxt` in `rustc_parse/src/parser/path.rs`, and in `item.rs` for `use`). Only a `use x` without `::` goes by its first word (`build_reduced_graph_for_use_tree`).
- 2015 macro `($x:ident) => { ::$x::run() }`, called as `old::go!(quiet)` in 2021 with its own `mod quiet` (door): **clear** today. The word is of 2021, so L2 as written leaves it clear. The same with `use ::$x::run;`.
- 2015 macro `($c:tt) => { $c quiet::run() }`, called as `old::go!(::)`, door in package `quiet`, own harmless `mod quiet`: **found today**. The word is of 2015, so L2 as written takes the own module: a new wrong clear.
- **Page:** rule 4, the row in section 3 and L2: "edition of the `::`; without one, in a `use`, of the first word". `Asked::new` gets that edition, not that of a word.

**3. A second lookup, in `ploke-transform`, drops the doubt; it is on neither list. Kind 1, today, on stable Rust without any lint switched off.** `Lookup::first_of` in `transform/replace_crate/link.rs` gets all paths that a name can have. If one gives items and another a gap such as `NotStored`, it returns the items alone. Two callers pass such pairs:
- *Names in signatures, fields, bounds and impl headers* (`link_crate`). `help` is our package, `first` is not read and has a module `help`:
  ```rust
  mod i { use first::*; pub fn f(x: help::T) { x.run() } }    // rustc: first::help::T, whose run is the door
  fn start() { i::f(Default::default()) }
  ```
  **Clear.** Also clear: a bound `X: help::Tr`, a field `t: help::T`, and `impl help::Tr for Y`. If `first` is a member, each is "can't tell", as it should be. In code (`help::run()`) it is right already: `link_code` asks for one path at a time and keeps each gap. In a `use help::T;` rustc refuses it (E0659).
- *`pub use first::*; pub use ours::*;` in a member `mid`* (`through_globs`), both with `run`: `mid::run()` is the one of `first`. **Clear**, for a fn and for a type. This one needs `#![allow(ambiguous_glob_imports)]`, which editable code can write.
- `in_place_of_built_in` there passes such pairs too (read, not run). `Shelf::links_of` in `impls/known/names.rs` has the same fault: `Shelf::at` throws `is_open` away, and a path without items is skipped (read, not run). `NamesIn::lead_to` is right: one gap makes all of it unknown.
- A record of `first` does not help, by reading: this stage only knows stored members.
- **Rule:** items are certain only if every other path is *surely* nothing (`NotExported`). The page has this rule ("never the leads without the doubt"), but its `Found` lives in `syn_parser`, and here `Found` is `Result<items, Gap>`, which cannot hold both.
- **Page:** a row "Follow a path into members: `Lookup`, `NamesIn`, `items_named`" in section 5, P12, and a step of its own. It needs nothing of L2 to L7, so it can be repaired now.

**4. In a block, what the block has itself must hide the same name of its globs. L1 lacks it. Kind 1.**
```rust
mod m { pub trait Own: Sized { fn shine(self); }  impl Own for u8 { fn shine(self) {} }
        pub trait Soft { fn shine(&self); }       impl Soft for u8 { fn shine(&self) { crate::door() } } }
fn start() { struct Own; use crate::m::*; 1u8.shine() }
```
**Clear**; also with `use crate::o::Own;` of a struct. In a module the same program is found. `site_at` adds the traits of `use m::*` without asking what the block has. "Each scope starts with nothing hidden" is right *between* scopes; this is rule 2 *inside* one. By the way, P3 is a real "clear" too, if the harmless trait has no body of its own to drop `self` in.

**5. "The step is `lookup_once` as it is" keeps a fault. Kind 1.** `seen` holds for the whole walk, so a glob that is reached by two ways is asked only the first way, with the rights of that way.
```rust
mod p { pub mod h { pub(crate) use super::z::*; }
        pub mod z { pub(in crate::p) mod quiet { pub fn run() { crate::door() } } }
        pub mod b { pub(crate) use super::h::*; }
        pub mod user { use crate::a::*; use super::b::*; pub fn run() { quiet::run() } } }
mod a { pub(crate) use crate::p::h::*; }          // may not see `quiet`, `b` may
```
beside a harmless package `quiet`: **clear**. With the two `use` lines of `user` the other way round: found. `add_traits` has the same `seen` (by reading; the program for it was "can't tell"). **Rule:** a name comes through if *one* chain of globs lets it. `seen` may only stop circles, so it belongs to the chain. **Page:** L1, and the sentence in section 5.

**6. Two sentences of L1 are too short. Kind 1 if they are built literally.**
- *"The trait of the `impl` around"* is that of the **innermost** impl, and none if that impl has no trait (`with_optional_trait_ref`, `late.rs`). `impl m::Shape for X { fn a(self) { struct Y; impl Y { fn go() { 1u8.b() } } .. } }` with a harmless by-value `Shape::b`: `Shape` is not in scope, and ploke is right today. Who walks outwards to an impl that has a trait breaks it. An inner `trait`, `mod` or `fn` keeps the trait: `trait L { fn go() { 1u8.b() } }` in the method is **clear** today, and P2 names only functions.
- *"A name that the asker may not see still stops the globs"*, for macros: only if the import leads to a **macro**. `mod a { use crate::x::m; pub(crate) use crate::y::*; }` with a *function* `x::m` lets `m!` of `y` through (rustc ran it, ploke is right today).
- `{self}` has a form without braces: `use crate::m::thing::self;` in a function is **clear** today. At module level it is right.

**7. `Block` cannot serve `site_at`, nor rule 2. Blocks L5b.** `own(name)` and `traits()` know only what has a node (`items_in_block`, `traits_of_block`). `use` lines in code have none; they are in `Code`. So the names that must hide a glob are known half to `names` and half to `bodies`, and `traits_through(module)` has no way to be told of them: finding 4 comes back. `traits_through` also takes a module, while `module_named` gives a `Place`, which says if the library or the test target read it. **Page:** `Block` is made with the names that the code's own `use` lines bring (name and namespace), and `block.traits_through(place)` leaves them out.

**8. Imports have no question. Blocks L5c.** `import_targets` stays, but what it calls goes (`start_of_import`, `resolve_module`, `lookup`). It needs what `meaning` does not give: "without this import", which `Asked` has no field for; *import IDs* and not where they end; one doubt for each namespace, where `Found` has one cause for all. The page says that imports are special and gives no signature. **Page:** one, private to `names/imports.rs`.

**9. L4: a record can say "nothing" wrongly once it is asked for one namespace. Kind 1 after L4.** Read in the code, not run.
- `Shelf::names_in` stores `(name, found.named)` and forgets `found.is_open` if there is at least one item. So `pub use unread::run;` beside a glob that brings a *module* `run` is stored as "a module", and `there(run, Value)` would say "nothing". It is the same with a macro call that is not expanded.
- `inside_of` takes the stored items also if the module `is_open`.
- `inside_of` a *trait* answers `Nothing`: `first::Tr::run` is then "surely not there", though the function is. That is harmless while only whole names are asked, and not once `meaning` leaves out paths by it.
- **Page:** L4 says "only `There::Nothing` counts"; that is not enough. Each name in a record needs "can be more, in this namespace". This changes the format of records, so it comes before L4. Inside a trait the answer is *unknown*.

**10. Rule 8 is not what the code does that stays. Kind 3.** `in_ribs` and `find` stay. They go outwards past an open block and collect what they passed in `maybe`, so the answer has all possible items. With `Block::own` and "never go outwards past a scope that is open", a door that is found today becomes "can't tell", against "L5: none for links". Say which. Collecting is safe as long as the doubt goes along.

### Ten callers, and how each asks afterwards

| Caller today | Afterwards | Served |
|---|---|---|
| `resolve_path_target`, a type in a signature | `meaning`, `only()`, then its own test of the kind | yes |
| `in_modules` | `meaning`, `all()`: leads and cause become `End::Either` | yes; the cause needs `OtherKind`, so `meaning` looks into the other namespaces |
| `or_built_in`, `before_built_in` (`u8::MAX` beside a module) | two leads and `MaybeBuiltin`, one left after `there` | yes, if `there` is right (9) |
| `outside_of_type` with `MaybeBuiltin` | `all()` | yes |
| `in_graph` (`items_in_block`) | `Block::own`, `all()` with `InOneBuild` | yes |
| `in_ribs` | `Block::own` for each block | only half (7, 10) |
| `site_at` | `Block::traits`, `traits_through` | **no** (7) |
| `import_targets` | not said | **no** (8) |
| `outside_paths` from `ends_of`, with its set of open imports | inside of `meaning`; the set needs a private way in | yes, if said |
| `explain` in `type_resolution_v2.rs` | the cause in `Found` | yes, but the function is on neither list; five functions that it calls go |

### Is it simpler, and is something overlooked?

- `visit` with a closure and `ControlFlow` has two users, both inside `names`. An iterator over scopes does the same. `is_nothing` is `only()` with `NotFound`. Both are small; the rest of the form is needed.
- On neither list: all of finding 3, and `explain` in `type_resolution_v2.rs`. "12 small ones" has no names, so nobody can check that 19 are left. List them.

## 3. Contradictions

- `design-body-macros.md`, 6: `$crate` "is never a link to another item", and `design-package-records.md`, section 3: it is "a place in the table and no text". The code makes a text of it, and this page does not mention it (finding 1).
- Section 4, "Certain": for two globs of a dependency "rustc takes the first and only warns". In 1.101.0 `ambiguous_glob_imports` is **deny**: rustc refused `mid::run()` and took it only with `allow`.
- Section 5: `there` asks "`Exports` of a member". Section 7, "Stays open": "members have no record", so a doubt stays. Say that members are not asked in L4.
- `names-from-rust/report.md`, finding 2: "edition of its first word", the same fault as rule 4 (finding 2).
- `design-items-in-code.md`, "A name is looked up from the inner block": the lookup "does not go on outside" if a macro can have made the name. `in_ribs` goes on (finding 10).

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain, cost | Verdict |
|---|---|---|---|---|
| `$crate` is a package (`resolve_crate_root`, `ident.rs`) | the text `::name` | happened | simple text; wrong clear | **change** |
| Edition of the `::` (`path.rs`, `item.rs` in `rustc_parse`) | of the package; planned: of the first word | happened | none; wrong clear | **change** |
| One table of names in each module, each glob by its own rights (`imports.rs`) | walks the globs for each question, each glob once | happened | no table; wrong clear by the order of lines | **change** `seen`, keep the walk |
| Own names of a block hide its globs (anonymous module, `build_reduced_graph.rs`) | not for traits | happened | none; wrong clear | **change** |
| Two meanings: E0659, or a lint that is deny | `first_of` takes the one it can read | happened | fewer gaps; wrong clear | **change** |
| `Undetermined` stops the search (`ident.rs`) | in functions it goes on and collects | unclear | more targets to show; none if the doubt stays | **keep**, and say so |
| Macros and items share one lookup | two lookups | chosen, section 6 | less to build; each rule twice | **keep**, with shared programs |

## 5. Sources

- **In full:** the page, `design-what-counts`, `design-items-in-code`; ploke: `unresolved.rs` (nearly all), `traits_here.rs`, `outside.rs`, `perhaps_there.rs`, `elsewhere.rs`, `impls/known/names.rs`; the study of 2 January.
- **Only these parts:** rustc: `ident.rs`, `lib.rs` (traits in scope), `late.rs` (trait of the impl), `build_reduced_graph.rs` (`use`, children of other packages), `imports.rs` (first third), `path.rs` and `item.rs` of the parser, the text of the lint. ploke: `type_resolution_v2.rs`, `bodies/names.rs` (first two thirds), `expand/names.rs`, `expand/bodies.rs`, `link.rs`, `link/code.rs`, `known/tree.rs`. Our pages: `names-from-rust/report.md` (start) and `design-package-records` (to section 4); in others only what a search for these rules found.
- **Not read:** Reference, RFC 1560, dev guide, Cargo book, rust-analyzer, `table.tsv`, `design-edition-cfg`, `design-shared-files`, `test-targets`. What the page says of rust-analyzer was not checked.

**Can it start?** L1: yes, with findings 4, 5 and 6 added to its row. The repair of finding 3 can start beside it. L2: no, not before rule 4 has `$crate` and the edition of the `::`. L3: yes, after L1 and L2, as it only moves. L4: no, not before finding 9. L5a: after L4. L5b and L5c: no, not before findings 7, 8 and 10 are answered on the page. L6 and L7: after those.

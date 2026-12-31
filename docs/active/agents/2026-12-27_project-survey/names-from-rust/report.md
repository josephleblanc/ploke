# From Rust to our design: names. Report

Rust 1.101.0. Table: `table.tsv` (853 lines, `check.pl` finds 0 problems). Programs: `programs/`. Tests of rustc: `tests.md`.
"rustc printed" is real output. **What ploke's code does was read, never run.**

**In short.** The core of the page is right: namespaces, the order of scopes, rounds for imports, "open" in place of guessing. It is not complete. One rule is wrong as written (4 below). About fifteen rules are missing. For five of the findings ploke's code also goes wrong, by reading (1, 2, 3, 5, 6), and small parts of 9 and 11. The rest is right in the code and only not written down, so it can get lost when steps 1 to 3 rewrite that code.

**Tested afterwards (Wren, 2026-12-31, merged code `0541ec36e`):** five programs that open a door under rustc, run through `check-reach --programs`.

| Finding | Answer of the check |
|---|---|
| 1, `pub use` of what is partly hidden | **Wrong: called clear.** `mod m { mod a { pub fn thing() {} pub(in crate::m) mod thing { pub fn f() {} } } pub use self::a::thing; } mod thing { pub fn f() { door() } } use m::thing; thing::f()` |
| 3, `use x::{self}` in a function | "Can't tell" for this program. The link is doubtful, so not wrong here |
| 5a, 5b, traits in scope | "Can't tell", as said |
| 6, `T()` beside `fn T` | **Right:** the door is found. "Code wrong" does not hold for this program |

Finding 2 was not run: it needs two packages.

## 1. Counts

| Verdict | Reference (342) | rustc (511) |
|---|---|---|
| same | 66 | 55 |
| implied | 36 | 11 |
| departs | 2 | 2 |
| missing | 43 | 29 |
| open | 3 | 1 |
| not ours | 109 | 256 |
| heading / helper | 83 | 157 |

The 76 lines `departs` and `missing` are 11 groups. Several lines often say the same thing.
The 13 known rows in section 7 of the page are not repeated. There the rule is right and the code is not.

## 2. What can give a wrong name, most dangerous first

### 1. A name from `use` is only as visible as what it leads to. Page silent, code wrong
```rust
mod m { mod a { pub fn thing() {..}
                pub(in crate::m) mod thing { pub fn f() {..} } }
        pub use self::a::thing; }
mod thing { pub fn f() {..} }
fn main() { use m::thing; thing(); thing::f() }
```
- rustc printed: `m::a::thing, the fn` and `root::thing::f` (`import_vis_per_namespace_2`).
- Page: has this for constructors and for globs, not for a named `pub use`.
- Code: asks for the visibility of the `use` line only (unresolved.rs:819-833), then brings both sides (type_resolution_v2.rs:862-890). It takes the hidden module, and looks certain.
- **General rule:** an import makes one name *in each namespace*. Its visibility there is the smaller one of the `use` line and of what it leads to. This also covers row 1 of the page (constructors). rustc: `import_decl_vis_ext`. One old exception: `pub use` of a private `extern crate` stays visible (`pub_use_private_extern_crate`).

### 2. `::x` follows the edition of the word, not of the package. Page and code wrong
```rust
// package old, edition 2015:
macro_rules! go { () => { ::run() } }
// user, edition 2021:
fn run() {..}   fn main() { old::go!() }
```
- rustc printed: `user root::run` (`edition_2015_word`).
- Page: "in edition 2015 at the root of the own package". Read so, 2021 means a package.
- Code: asks the package's edition (`start_of_path`, type_resolution_v2.rs:675-701; `path_of`, bodies/names.rs:541-551). Marks do carry an edition (expand/bodies.rs:382-479), but names do not use it. The earlier review found the same.
- **General rule:** where a path starts depends on its form (`use` or not), on `::`, and on the edition of its first word.

### 3. `use x::{self}` brings only the type side. Page silent, code wrong in functions
```rust
mod v { pub fn thing() {..} }
mod m { pub mod thing {..}  pub fn thing() {..} }
fn main() { use v::*; use m::thing::{self}; thing(); }
```
- rustc printed: `v::thing` (`self_import_in_block`; in a module: `self_import_types_only`). The newer form `use m::thing::self` is the same.
- Page: an import brings every namespace, so `m::thing`, certain and wrong.
- Code: right for a `use` in a module. In a function the sign `self` is dropped (parser/code/lower.rs:1271-1275), and `in_ribs` takes the function (bodies/names.rs:478-487).
- **General rule:** an import has a set of namespaces. All of them, or for `self` only types.

### 4. An own name hides the glob also for those who may not see it. Page wrong, code right
```rust
mod m { fn run() {..}  pub use crate::inner::*; }
fn run() {..}
fn main() { use m::*; run() }
```
- rustc printed: `root::run` (`private_hides_glob_block`). For another package: `outside_private_hides`.
- Page, "In a module": "own items and named imports that are visible to the user; only if there are none, the globs". That gives `inner::run`, certain and wrong.
- Code: right (`has_own`, unresolved.rs:1121-1136; outside.rs:389-403). A rewrite from the text would break it. The earlier review found the same.
- **General rule:** in each namespace an own name ends the search in that module, visible or not. If it is not visible, the module gives nothing, and the search goes on outwards.

### 5. Which traits are in scope. Page silent, code wrong in three places
- **a.** `use m::*;` brings trait `Go`, beside it stands `const Go: u8 = 1;`. rustc printed `m::Go` for `(&1u8).go()` (`trait_beside_const`). Code: any own name of that spelling takes the trait away (traits_here.rs:44-47, 79-80). Found by the earlier review.
- **b.** `use m::*;` in a function, where trait `Own` is private in `m`. rustc printed `Soft::one`, the method of another trait (`glob_private_trait`). Code: asks as if it stood in `m`, so it takes `m::Own` (bodies/names.rs:760, traits_here.rs:29). New.
- **c.** In the value of a `const` or `static`, inner names take outer traits away (traits_here.rs:25-32). In rustc they do not (`traits_shadowed_name`, run for functions).
- Two traits of one name by two globs: only the first gives methods (`trait_two_globs`, `trait_two_globs_2`). The code keeps both.
- In `impl a::Shape for X`, the trait `Shape` is in scope without a `use`, also in a function inside of its methods (`trait_of_impl`). The code has the first half (impls/methods.rs:650-655). I found nothing for the second.
- **General rule:** the traits in scope are all traits that a scope holds as *types* (own, `use`, `as _`, glob), if visible to the one who asks. Collect them from every block and module outwards, then the prelude, plus the trait of the `impl` around. An inner scope never hides one of an outer scope. Within one module the usual rule for own names and globs holds, in the namespace of types only.
- Today the check says "can't tell" to every `x.name()`, by our page. So this bites once methods are judged.

### 6. A generic parameter lives in one namespace. Page vague, code wrong
- `fn T() {..}  fn ty<T>(_: T) { T() }`. rustc printed `fn T` (`generic_namespace`). A const parameter `N` does not hide a type `N`.
- Page: "variables, parameters, generics" without a namespace. Code: `Rib::Params` does not ask for it (bodies/names.rs:429-434), so `T()` is the parameter. I did not follow what the check then says.
- As an argument, `f::<N>()` is a type if there is one, else a const (`generic_arg_const`).
- **General rule:** all ribs are asked in a namespace. Types: type parameters, `Self`. Values: variables, const parameters, `self`, and `Self(..)`.

### 7. In edition 2015 a `use` path starts at the root. Page silent, code right
- `mod a { use b::run; }` means the root's `b`, also if `a` has a `b`. rustc printed `b::run` (`edition_2015_paths`; `use *;`: `use_star_2015`).
- Page: "This order is the same for the first part of each path". For 2015 that is wrong and certain. Code: module_tree.rs:932-941. The general rule is that of finding 2.
- The root of 2015 also has the name `std` (`edition_2015_std`). Code: unresolved.rs:852-859.

### 8. A module that a derive macro makes also sees the module around it. Page silent
- `drop(1u8)` in such a module: rustc printed `root::drop`, not the one of `std` (`derive_made_module`). An old exception, under a lint that dependencies do not show.
- By the page: "never the parent of a `mod`", so `std`'s, certain and wrong. It matters once ploke uses what derive macros of packages make. I did not look for it in the code.
- **General rule:** if a name in such a module is found in the module around too, the answer is open. That is safe without copying the exception.

### 9. From where to where a variable holds, and what is no variable. Page silent, code mostly right
- In one block, a `let` hides an item of the block only after its line. An item of an inner block hides an outer variable. rustc printed `block::run`, `other`, `inner block` (`block_item_vs_let`). The page can be read as "all variables before all items".
- `let run = run();`, `else`, `for .. in`, match arms, guards, closures: `let_else_scope`, `let_chain_guard`, `closure_param`.
- A bare word in a pattern is an existing const, unit struct or unit variant, else a new variable (`pattern_const`). Code: `constant_at` (bodies/names.rs:1183-1214) misses one with a small name from `use TWO as two`.
- `A(f) | B(f)` is one variable (`or_pattern`). Code: two, the last is found (bodies/walk.rs:353). If `f` holds a function, what the first side holds is lost.
- **General rule:** the ribs are one list in the order of the text. A block adds its items at its start, a pattern adds its variables after what it takes apart, and each ends with its block, arm or closure.

### 10. `Self`, `self`, `super`, `crate`. Page silent, code right
- `Self` is a name in the ribs: the nearest struct, enum, union, trait or impl. In an impl it is also a value. An inner item has its own or none (`self_value`, `self_in_struct`).
- `self` and `super` start at the nearest `mod` and pass every block (`keywords`). Code: `start_in` (bodies/names.rs:286-310), `skip_keywords` (924-948).

### 11. Small ones
- **`no_implicit_prelude`** also takes away names of packages and `#[macro_use]` (page: only the prelude). In 2015 the macros of an own `#[macro_use]` stay. Programs `no_implicit_prelude_*`.
- **Two `#[macro_use]` with one macro name:** the later line wins (`macro_use_two`). Code right (expand/names.rs:1248).
- **A module called like a built-in type:** `use std::u8; u8::max_value()` is the type's (`prim_module`). Code right (type_resolution_v2.rs:646-671). By the page only "not found".
- **The start of a program** can be an import: `use other::start as main;` (`main_import`, `main_glob`). I found no code in ploke that looks for it. It matters if somebody asks "what does this program run".

## 3. Where the Reference and rustc disagree, or it is silent

- `names.resolution.primary` and `.type-relative` are placeholders. For names in bodies only rustc's code is a source.
- With `no_implicit_prelude` in 2015 the Reference says `println!` stays. It does not: "cannot find macro" (`no_implicit_prelude_2015`).
- A clash of two globs is an error in the Reference. From another package, with lints capped, rustc takes the first (`outside_two_globs_allowed`). Our "open" is safe. The reason on the page, "Rust that compiles has one", is not quite true. An unused clash is no error at all, so ploke may not refuse it.
- I found nothing in the 12 chapters on: 1 for a whole `use` (for a glob it says "importable entities", nothing for each namespace), 5 (hidden names, two globs, trait of the impl), 8, the built-in type in 11, and which of two `#[macro_use]` wins.
- Items of a block against `let`: only by an example.
- RFC 1560 is older than some rules and is not what rustc does today in each point. Do not use it alone.

## 4. Right in the design, but nowhere explained

- **Why "goes outwards only if the nearer scope is certainly empty":** it is rustc's `Undetermined`. Worth saying, since it is the most important line.
- **Why imports go in rounds:** a glob can bring a name that another import needs, also in a circle of modules (`import_glob_rounds`).
- **Wrong kind found:** if the nearest name is of the wrong kind (`x()` where `x` is a const number), rustc stops with an error and never looks further out. The page says "never answer in another namespace", not this.
- **The same item by several globs is one item,** and the most visible one counts (`two_globs_same`, `glob_same_item_vis`).
- **Hygiene of `macro_rules`:** variables, labels and `$crate` belong to the macro. Items do not, as the page says, and generic parameters do not either (`generic_hygiene`).

## 5. What the earlier reviews had that I missed

`reviews/design-names.md`:
- **Code for tests answers for normal code** (their finding 1): one `#[cfg(test)] fn run` is taken before a glob, in every kind of lookup. I had only row 7 of the page. `cfg` was not in my material, but this is more dangerous than most of my list.
- A procedural macro can also make hidden variables (`Span::mixed_site`). The Reference says "unhygienic".
- In a function the first glob with a certain answer ends the search, so a second one goes unseen. I had read that code and not noted it. I checked it now: bodies/names.rs:491-523.
- `include!` as a second way for code to come in; more flags than the page counts change the settings.

`reviews/design-items-in-code.md`: an inner item also runs by `Drop`, operators and `dyn`; "no other impl" needs all packages that may write one; closures count as parents in rustc.

I had, and they had not: 1 in general, 3, 5b, two traits by two globs, the trait of the `impl`, 6, 8, most of 9, 10, 11. Both had: 2, 4, 5a, the 2015 `use`, the built-in types.

## 6. What I did not read or check

- **Read in full before our design:** the 12 chapters of the Reference, the dev guide chapter, RFC 1560, the 10 files of rustc. My memory was condensed several times on the way. So I opened most of rustc's code a second time to judge it. Not a second time: `late.rs` 1935-2590 (lifetimes) and 2760-2850, `lib.rs` 1480-1560 (fields). Those lines rest on the first reading.
- **Not read, as agreed:** `diagnostics/`, `late/diagnostics.rs`, `check_unused.rs`, `rustdoc.rs`.
- **Our pages:** `design-names` and `design-items-in-code` in full. Only passages of `design-macros`, `design-body-macros`, `design-macros-wren`, `design-trait-resolution`, `design-shared-files`, `design-std`. A rule that I call missing may stand on a page that I did not open.
- **Reviews:** the two above and `outside-sources.md` in full. The others not.
- **ploke's code in full:** `unresolved.rs`, `outside.rs`, `traits_here.rs`, `module_tree.rs`, `module_files.rs`, `bodies/names.rs`, `bodies/walk.rs`, `parser/expand/names.rs`, `expand/scope.rs`, `impls/scopes.rs`. In parts: `type_resolution_v2.rs` 240-1199, `bodies.rs` 325-420, `impls/methods.rs`, `impls.rs`, `expand/bodies.rs`, `code_visitor.rs` 757-840, `code/lower.rs` (imports and patterns). Not: `path_resolver.rs`, `readings.rs`, `expand/mod.rs`, the visitor.
- **ploke was never run.** Each "code wrong" needs its program run through the check before somebody repairs it.
- **Not run:** `core` as a name in 2015 with `no_std`; 5c for a const.
- **Tests of rustc:** 316 that pass, all read. I did not run them, and I did not read those that must fail.

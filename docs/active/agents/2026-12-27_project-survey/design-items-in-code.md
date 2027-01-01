# Design: items written inside of functions

2026-12-30, branch `wren/m-bodymacros`. **Steps 1 and 2 are built, and step 3 for items that are written out (1 January 2027, see "As built"). What macro calls make in code, and modules in code, have no nodes yet.** Counted with a changed `count-calls` on `wren/m-runs` (`d44db6079`); the change is not kept.

```rust
fn go() { struct Lamp; impl Lamp { fn glow(&self) {} } Lamp.glow() }
```

## Three results first

1. **There was a wrong "clear".** `L::go()` was said to run `G::go`, and runs the hidden one:
   ```rust
   struct L; trait G { fn go(); } impl G for L { fn go() {} }
   fn never_called() { impl L { pub fn go() { door() } } }
   fn start() { L::go() }                 // clear, and opens the door
   ```
   The same with the impl in an inner block of `const _: () = { { .. } }`. `Impls::with_local_methods` was made for this: it took the names of such methods as doubts, and nobody called it. Now `Impls::new` reads the code itself. `x.go()` was "can't tell" only because types do not decide method calls in the check yet.
2. **99% of the method calls that end here need no node.** Of 20,210, 20,082 end at `__CALLSITE`, `META`, `NAME`, or a `let` made from them: the `static` and `const` that each `tracing::debug!(..)` puts into a block. Their types are written, and `Code` has them (`ItemKind::Value { ty, .. }`).
3. **ploke itself has no hidden impl for a type outside.** All 14 impls in its functions are for a type of the same body. Dependencies do have them.

## How many there are

| In ploke | outside of tests | in tests |
|---|---|---|
| bodies with items | 583 | 367 |
| const, static | 3,809 | 1,262 |
| fn | 160 | 159 |
| struct, enum, alias | 39 | 6 |
| impl (functions and others in them) | 12 (35) | 2 (3) |
| mod | 13 | 13 |
| extern crate | 0 | 27 |
| derives on them | 23 | 9 |
| same name in several blocks of one body | 525 | 170 |
| `x.name()` that ends at one of them | 14,676 of 139,385 | 5,534 of 97,425 |

At least 5,053 of these 5,502 come from macros, by their names: `tracing`, `lazy_static`, `tokio::select!`. At most 449 are written by hand. "Test" is a test function, a module with `cfg(test)`, or a file in `tests` or `benches`.

In 542 packages from Cargo's registry (those up to 6 MB with an indented `impl` in `src`, so not a sample of all): 2,952 impls in bodies, in 166 packages. 1,659 are for a type that is not of the body, by its first name: 1,595 in the value of a const (`bitflags`, `zerocopy`, `openssl`), 64 in functions and methods (`tokio-util`, `bincode`, `atomic-waker`).

## What rustc and rust-analyzer do

- **rustc: items as all others.** A block with an item or a macro call gets a module without a name (`build_reduced_graph.rs`, `block_needs_anonymous_module`), and names are looked up from the inner block to the outer one. Impls are collected from all items of the crate, wherever they stand (`inherent_impls.rs`, `hir_free_items`). So an impl counts for the whole crate.
- **IDs in rustc:** the path of definitions, where a function is a parent and a block is not. Equal names under one parent get a number (`disambiguator`, `definitions.rs`): `go::Lamp`, `go::Lamp#1`.
- **rustc warns** of an impl in a body when neither its type nor its trait is from there (`non_local_definitions`, on by default), "can create discrepancies in tooling".
- **rust-analyzer** has a `block_def_map` for each block. It takes impls for the whole crate only from `const _`. One in a function is seen only from inside of its block (`method_resolution.rs`, `for_each_crate_and_block`). That is our hole, accepted for an editor. We follow rustc.

## What is there

- `Code` has each item with name, generics, derives, fields, signature and code, and its block. Names lead to them (`LeadTo::InCode`), macro calls included.
- **Items directly in the block of a const or static are nodes already**: `Contains` from the module, `InitializerItem` from the const, the const as the parent in the ID, names by block. Deeper ones are not (F104).
- Missing in `Code`: visibility, attributes, docs, `cfg`, place of the whole item, hash. For a node all of it is needed, and the visitor makes it for other items.
- Missing after that: types as rows, impls in `Impls`, an own body (its calls count for the outer function today), and items in array lengths and values of enum variants, whose code is not read at all.

## Alternatives

| | A. Nodes like all others | B. Only in memory | C. Only doubts |
|---|---|---|---|
| Calls to them | known | known | open |
| Hidden impl | an impl like others, also from a dependency | known in its own package; from a stored dependency not | open |
| Deny list | the inner function is a target of its own | needs a second kind of target beside nodes | outer function answers |
| Search, app | can find `Lamp`; macro-made ones must be kept out | sees only the outer function, as today | as today |
| Tables | new rows, one new relation | none | none |
| Compared with rustc | item by item | only by calls | not |
| Cost | the most | types and impls need a second kind of ID everywhere | little |

**Proposal: A, in three steps**, each useful alone:

1. **Close the hole (C). Built** (`resolve/impls/in_code.rs`). It costs ploke no "clear". Where an impl of a trait for a type outside is really hidden, no missing impl of the package is certain any more: `rustix` and `reqwest` (through `bitflags!`), and `tokio` (its tests call macros of a package that was not read). The names of everything in impls in bodies become doubts, for `x.name()` and `L::name`. For a trait with a hidden impl, "no other impl" is no longer certain. This is needed without names too: a hidden `impl Marker for L` makes `impl<T: Marker> Act for T` count. It only turns "clear" into "can't tell".
2. **Types of const, static and fn from `Code`.** The 20,082 calls. It belongs to the inference, so to lane `runs`. How many are known after it I cannot say: the types are from `tracing`, so the next cause can be there.
3. **Nodes.** `InitializerItem` made general: any owner of code, any depth. Then the doubts of step 1 go away for what has a node.

B is not cheaper than A: `Ty::Item`, impls, rows of uses and the check all take node IDs.

## IDs

- **Made by the function of today**, with the owner of the body as parent (function, method, const, static), or the inner item for what is inside of it. The block is not in the ID, as in rustc.
- **Same name, kind and parent:** the first has no number, the next are `name#1`, `name#2`. `repeatable_node_id` does this for impls and `const _`.
- **No existing ID changes.** Items directly in the block of a const are numbered first, before deeper ones, also when those stand above. Written ones come before macro-made ones.

| Edit above it | What happens |
|---|---|
| code, or an item with another name | nothing |
| an item with the same name and kind, in the same body | the later ones move up one number: same IDs, other hashes, so they count as edited. Never a wrong link, since links are made again with the body |
| the outer function gets another name | all inside get new IDs, as methods do with their impl |

A new `debug!` above others moves their `__CALLSITE#n`. The number of the block in the ID would be worse: each new `{ }` would change all that follow.

## Rules

| # | Statement | Certain if | Otherwise | Example | Checked by |
|---|---|---|---|---|---|
| 1 | A name in a block is the item of the innermost block that has it | all macro calls of the blocks between are expanded | gap: a macro can make it | `{ struct A; { A } }` | `compare-rustc --bodies` |
| 2 | An impl in a body counts for the whole crate | always | - | the hole above | programs `hidden_*`, `--impls` |
| 3 | There is no other impl for this type | all code of the package is read, bodies and array lengths too | doubt, with the place that is not read | `[u8; { impl H for L {} 1 }]` | programs |
| 4 | An item in a body belongs to the package and module of the body, and to its protected place | always | - | inner `fn` in a protected file | unit test |
| 5 | The outer function runs an inner one only if it names it | the inner one has a node | its code counts for the outer one, as today | `fn go() { fn never() { door() } }` | MIR |
| 6 | Generics of the outer function do not hold inside | always (E0401) | - | `fn go<T>() { fn f<T>() {} }` | `--signatures` |
| 8 | A derive or attribute on an item in a body makes no impl for another type | its name leads to a macro that is known: one of `std`, or a line in `KnownMacro` or `ModelledDerive` for a published package, with no impl in its brackets | any impl of the package can be there, as for `name!` | `fn f() { #[derive(ext::Add)] struct Z; }` | programs `hidden_derive*`, `hidden_attr*` |
| 7 | Two items are the same only if parent, kind, name and number are | always | error while parsing | two `Lamp` in two blocks | ID tests, all packages |

**On rule 8** (2027-01-01, `parser/expand/bodies/makers.rs`). `Attribute::can_make_impl` starts as yes for each derive and each attribute that is none of rustc. Names are looked up once all calls in the body are expanded, and only a macro that is known for certain takes the yes away. So a place that nobody thought of stays open. Left open though rustc would know:
- an item in a `mod` inside of a body, as for `name!`;
- code that is only kept as text (array lengths, discriminants and arguments outside of bodies, the brackets of `thread_local!`): no name in it is looked up, so each derive there counts as unknown, `Debug` too;
- what a `cfg_attr` adds, unless it is on an item with a node, and a macro on a statement, which only nightly Rust takes;
- a known derive with a `{` in a text of its attributes, or a macro call in them.
- `ExpectedData`, `GenerateNodeInfo` and `CozoRow` on an item in a body: they make a second struct besides impls.

On a field, a variant, a parameter or an arm rustc calls no macro ("expected non-macro attribute, found attribute macro"), so an attribute there is none.

A macro that makes no impl can still make a *trait*, which the code beside it has in scope (`Attribute::can_make_trait`). That is a doubt for this code alone: rustc has no path to a trait in a body from outside of it. A macro that is known makes none, and neither does an attribute on a part of an item. An attribute of nightly Rust stays open.

## The judge

- `compare-rustc` leaves these items out: the saved lists do not have them. They are made from rustc's expanded source, which does, so reading bodies too is enough. The lists have to be recorded again for the pinned packages, with a mark for "in a body", so today's numbers stay comparable. That source has no numbers for equal names; they follow from the order.
- Numbers of macro-made items can differ from rustc's. Compare by parent, kind, name and count, and the place for written ones.
- For the hole: 95 programs in `tests/rustc_reach/hidden.txt`. Of the first 39, 5 were wrongly clear before step 1, none is now. 56 are for rule 8. One never opens its door and is "forbidden": the code of an inner function counts for the outer one until step 3.
- After step 3: every old ID is still there, in ploke and all packages.

## What changes in tables, in step 3

- A new relation `CodeItem` (owner to item). `InitializerItem` stays as it is.
- More rows for functions, structs, impls and so on. Uses of an inner function move from the outer one to it.
- `check-reach` counts more functions, so before and after are compared by ID, not by sums.

## As built

- A block whose items have nodes, or with such a block inside, has a number: `BlockKey { owner, number }`, where `owner` is the function, method or constant with the code. Number 0 is the block that is the value of a const or static. The number is in no ID.
- `CodeGraph::code_blocks` has for each of them the block around it, the module, the items, and the names that only macro calls have made (`others`). Only the resolver of the package itself reads it, so it is not stored.
- The tree of the code (`Code`) says in place of the item only its name and whether that is a type or a value: `ItemKind::InGraph`. The code and the attributes of the item are not part of the outer function any more.
- A name is looked up from the inner block to the outer one and then in the module (`ModuleNames`, `Scope::Block`). If a macro call in a block can have made the name, the answer is open and the lookup does not go on outside.
- What the code around an item asks (`#[cfg(test)]`, `#[test]`) holds for the item too. A `cfg` on a block between them is not noted on the item. Instead, if any part of the code depends on the build (`CodeBlock::in_one`), an impl in it is one that may not be there (`resolve/builds.rs`).
- A `cfg_attr` on an item in code is applied before the item gets its node (`cfg_attr::with_active`), as for an item in a module. One with a condition that cannot be read leaves the item unread. A macro of `rustversion` counts only by the path `::rustversion::..`, and is a macro that nobody knows otherwise.
- A part of the code that only the build script could bring is not read. If an impl can be in the text of that code, there can be any impl in the package (`in_code::leaves_out_impl`): `#[cfg(loud)] { impl Cup { .. } }`. `cfg_attr(a, cfg(b))` is read as `cfg(any(not(a), b))` if only the script could decide `a`, in modules too.
- `check-reach` names such an item by the code around it, as rustc does: `app::start::inner`. An impl for a type from elsewhere keeps the path of that type, `app::L::go`. An attribute macro on the function counts for the items in it too.
- Without nodes: what macro calls make, all in `mod m { .. }` inside of code, and `extern` blocks. All of it stays in `Code` as before.
- In the record of a package, the path of such an item is `m::{fn go}::Lamp`. No path in code can lead through it.
- Two items with one name and kind in the same block are numbered too, where the value of a const gave an error before. rustc refuses such code.

## Decided

1. Step 1 came first. Step 2 goes to `runs`. Step 3 settles about 130 calls after that, so it waits. Until then an item in a body is a gap with that cause.
2. Macro-made items in bodies (over 5,000) get nodes, but no embedding, and are not in search results.
3. A module in a function needs a path that cannot be that of another: `fn f` and `mod f` can stand side by side. It is `crate::{fn f}::m`, for new nodes only. The same would repair F103, but it changes the IDs of modules in const blocks, so those stay.
4. Whether the check should refuse an impl in a body for a type and trait from outside, as rustc's lint warns, belongs to question 29.

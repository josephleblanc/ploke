# Built-in derives (step M7): designs

Written before building. Read for it: `rustc_builtin_macros/src/deriving/` at the commit of the installed rustc
(1.101.0, `4fe83d837`), `ploke-mbe`, and sections 4 to 9 of the [macro plan](design-macros-wren.md).

## What has to come out

For each derive on a struct, enum or union: the impl with its trait, type, generics, bounds and method signatures, or the
reason why there is none. The next user is step S11, which puts the impls into the graph with an origin: the derive, and
the item it is on. A made item must never pass for text of a file.

## Designs

**A. Tokens, as from `macro_rules!`. Chosen.** `ploke-mbe` reads the item from tokens and gives the tokens of each impl.
These go through the reader that also takes source and expansions.
- What is copied from the item (parameters, bounds, predicates, types) keeps its origin. What the derive adds has none.
  So `InCall::find` refuses every such impl at its first token, with no new rule.
- One form for all editions. ploke reads files of edition 2015 with `syn` 1, so a design on `syn` types needs two versions.
- `$crate` names the trait of `core`, whatever `core` means in the scope.
- Loses: the item is read once more, and which trait it is has to stand beside the tokens to be known without reading them.

**B. A description: trait, parameters, bounds, predicates, method signatures as Rust types.** Lighter, and nearest to what
rust-analyzer does now (from memory), which wants few syntax trees in its cache.
- Loses: a second way from types and bounds to nodes and IDs, beside the visitor. Each change to type nodes has to be made
  in both, and an impl from a derive could get other type IDs than the same impl written by hand.

**C. `syn::ItemImpl` values.** No printing and reading.
- Loses: its spans are places in the file of the item, so a joined span looks like text of the file and is wrong: the
  fault that the token form was made to rule out. It cannot leave its thread, and does not fit edition 2015.

**D. Write the derives as `macro_rules!` and expand those.** No new code for output.
- Loses: rules cannot tell `T::Item` in a field from other types, nor `packed`, nor `#[default]`. The bounds, which are the
  point, would need code all the same.

## Where

A module of `ploke-mbe`. Only this crate can make tokens, because `syn` must be able to read every one. A crate of its own
would have to open that.

## Bodies: left out

Each method has an empty body, `{}`, and the documentation of the type says so.
- ADR-024 keeps bodies out of the graph, so nothing would read them.
- The header is Rust: other impls depend on it. The body is not: it changes between releases of rustc (`debug_tuple_field1_finish`,
  order of comparison), and would have to follow.
- The call graph (task 7) needs which functions such a method calls. That is the same method of each field's type, and
  follows from the trait and the fields without a body.

## What the caller decides

- **Which macro a name means.** `Debug` may be another package's. The caller looks up each path of the list. A path that is
  no built-in derive comes back as `NotBuiltIn`, in its place in the list.
- **`cfg`.** rustc removes fields, variants and parameters with a false `cfg` before a derive sees them, and this changes the
  bounds. The caller answers each condition.

## What rustc adds for itself

`StructuralPartialEq` and `TrivialClone` are made too and marked as internal, so that the answer to question 5 of the plan
(store or name them) stays open.

## Result

Checked against rustc 1.101.0, impl by impl as tokens, with header, attributes and signatures:

| Check | Result |
|---|---|
| `tests/rustc/derives.rs`, 55 types with the forms known | all 198 impls equal |
| `tests/rustc/derives_rejected.rs` | the 29 errors of rustc, at the same lines |
| 47 downloaded packages with built-in derives, default features | 19,960 of 20,320 impls equal, none too many. The other 360 are on `InternalBitFlags`, from a macro of the package `bitflags`, whose source the check leaves as it is |
| The items under `derive` in `tests/rustc_items` (1,295) | the same number in each of the 12 packages, but for one more in `hyper`, in a function, which the list leaves out. So the 1,253 that ploke lacks are covered |
| 938 packages, types in files and in expansions, every `cfg` taken as true | 66,532 types, 291,757 impls, 5 refusals. 4 are for other macros of the same name or syntax of their own, 1 is `derive_const` |

3.0 s for all types of the 938 packages in a release build, on one thread, with reading those without a derive.

## For step S11

- Take the tokens of an item with `part_tokens`. The range of `token_range` can lack one end of an invisible group, and is
  then refused as unbalanced.
- Look up each path first. `Debug` of `derive_more` and that of `std` have the same name.
- The conditions of the item (`cfg`) hold for its impls too, and those of a `cfg_attr` around the derive. They are not in the
  tokens of the impl.
- `CrateName` for `core` must be a name that no code has, as for other packages.
- Methods have the body `{}`. No tool may show that as code of the package.
- Equal predicates are repeated, as in rustc: one for each field that names `T::Item`.
- Attribute macros above a derive can change the item before the derive sees it. ploke does not run them, so there the impls
  are those of the item as it is written.
- rustc checks more after expansion, such as the fields of a `Copy` type and two impls of one trait. An impl made here does not
  prove that the code compiles.

# Design: what the code of built-in derives runs

2026-12-30, lane `derived`, branch `wren/m-derived`. Steps 1 and 2 are built: `ploke-mbe` writes the code, and nothing asks for it yet. The numbers are from a prototype (branch `wren/m-derived-probe`, not to be merged).

ploke has the impls and methods of `#[derive(Clone, ..)]`, and each method says "gap: made by a derive". So `lamp.clone()` ends there, and nobody sees that `Glass::clone`, written by
hand, opens a file. ploke's workspace has 12,634 such methods.

## The way: write the code as rustc does

`ploke-mbe` makes the text of each impl already, with `{ /* by the compiler */ }` as the body. It writes the body too, and that goes the way of all code: read, lowered, looked up, stored in
the `body` row that is there today for the gap. Nothing that reads the graph needs to know about derives.

```rust
fn clone(&self) -> Self { Lamp { a: ::core::clone::Clone::clone(&self.a), b: ::core::clone::Clone::clone(&self.b) } }
```

New in `DeriveItem`: variants, fields, and what other derives the item has. New file `derive/body.rs`, about 400 lines in the prototype. For the 55 types of `tests/rustc/derives.rs` **the prototype's bodies equal
rustc's, word for word** (expected text: `derives_<release>.txt`), except for `let _: AssertParamIsClone<u8>;`, which runs nothing and is left out.

## Compared with other ways

| | |
|---|---|
| **A. rustc's text** (chosen) | One description, compared with rustc by text. Which impl `Clone::clone(&self.a)` means needs the type of `self.a`, so it waits for lane `calls` |
| **B. From the fields, when asked** | Stores nothing. But types, drops, closures, "handed over" and `check-reach` each work on the tree of a body, so each needs a second version for derives. The way back, "who runs `Glass::clone`?", has to go through all derives |
| **C. From the fields, when stored** | As B, but with links in the row. The same rows as D, still no tree |
| **D. Text with types:** `<Glass as ::core::clone::Clone>::clone(&self.a)` | Can be looked up today: 7,037 of the 12,634 methods have no gap. But it saves no wait, see below, costs more, and is no longer rustc's text |

Median of 4 runs (D: best of 3), whole workspace (45,462 bodies), release build, 4 threads:

| | now | A | D |
|---|---|---|---|
| Rows | 1,534,860 | +12,597 (0.8%), all in `body_user` | +41,148 (2.7%) |
| Saved file | 399.9 MB | +10.0 MB (2.5%) | +25.4 MB |
| Memory after parsing | 679 MB | +82 MB (12%) | +110 MB |
| Peak | 1,242 MB | +98 MB | +180 MB |
| Parsing | 6.7 s | +0.3 s | about +1 s |
| Looking up what code names | 3.2 s | +0.0 s | +6 s |
| Storing, with that lookup | 11.9 s | +1.0 s | +7 s |

B costs nothing here, and has the extra lookups of D (6 s for all) at the questions. A has 258,354 expressions, 26% more than now: lane `calls` has to count on them.

**Why D is not worth it now:** with A or D, `check-reach` finds 336 derived methods clear that were open, D one more, of about 12,500 (without tests). The others wait for the same things as written code: types, `std`, drops. Once `calls` is there, A gives what D gives.

## What runs that is not a field's own method

Read in `rustc_builtin_macros/src/deriving` (1.101) and in what rustc prints for a file with all cases.

| Case | What rustc writes, and what follows |
|---|---|
| `Clone` on a `Copy` type | `*self`: nothing of the fields runs. **Only without type parameters, and only if `Copy` is in the same `#[derive]` or an earlier one.** `#[derive(Clone)] #[derive(Copy)]` runs each field's `clone` |
| `PartialOrd` beside `Ord` | `Some(Ord::cmp(self, other))`: the fields' `cmp`, not their `partial_cmp`. The same condition as above. An `Ord` written by hand is not used |
| `PartialEq` | `self.a == other.a`; first the fields with a number, `bool`, `char` or `()`, but not `usize` and `isize`. An operator, so lane `runs` answers it |
| `Debug` | Each field goes to `Formatter` as `&dyn Debug`. Its `fmt` runs, but the text does not call it: this is a value handed over, and needs the conversion to `dyn` from `calls`. The writer behind the `Formatter` is chosen by whoever made it |
| `Hash` | `state` is an `__H: Hasher` of the caller, whose `write` runs. An ordinary type parameter |
| Enums | `discriminant_value(self)`, a function of the compiler that runs nothing of ours. It gives an `isize`, or the number of `#[repr]`, whose `==`, `cmp` and `hash` are `std`'s |
| `#[repr(packed)]` | `&{ self.a }`, a copy: rustc demands `Copy`, so nothing is dropped |
| `Default` | Each field's `default`; for an enum the `#[default]` variant, which runs nothing |
| `Eq`, `Copy`; unions; an enum without variants | No code that runs; `*self`; `match *self {}` |
| `Shelf<T>` | `T`'s `clone`, chosen by the caller, as in written code. `PhantomData<T>` calls the `clone` of `std`, which has no `T: Clone` |
| A `clone` that panics | The fields made before it are dropped. Lane `runs` finds this in the tree without a special case, by its rules; not tried |

## Three traps

1. **`fmt` would look complete.** In the prototype all links of a derived `fmt` are known, while `Glass::fmt` is in no row. So `Debug` keeps the gap `Derived` until `calls` stores values that are handed over as `dyn`. For the
   others the open part shows, as "any impl of `Clone`".
2. **Derives of packages look the same.** 4,241 methods of `serde` and `thiserror` impls have an empty body too, and the check for "derived" does not tell them apart. In the first prototype 139 of them came out "clear", which is false. They keep the gap. A test for that comes first.
3. **`Clone::clone(x)` is not understood today**, in written code either: for a trait of `std` the lookup takes `Clone` for a type, and gives a gap that names unrelated items. With derived code there would be 18,066 of these, and lookups take 2 s
   longer. The fix is small (a list of the traits of `std`), in `names.rs`, which belongs to `calls`. `::core::..` also needs `fa1638539` of `bodymacros`.

## Derives on items inside of functions

16 in the workspace. Today they add nothing and no gap: `fn derive` in `walk.rs` takes the fields' types as enough. That is hidden only because items in code are a gap for other reasons, so **it has to be a gap first**. Later the impl goes into the
items of the block, like items that a macro makes there: a derive is one more pending call of `bodymacros`.

## Tools, search, updates

- `method.body` stays empty: no text for edits, search or vectors. Tools know these items by their call and show the derive in the file. Places in the `body` row count in the made text (`macro_call.made_text`, stored already), as for functions that a macro makes.
- "Used by" gets longer: a variant is named by up to six derived methods. Tools list users that a derive made after the others, by one line for each derive.
- The hash of a derived method changes when a field changes, since its text does. That is right: it does something else now. IDs stay.

## rust-analyzer

It has the text of every derive (`hir-expand/src/builtin/derive_macro.rs`), in its own form (`a.clone()`, `debug_struct("Lamp").field(..)`), which runs other functions than rustc's. The built-in ones are not really expanded: only the header is worked out, "to save time
and memory" (`hir-def/src/builtin_derive.rs`). An editor needs no more; a check of what runs does.

## How it is judged

1. `derives.rs` compares bodies too, and gets the cases above that it lacks (`#[repr(u8)]`, more than 5 fields, `PartialOrd` before `Ord`).
2. Done for 141 packages (instead of the 47 used for the headers), against `-Zunpretty=expanded`: 22,972 impls equal, 116 not. Of these, 105 are not made (`object`, `gimli`: `core` is also the name of a package there that is not on disk, a gap with that text), 8 are on an enum that a procedural macro makes (`json5`), and 3 have one field more (`#[cfg(test)]`, `regex-automata`). It found a mistake that the single types did not show: `usize` and `isize` do not count as numbers. The command, `compare-rustc --derived`, comes with step 3, since only then the code is in the graph.
3. `check-reach --programs`: a door behind each trait's field method, one behind each condition in the table, one in a local type. `--mir` for derived methods: each call that rustc has must be there.
4. `read-packages` before and after. The prototype: 939 packages, none lost, no ID changed, no row gone, 55,277 methods with code, 56,064 new rows in `body_user`, the same time.

**Other releases of rustc write other code**, and it can run other functions of ours (`PartialOrd` does not always go through `Ord`). So for a toolchain that was not compared, derived methods keep the gap, with the release in its text. `COMPARED` in `derive/body.rs` lists the releases, and each has its `derives_<release>.txt`: `make.sh` makes it, and the test compares. Without a `ComparedRustc` nobody gets the code from `ploke-mbe`.

## Resolved, open, missed

- **Resolved by this lane:** the code of all built-in derives on items in files and in what macros make.
- **Open, with a cause:** derives of packages; `fmt` until `calls`; which impl is meant, until `calls`; derives in functions, until `bodymacros`; `#[derive_const]`; default values of fields (nightly).
- **Missed:** none known.

**In steps:** (1) the gap for derives in functions, and the test for package derives; (2) bodies in `ploke-mbe` with the comparison; (3) let them through, `FORMATS` gets a line; (4) `check-reach` reads them; (5) `fmt` and local types, after `calls` and `bodymacros`.

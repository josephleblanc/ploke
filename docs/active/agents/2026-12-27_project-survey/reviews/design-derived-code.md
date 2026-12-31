# Review: design-derived-code.md

Code read at `926048849` (`wren/m-all`). What ploke does is **read, not run**. rustc is 1.101.0; programs are in `reviews/work-macros/t/`.

## 1. In short

- The design is sound: write rustc's text, compare it with rustc's text for each release, keep a gap for any other release.
- I went through each case (bounds, `packed`, enums, `Copy` and `Ord` beside, order of fields) in rustc's source and found no wrong one.
- **One hole must be closed before step 4 (`check-reach` reads the bodies):** an attribute macro above a derive can add fields, values or derives. ploke stores the code for the written item as certain. Then a wrong "clear" is possible.
- "Missed: none known" (line 105) has to name this.

## 2. Findings

### 1. An attribute macro above the derive can add to the item, and the derived code stays "known" (kind 1 once step 4 is built, nothing is cleared by it today)

**What is wrong.** `Beside::of_each` (`expand/beside.rs`) looks at the other derives, and not at attribute macros. The body is made from the written item and gets `DerivedCode::Known`, without a gap.
**Smallest case** (`t/more/f2.rs`). `Wild` has a `Clone` written by hand, which is the door.
```rust
#[pm::add_field] #[derive(Clone, Default)] struct Lamp;     // the macro makes: struct Lamp(pub Wild);
#[pm::add_value] #[derive(Clone)] enum State { Off }        // the macro makes: enum State { Off, On(Wild) }
```
rustc runs `Wild::clone` and `Wild::default`. ploke's stored bodies have no field and no call, so there is nothing in them that could be open.
**A second form** (`t/more/o.rs`). The macro adds `#[derive(Ord)]` in front of `#[derive(PartialOrd)]`. Then `partial_cmp` runs the field's `cmp`; ploke has the field's `partial_cmp`. (An added `Copy` only makes ploke say too much, `t/more/c.rs`.)
**What is covered already.** If the macro only changes the *type* of a written field (`t/at/above.rs`, and below the derive too), ploke is right to stay open: `Links::changed` (`resolve/impls/lower.rs`) opens the type of each field of such an item, so `Clone::clone(&self.g)` has no known receiver. An attribute on the *module* is covered too, `reach/stored.rs` collects it on the way up. A macro *below* the derive cannot add a field: rustc refused that program.
**What stops it today.** `check-reach` counts each derived method as open (`Reason::Derived`). After step 4 nothing does: `stored.rs` collects the attribute mark from the method, its impl and the modules around. The attribute is on the **struct**, and the derived impl stands beside it.
**How sure.** rustc ran the programs; ploke read in the code.
**Known in part:** `design-derives-wren.md` says "there the impls are those of the item as it is written". That was decided for headers. R21 in `protection-gaps` covers what other code reads from such an item, and impls that such a macro makes, but not the bodies of the derives below it.
**Rule.** *What is worked out from an item is at most as certain as the item.* `Links::changed` follows this rule for types. The code of a derive needs the same: with an attribute macro that was not expanded above it on the item, it gets a value such as `DerivedCode::OtherItem`, and no text. rust-analyzer drops its shortcut for built-in derives in this case: "unfortunately we cannot use them due to the attribute" (`hir-def/src/nameres/collector.rs`).

### 2. The proof has a side that is not looked at (a claim without proof, kind 1 if it hides something)

The comparison of 22,961 impls proves the *text*. Which function `Clone::clone(&self.g)` means is answered later, by the types. The test that would show it is point 3 of "How it is judged": `--mir` for derived methods, "not run yet". Step 4 should wait for it, not only for finding 1.

### Looked for and not found

| Case | Result |
|---|---|
| `#[cfg_attr(test, derive(Copy))]` beside `Clone` | Not counted as beside (`includes_without_tests`): the longer code stays. Right |
| `#[cfg(test)]` on a field | One field more: more open, never less |
| Derives in an earlier or later `#[derive]`, twice the same | As `resolve_derives` and `has_derive_copy` |
| `Copy` or `Ord` by hand, or by another name | By hand does not count, as in rustc. Unknown name: a gap where the text would differ |
| `packed` with parameters | `T: Copy` is added, as `needs_copy_as_bound_if_packed` |
| Enum without values, one value, values without fields, `#[repr(u8)]` | As in `generic/mod.rs` |
| Item with macros in the types of its fields | Derives wait for them |
| Another toolchain | Gap, and in `inputs_hash`, so an update of rustc leads to a new parse. Good |
| Package named `core` | Gap (`::core::` would mean the wrong one) |
| An edit of a field | The hash of the derived method changes. Right |

## 3. Contradictions

| Here | There |
|---|---|
| Line 105 "Missed: none known" | `design-derives-wren.md`, on items with attribute macros |
| Line 10 "It writes the body too, and that goes the way of all code" | Not for attribute macros: written code under one is open in `check-reach`, the derived code of such an item has no mark |
| Line 74 "Today they add nothing and no gap" (derives in functions) | Step 1 of the same page is done and gives the gap. Only the sentence is old |

## 4. Departures from rustc

| What | rustc | ploke | Chosen? Why | Gain | Cost | Verdict |
|---|---|---|---|---|---|---|
| Input of a derive | The item as it is after the attribute macros above it (`expand.rs`, `take_first_attr`, `fully_expand_fragment`) | The written item | Happened: made for headers | No foreign code is run | Finding 1 | **change**: no known text under such a macro |
| When derives run | At once, in the queue; the derives before the calls in the result | Last, side by side | Chosen: they define no macros | Time | None: all names are known by then | keep |
| Beside: `Copy`, `Ord` | Flags at the item's place (`has_derive_copy`) | `Beside`, by lookup | Chosen | – | None; unknown is a third answer | keep |
| `AssertParamIs*`, the hidden method of `Eq` | Written | Left out | Chosen: run nothing | 1 method less for each `Eq` | A named difference in the comparison | keep |
| `StructuralPartialEq`, `TrivialClone` | Extra impls | Left out | Chosen: inside of the compiler | Fewer rows | `TrivialClone` makes `std` copy slices without calling `clone`. ploke then says more, never less | keep |
| `fmt` | Calls `Formatter::debug_struct_*` with `&dyn Debug` | The same text, but with a gap | Chosen until values handed over are stored | No false "clear" | A third of the methods stays open | keep until then |
| One release of rustc | The compiler is the release | `STANDARD_RELEASE`; else a gap | Chosen: another text runs other functions | Honest | All derived methods are open after `rustup update`, until `make.sh` is run | keep |
| Derives of packages | Run | Gap | Chosen | Safe | Stays open | keep |
| `CoercePointee`, `ConstParamTy`, `From`, `Reborrow` | Built in, unstable | Not made | Chosen | – | None for stable code | keep |

**A simpler design?** Way D (text with types) costs more and leaves rustc's text. Way B needs a second version of each reader. I agree with A.

## 5. Sources

**In full:** the page; `design-derives-wren`; Reference `attributes/derive`, `procedural-macros`; dev guide `macro-expansion`; rustc `rustc_builtin_macros/src/derive.rs`, `deriving/{mod, clone, copy, debug, default, eq, hash, ord, partial_eq, partial_ord, generic/mod}.rs`, `rustc_resolve/src/macros.rs`, `rustc_expand/src/config.rs`; ploke `ploke-mbe/src/derive.rs`, `derive/{body, make, read, search}.rs`, `expand/{beside, attributes}.rs`.
**Only these parts:** rustc `expand.rs` (1-1330 and 2010-2560); rust-analyzer `collector.rs` (1190-1860), `builtin/derive_macro.rs` (1-330 of 1,656); ploke `expand/mod.rs` (the part on derives), `visitor/cfg_attr.rs` (1-200), `xtask/src/reach/stored.rs` (the parts on attributes and derives).
**Not read:** `deriving/{coerce_pointee, const_param_ty, from, reborrow}.rs` (unstable); rust-analyzer `hir-def/src/builtin_derive.rs`; the bodies file `derives_<release>.txt`; the numbers of the page were not measured again.

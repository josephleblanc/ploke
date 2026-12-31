# Review: design-reach-tree.md

2026-12-31. Programs: `reviews/unwritten-programs/` (`branch.rs`, `meet.rs`, `imported.rs`, `lubfn.rs`), compiled and run with rustc 1.101.0. What ploke would answer is read in `wren/m-all` (`xtask/src/reach/tree.rs`, `stored.rs`, `source.rs`), not run.

## In short

- The plan is sound: one tree, one walk, places by ID, no kind of code left out in silence. I found no kind of written code that the walk misses.
- **One wrong "clear" in what is built (finding 1):** a conversion in a branch of `if` or `match` is not asked for. rustc runs our `deref` there.
- The safeguard "each expression was visited" cannot find this: the branch *is* visited, only the question is not asked.
- Before step 2: repair finding 1, and fix the order in which the old rules go (finding 3).

## Findings

### Wrong "clear"

**1. Conversions where several values meet.** (rustc ran it; ploke's side read in the code)

```rust
fn if_typed(c: bool, lamp: &Lamp)   { let _s: &str = if c { "x" } else { lamp }; }
fn if_untyped(c: bool, lamp: &Lamp) { let _s = if c { "x" } else { lamp }; }
```

`Lamp: Deref<Target = str>`. Both run `Lamp::deref`. ploke has no gap in either, for two separate reasons:
- *With a type:* `joined` makes `Plain` out of `NumberRef` and `Reference`. `adjusted` takes `Plain` as "cannot be converted". But `Plain` was defined as "it has no `Drop`. Its operators are not known". It says nothing about conversions.
- *Without a type:* `binding` calls `adjusted` only if a type is written. rustc needs none: the first branch gives the type for the second.

The same happens in these places, all run by rustc:

| Case in the programs | Why ploke is silent |
|---|---|
| `take(if c { "x" } else { lamp })` (`if_argument`) | `joined` gives `Plain` |
| `match c { 0 => "x", 1 => "y", _ => lamp }` without a type | no question |
| `if c { lamp } else { "x" }` (`if_untyped_first`) | no question; rustc converts the *earlier* branch afterwards |
| `'a: { if c { break 'a "x"; } lamp }` without a type (`label`) | the `break` is asked, the end of the block is not |
| `if c { calm } else { lamp }`, both `&` to types of ours (`meet.rs`) | no question |

A field of a struct and the right side of an assignment go the same way as an argument (argument, not run). So does a later `s = lamp` if `s` got its `Plain` from a branch.

Right today: parts of arrays and tuples, `break` with a value, `return`, the end of a function or closure. Each value is asked for itself there.

- **What follows:** the function with the branch is clear and runs a door in `deref`. `deref` itself is a piece and is refused if it is in editable code. So the hole is open where `deref` is in protected or outside code, and each answer about a single function is wrong.
- `tests/rustc_reach` has no such program: `fool.txt` has conversions in `let`, argument, `return`, field, `Some(..)` and arrays, none in a branch.
- **Rule:** *each expression whose value goes to a place that others can also fill is a conversion place, with or without a written type.* rustc has one list for it, `CoerceMany`: branches of `if` and `match`, parts of an array, `break` with a value, the end of a labelled block, all `return`s of a function or closure. In `tree.rs`: ask each branch itself, for every use and not only for `Returned`; and `joined` of two kinds of reference is `Reference`, never `Plain`.
- The same places turn functions into pointers: `if c { a } else { door }` makes `fn()` of both without any type (`lubfn.rs`, MIR: two `ReifyFnPointer`). [Calls through values](design-calls-through-values.md) needs these as members of a group.

**2. `main` under another name.** (rustc ran it: `imported.rs`; ploke's side read in the code)
`use inner::begin as main;` is stable Rust (Reference, `crate.main.import`). If `begin` gives an `Err`, `std` prints it with our `Debug`. `stored.rs` puts the gap `Termination::report` only on a function *named* `main` in the root module. Here there is none, and `begin` can be clear.
- Small: our `Debug` is a piece of its own. It matters if it is protected or generated.
- **Rule:** the start of the program is what the name `main` in the root module *leads to*.

### Stays open, or dangerous later

**3. The order in which gaps go.** (read in the code)
The arguments of `x.go(&lamp)` are never asked for conversions (`tree.rs`, `Expr::MethodCall`: `self.all(&call.args, Moved)`). rustc runs `Lamp::deref` in `s.push_str(lamp)` (`method_argument`). Today the gap "method" covers it, and a comment at calls says so: "Who is not known can have any parameters. That is a part of the gap for the call."
- Step 2 replaces "one kind of site after another". If methods get their answer before conversions, the cover is gone: wrong "clear".
- A gap that covers others: a method call covers the conversions of its arguments and of its receiver. An unknown callee covers those of its arguments. A macro call covers all in it.
- **Rule:** a gap that stands for several questions may go only when each of them has an answer of its own. Write the list down, with a program for each line.

**4. "Visited" is not "asked".** (argument)
The check at the end proves that no expression was passed over. The expressions of findings 1 and 3 were all visited. With types there is a stronger one: *each expression has exactly one note about its value*: converted (from, to), not converted (why), or gap. A place without a note is a fault in ploke. rustc has this form: `adjustments` is a table by expression, and `writeback` goes over all of them.
- So conversions should be in the list of sites after all, as "value of expression E arrives at a place". *Where* they can stand follows from the syntax alone (the Reference has the list, "Coercion sites" and "Least upper bound coercions"). Only *whether* one happens needs types.

### Sound

- Two readers side by side, compared gap by gap, is the right judge for step 1. It could not find finding 1: by the page all old rules stay, so both readers are silent there (not checked in the old reader).
- Code under a `cfg` as a gap `left-out` is safer than a guess about the profile.
- `given` values: "counts only if something that is kept can run code" fits rustc. In 1.101.0 the value is not dropped even then (`given.rs`): it is lost. The page names too much, never too little.
- "All that fit count" for several parts at one place can only add.

## Contradictions

| One place | The other |
|---|---|
| "A conversion .. is not a site: where one stands depends on types" (line 40) | `design-inference.md`, rows 5 and 6: the places are a list by syntax. The Reference says the same |
| `Known::Plain`: "It has no `Drop`. Its operators are not known" (`source.rs`) | `adjusted` in `tree.rs`: "`&u8` and numbers have no `Deref` of ours", and `Plain` is let through with them |
| "what is given to the caller counts only if something that is kept can run code" (line 43) | `design-runs-of-types.md`, line 107: never counted. `design-runs-compared.md`, line 23, decides for this page |

## Departures from rustc

| rustc | ploke | Chosen? | Reason, gain | Cost | Verdict |
|---|---|---|---|---|---|
| Adjustments stored for every expression (`fn_ctxt/_impl.rs`, `apply_adjustments`; `writeback.rs`) | Places named by rules in the reader, until types are there | chosen, for a time | Step 1 needed no types | Findings 1 and 3: each place that is forgotten is silent | **change**: a note for each expression |
| Branches are joined with `CoerceMany` (`coercion.rs`, `coerce_inner`, `try_find_coercion_lub`); an earlier branch can still be converted | Branches are joined by a small table of kinds | happened | none | Finding 1 | **change** |
| THIR and MIR: hidden calls become calls (`rustc_mir_build/src/thir/cx/expr.rs`, `builder/`) | The tree as written, with a list of sites | chosen | Works before a child compiles, one small walk | Order, scopes and moves are not there | keep |
| One `cfg` for each build | Code that is off is listed as a gap | chosen | Safe while the profile is not pinned | More open pieces | keep |
| Start of the program by resolution (`main` may be an import) | By the name `main` | happened | none | Finding 2 | **change** |

## Sources

- Our pages: this page in full. `design-check-reach.md`, `design-inference.md`, `design-types-in-code.md`: nearly all, very long lines were cut. `design-runs-compared.md`: in full.
- Our code: `bodies/sites.rs`, `bodies/dropped.rs`, `reach/tree.rs`: in full. `stored.rs`, `source.rs`: only the parts on methods, gaps, `main` and `Known`. `spread.rs`, `mir.rs`, `builds.rs`: not read.
- Reference: `type-coercions.md`, `match-expr.md`, `method-call-expr.md`, `array-expr.md`, `loop-expr.md`: in full, link lines left out. `crates-and-source-files.md`: only the part on `main`.
- Dev guide: `thir.md`, `mir/construction.md`, `mir/index.md`, `hir/lowering.md`: in full.
- rustc: `coercion.rs`: only `coerce`, `coerce_to_ref`, `coerce_unsized`, `try_find_coercion_lub`, `coerce_inner` up to its error messages. `adjustment.rs`: in full. `fn_ctxt/_impl.rs`: only the end of `apply_adjustments`. `thir/cx/expr.rs` and `writeback.rs`: not read, named from the other pages.

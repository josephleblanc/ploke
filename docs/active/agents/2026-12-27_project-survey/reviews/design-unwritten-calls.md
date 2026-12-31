# Review: design-unwritten-calls.md

2026-12-31. Programs: `reviews/unwritten-programs/` (`branch.rs`, `drops.rs`, `unsize.rs`, `start.rs`, `given.rs`, `vecs.rs`, `lubfn.rs`), compiled and run with rustc 1.101.0. ploke's side is read in the page and in `wren/m-all`, not run.

## In short

- The main idea is right and is rustc's: conversions, steps of `*` and operators are decided *while* types are worked out, the impl and the drops at the end.
- The table is nearly complete against what rustc writes into MIR. Missing: places where several values meet (row 2), most ways to write to a place (row 4), formatting, and panics.
- **"It can name too much, never too little" (drops, line 34) is false.** The old value of an assignment can have another type than the new one (finding 1).
- Before step 1 correct rows 2 and 4, before step 4 the old value.

## Findings

### Wrong "clear", if it is built as written

**1. The old value of an assignment.** (rustc ran it: `drops.rs`, `set` and `set_pair`)

```rust
struct Room { shape: Box<dyn Shape> }
fn set(&mut self, new: Box<Quiet>)            { self.shape = new }     // drops a `Loud`
fn set_pair(&mut self, pair: (Box<Quiet>, u8)) { self.shape = pair.0 }  // the same
```

The page takes drops from `BodyReport::values`. That list has no entry for the place `self.shape`. Its comment gives the reason: "the old value that `x = new` drops has the type of `new`". That holds only if nothing is converted. Here `new` is a `Box<Quiet>`. A local name is not listed as a value either, so `dyn Shape` appears nowhere, and `Loud::drop` is missed.
- With `self.shape = Box::new(Quiet)` it is right by luck: the expression is listed with its type *after* the conversion.
- `tree.rs` has it right today (gap "the old value"). So step 5 would turn a gap into a wrong "clear".
- `design-runs-of-types.md` (line 98 and following) has the right rule: "each with its type", also for a place that is in no local.
- **Rule:** an assignment drops a value of the type of the *place*. rustc: `stmt_expr`, `ExprKind::Assign`, asks `lhs_expr.ty.needs_drop`, then `build_drop_and_replace`. One more kind in `CodeValue`: `Replaced(ExprId)`. The same for each part of `(a, self.b) = pair`.

**2. Row 2 has one kind of conversion place, rustc has two.** (rustc ran it: `branch.rs`, `lubfn.rs`)
"Its type and the expected one" is the case where the place has a type. If several values meet, there may be no expected type: `let s = if c { "x" } else { lamp };` runs `Lamp::deref`, and `if c { a } else { door }` makes function pointers.
- "Decided in order" is not enough either. In `if c { lamp } else { "x" }` the *first* branch is converted when the second one is read. A note that is already written must be able to change.
- `design-inference.md`, row 6, has this rule ("Several into one"). So the notes come out right if they are made there. But the judge of step 2 names only "all `coercion_*` programs", and none has a branch.
- In what is built today this is a real hole: see finding 1 of the review of [design-reach-tree](design-reach-tree.md).
- **Rule:** a second line for row 2: branches, parts of arrays, `break` with a value, ends of labelled blocks, all `return`s. Known first: the type of the values so far.

**3. Row 4 names three ways to write to a place. There are more.** (rustc ran each: `branch.rs`)
For a `Guard` with `Deref` and `DerefMut`, all of these run `deref_mut`:

| Written | rustc |
|---|---|
| `g.y += 1` | the operator borrows its left side with `&mut` |
| `let Pair { ref mut x, .. } = *g;` and the same in `match *g` | `checks.rs` 1190, `_match.rs` 511: `Needs::maybe_mut_place` |
| `&raw mut g.y` | `expr.rs` 512 |
| `g.x.push('a')`, `g.y = 2` in a closure | as outside of it; the capture follows |
| a conversion that borrows with `&mut` (read, not run) | `apply_adjustments`, `autoborrow_mut` |

By the row as written ploke would say `deref`. If only `deref_mut` opens a door, the answer is wrong "clear".
- **Rule:** the two places of rustc, not a list by syntax: (a) an expression that is read with "must be writable" (`Needs::MutPlace`: `&mut`, `&raw mut`, left side of `=`, a pattern with a *written* `ref mut`), and (b) each automatic borrow with `&mut`. From there back through fields, `[]` and `*` (`convert_place_derefs_to_mutable`). Where the type has no `DerefMut`, rustc keeps `deref`.
- As a safe start: count both `deref` and `deref_mut` for each step.

### Wrong elsewhere

**4. "If one is still unknown, rustc makes them equal and nothing runs" is too strong.** (rustc ran it: `unsize.rs`)

```rust
let x = Default::default(); let s: &dyn Shape = &x; let _y: &Lamp = &x; s.go();
```

At the conversion the type behind `&` is unknown. rustc converts all the same, because the target is `dyn` (`coerce_unsized_old_solver`: "have sized infer"). It learns later that it is a `Lamp`.
- If ploke makes them equal, `x` becomes `dyn Shape`. That contradicts `&Lamp` later: a fault or a wrong type. The conversion to `dyn` is not noted, so the group of `Shape` in [calls through values](design-calls-through-values.md) lacks a member.
- `design-inference.md`, R3, speaks of *heads*, which is right.
- **Rule:** equal if the *head* of one side is open. If the target is behind a pointer and is `dyn`, and only the source type behind the pointer is open, it is a conversion whose source is filled in at the end.

**5. "Nothing runs (`1 + 2`)" is not true for a panic.** (read in rustc: `scope.rs`, `assert`; the consequence is an argument)
`1 + n`, `n / m`, `a[i]` on arrays and slices can panic. Then the hook of `panic::set_hook` runs, and all drops up the stack. The page says that "what can panic" stays in `tree.rs`. But then an operator is asked twice, in two places. Better: the answer of an operator has three values: calls, nothing, *can panic*.

### Stays open, or a cost

**6. No row for formatting.** (read in rustc: `format.rs`)
`format_args!("{} {:?}", a, b)` becomes `Argument::new_display(&a)`, `new_debug(&b)`. No name in the text says `Display::fmt`. `design-body-macros.md` (line 29) has the rule. Say in row 0 that it is done there, else each lane thinks that the other has it.

**7. The list of what goes away in `source.rs` and `stored.rs` holds two rules without a successor.** (read in the code)
`source::has_result` and its use in `stored.rs` put a gap on `main` if it returns something. rustc ran both cases (`start.rs`): `main() -> Result<(), Fault>` runs our `Debug`, and `main() -> End` our `Termination::report`. No row of the table has the start of the program. It is no expression, so the notes of `Typing` never will. The same for the list `STD_TRAITS`: check each name before it goes.
- **Rule:** a row 10, "once for the program": result of `main`, panic hook, allocator, values of `thread_local!`. `design-clear.md`, line 81, has such a list, without `main`.

**8. After an edit.** (argument, small)
`impl Drop for Lamp`, or a new private field, changes the rows of bodies that never name `Lamp`. `design-types-in-code.md` (line 123) has both in the fingerprint of a package, which is right. What is missing: `typed_with` lists the packages that the *types* of a body were worked out with. The walk of a drop goes on into the fields of types, and so into packages that no type of the body names. Those have to be in the list too, else "nothing runs" stays after it is wrong.

**9. Every value can be dropped here.** (argument)
`fn wrap(lamp: Lamp) -> Box<Lamp> { Box::new(lamp) }` drops nothing as long as nothing panics, and gets a row. The page counts these before it adds moves. That is the right order.

### Complete against MIR?

I went through the lowering for calls that the table lacks. Nothing of ours runs in these: `a..=b` (`RangeInclusive::new`), the `Pin` and `Context` of `.await`, `Try::branch`, two-phase borrows, `[x; n]` (copies), a constant in a pattern (`vecs.rs`: our `PartialEq` is not called; only `str` is compared with `eq`, that of `std`). `vec![x; n]` calls our `clone`, but through a function of `std`. Not stable, so no concern now: `deref` in patterns, `AsyncDrop`, `for await`, `try` blocks, reborrow of own types.
Drops of temporaries, of partly moved values, while a panic goes up, and in an `async` block that is thrown away: all covered by "each value of the body", since none of them has a type that is not listed. The old value of finding 1 is the only one I found that has.

## Contradictions

| This page | The other |
|---|---|
| Line 34: "never too little"; old value has the type of `new` (`dropped.rs`) | `design-runs-of-types.md`, line 98 and following, and `tree.rs`: type of the place |
| Row 3: first an unknown right side (rustc's order) | `design-runs-of-types.md`, lines 48 to 52, and `operation.rs`: first the type of the right side |
| Row 2: expected type is needed | `design-inference.md`, row 6: "Several into one" |
| Row 4: three ways | `design-types-in-code.md`, line 73, names the function of rustc, which has more |
| Line 40: `1 + 2` runs nothing | `design-check-reach.md`, line 54: `a + b` on numbers can panic |

## Departures from rustc

| rustc | ploke | Chosen? | Reason, gain | Cost | Verdict |
|---|---|---|---|---|---|
| Drops by scope, minus what was moved (`scope.rs`, `elaborate_drops.rs`) | Each value of the body, "not certain" | chosen | No scopes, no moves, no edition rules; errors only to the safe side | Constructors and wrappers get rows | keep, count first |
| Old value: type of the place (`expr/stmt.rs`) | Type of the new value | happened | One kind of value less | Finding 1 | **change** |
| Several values: `CoerceMany` (`coercion.rs`) | Not in the table | happened | none | Finding 2 | **change** |
| Written places: `convert_place_derefs_to_mutable` | Three cases by syntax | happened | none | Finding 3 | **change** |
| Hidden calls are calls in MIR, one list | Rows of eight kinds beside the written calls | chosen | Small; no MIR to get right first | Two passes over a body, each kind can be forgotten | keep |
| Judge: none needed | rustc's MIR and THIR on 13 packages | chosen | Finds what the table forgets | Rare forms are not in 13 packages: branches with `Deref` | keep, add programs |

## Sources

- Our pages: this one, `design-runs-of-types.md`, `design-runs-compared.md`, `design-runs-independent.md` in full. `design-inference.md`, `design-types-in-code.md`, `design-check-reach.md`, `design-clear.md`: nearly all, long lines cut. `design-body-macros.md`: only the line on formatting.
- Our code: `operation.rs`, `dropped.rs`, `drops.rs`, `tree.rs` in full. `bodies/types.rs` and `types/infer.rs`: not read, so what the page says about `Typing` is not checked.
- Reference: `destructors.md`, `patterns.md`, `special-types-and-traits.md`, `type-coercions.md`, `expressions/` `operator`, `loop`, `await`, `array`, `method-call`, `match`: in full, some without their link lines.
- Dev guide: THIR, MIR construction, drop elaboration, `hir/lowering.md`: in full.
- rustc in full: `format.rs`, `place_op.rs`, `autoderef.rs`, `adjustment.rs`, `as_operand.rs`, `as_temp.rs`, `stmt.rs`, `elaborate_drops.rs`, `coroutine/drop.rs`. Only parts: `rustc_ast_lowering/src/expr.rs` (`?`, `for`, `.await`, ranges, closures), `op.rs`, `coercion.rs`, `scope.rs` (not the drop trees at its end), `matches/test.rs` (from line 130), `elaborate_drop.rs` (ladders, boxes, enums' entry), `shim.rs` (to line 760). Not read: `as_place.rs`, `into.rs`, `as_rvalue.rs`, the rest of `matches/`.

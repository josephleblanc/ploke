# The calls that nobody writes

2026-12-30, lane `bodymacros`. **Handed to lane `runs`:** `design-inference.md` (branch `wren/m-runs`) builds the types, and these calls come out of it. What is here: the order, what is kept, what
`check-reach` loses, and the steps for its reasons. Operators, `x[i]`, `?`, `for`, `.await`, automatic `Deref` and drops become calls in the body, beside
the written ones. Builds on [types in code](design-types-in-code.md) (lane `calls`) and [what runs because of a type](design-runs-of-types.md) (lane `runs`).

**Most of it exists.** `Impls::operation`, `converted` and `drops` answer for a given type what runs. `BodyReport::values` lists what a body can drop. `Typing` in `bodies/types.rs` already
asks `operation` for the type of `a + b` or `*x`, **and throws away what runs** (`let Outcome { ty, .. }`). It does not ask at all for `==`, `<` and `+=`, takes every place as not written to, and gives `?` no
type of the code around it. Missing are: to keep the answers, to ask at the right time, to ask where a value is converted, and to store them.

## State, 2027-01-01

Steps 1 to 4 are built, all in the one walk of `bodies/types/unwritten.rs`, which goes over the code when its types are final. Step 5 (box F7) too, and the old way is gone:

- **`check-reach` takes the stored rows** for methods, operators, added `*` and drops. They came in all at once and not reason by reason, with both ways side by side until the answers were judged. The rules for the text are removed (`Known`, `Fate`,
  `Names`, `Seer`, fields and signatures read from the text, and the reasons `coercion`, `question-mark`, `for`, `await`). `tree.rs` keeps what needs no types: names, macros, attributes, `cfg`, `unsafe`, and that an operator of the language can panic.
- **A name in a package that nobody has read** can be an alias for a reference, so `let x: Ref = &OWN` can run our `deref`. ploke said nothing there; the tests of the check, which were written for the old rules, showed it. It is a gap now
  (`Typing::can_be_alias`, test `a_name_of_another_package_can_be_a_reference`). A literal never has a `Deref` or something to drop, whatever its type is.
- **Ploke itself, code without tests (39,846):** about 2,340 clear with the rules for the text, 7,151 by the types. Taking the old rules out changed no verdict: the 72,950 pieces of code, tests included, have the same answer with the program from before and after. The note "can panic" went away for functions in which only `^`, `&` or `|` had caused it.
- **Small programs:** both ways missed the same six, all known. Found by running both: a `break 'a` in the argument of a macro was taken for the `'a` of the macro, and a derive or attribute on one item can write a `Drop` for another type. Code compiles
  without a `Drop`, so nothing shows that one is there. Each derive or attribute of which nobody knows what it makes (`KnownMacro` in `ploke-mbe` has no line for it) is therefore a gap for the drop of every type of its package that has no `Drop` in sight and is not `Copy`.
- **rustc as the judge (`--mir`)** on `ploke-core`, `ploke-records`, `ploke-tree`, `syn_parser`, `ploke-transform`, `ploke-db`, `ploke-tui` and `ploke-eval`: 1,279 clear functions compared, no forbidden call in any. The calls that it
  named as perhaps not clear were mix-ups of impls with one method name; the judge now looks at the type too. 2,247 more clear functions had no partner in the MIR, so nobody has checked these.

**What only `compare-rustc --between` showed (2027-01-01).** The judge of added `*` compares 1,308 places in single packages and about 69,000 here. At 52 of these ploke said nothing, neither a call nor a gap. Four causes, all where a type is not known:

1. `x.f`, with `x` an `Arc` of a type whose fields nobody read: the note that the steps are not known was only used for references. It is its own kind now (`Turned::Steps`).
2. `[a, b, x]` and the arms of a `match`, with the type of `x` not known: `a` and `b` can be converted to it, and had no gap.
3. `x[i]`: the gap stood at the `index` and not at the `*` before it.
4. `x()`: the same for the value that is called.

Tests: `the_pointers_of_std_run_their_deref` and `what_is_added_by_an_unknown_type_is_a_gap` in `body_unwritten.rs`. So a change to this walk needs `--between`, and not only the comparison of single packages.

- **Stored:** the row `Operator` has the method now (before: each method with that name). `?`, `for`, `.await` and `x[i]` are operators too. Two kinds are new, `Deref` for each `*` that the compiler adds and that is a call, and
  `Drop`. No new columns. What is not known is a gap with the cause that its type has. An expression that the walk did not reach is a gap too, which takes the place of the number of places asked.
- **Changed or only read** (row 4): `deref` or `deref_mut`, by what stands around the place. Is that not known, both are there, as one of two.
- **Conversions** (row 2) are noted while types are worked out (`Typing::note_target`), and asked at the end.
- **Drops** are never certain. Each value that the body has can be dropped, moved away or not. What goes to the caller counts only if something else is dropped in the body, since that can panic.
- **Outside types** with a `Drop` of their own (`Vec`, `tempfile::TempDir`, a type of another member) lead to `std::ops::Drop::drop`. So something runs there, and the row does not say of which type. The same holds for every trait method that an
  impl of another package has: the row names the item of the trait. For boxes H1 and H2 it has to name the impl.
- **Judges:** `--types` compares each operator and each added `*` with rustc's THIR: 0 wrong. `--made` compares for each function which types with an own `Drop` rustc's MIR drops: 0 missing. And it names each call in the MIR of a function of
  which ploke claims to know everything (`unsaid`): 0 in 13 packages. Five calls of the language itself are left out there, each with a reason (`is_language` in `xtask/src/compare_rustc/made.rs`).
- **Open:** async closures. A value behind `dyn` is a gap for its drop.

## When each is decided, and what must be known first

Order of rustc, checked in its source: `rustc_hir_typeck/src/lib.rs` (`typeck_with_inspect`), `op.rs`, `coercion.rs`, `place_op.rs`, `writeback.rs`, `rustc_mir_build/src/builder/scope.rs`, `elaborate_drops.rs`.

| | What | Must be known first | Decided |
|---|---|---|---|
| 0 | `?`, `for`, `.await` are calls of `std` traits | only the syntax (`rustc_ast_lowering`) | before types |
| 1 | `*x`; the steps of `*` in `x.f`, `x.go()`, `x[i]` | the type of `x`, at this place | in order, at the expression |
| 2 | A value is converted (`&String` for `&str`) | its type **and** the expected one, *as known at this place* | in order. If rustc did not know one of them at this place, it makes them equal and nothing runs, also if it is known later. If only ploke does not know it yet, the conversion waits until both are known (R3 in [design-inference](design-inference.md)) |
| 3 | `a + b`: what the right side has to be | the left type; then the trait with an unknown right side; if one impl is left, it gives the expected type | in order: left, trait, right (converted, row 2), result |
| 4 | Is the place written to: `deref` or `deref_mut`, `index` or `index_mut` | what stands around it: `&mut`, `=`, a method with `&mut self` | when that is decided, going back into the place |
| 5 | Numbers without a type | everything above | end of the body |
| 6 | `x as T` | row 5. It can be a conversion as in row 2 | end |
| 7 | What a closure captures, and if by value | rows 1 to 6 for its body | end |
| 8 | **Which impl** runs for 0, 3 and 4; whether `a + b` is the language itself; which `From` a `?` runs (error type of the nearest function, closure or `async`) | all types final | end (`writeback`; the impl itself only when code is made) |
| 9 | Drops: which values, where | all types, moves, captures (row 7), scopes | after types, when MIR is built; moved values are taken out later |

**So there are two times, and that is the design:** rows 1 to 4 have to be asked *while* types are worked out, in rustc's order, since the answer depends on what is known there. Rows 5 to 9 are asked *once at the end*, with final types.

- During: `Typing` notes for each place `Converted { from, to }`, `Steps`, `Operation`, with types that can have unknowns. It asks `operation` only for the type.
- End: a new file `bodies/unwritten.rs` goes over these notes with final types and asks the same functions for `runs`. If the type is then another one than before, ploke has a fault: counted, and a gap.
- **Row 2 is where a hidden door is easy.** If ploke does not know a type at a conversion, it cannot say "rustc did not know it either". That is a gap (*withheld* in the design of types), never "nothing runs".

**Drops.** First as `BodyReport::values` has it: every value of the body can be dropped in it. That can name too much, never too little. But "can be dropped" is not "is dropped", so such a call is stored as
not certain: it can make a function `can't tell`, and never `forbidden`. Moves and scopes as in rustc only if the count against MIR shows that they are needed.

## What is stored

No new table. `body.links`, `outside` and `gaps` get rows of new kinds: `Operator`, `Index`, `Deref`, `Convert`, `Question`, `For`, `Await`, `Drop`, with the bytes of the expression. An impl of ours is a link; one of
`std` or another package is a path; what is not known is a gap with the cause that its *type* has. "Nothing runs" (`1 + 2`) has no row, so each owner needs the number of such places that were asked: a place that was never asked must not look the
same. **This changes stored rows, and the backups made from them. I need your word before that.**

## What disappears from `check-reach`

| Part | Lines | Then |
|---|---|---|
| `source.rs`: `Names` (`taken`, `aliases`), `known_type`, `may_be_reference`, `Signature`, `Inside`, `fields`, `variants`, `header` | about 300 of 460 | gone. Together with `tree.rs` it had all ten wrong "clear" of 2026-12-30 (R16 of the gaps list): it asks names, and lists places by hand |
| `tree.rs`: `Known`, `Fate`, `adjusted`, `made`, `pattern`, `binding`, `operator`, `type_known` | about 800 of 1,195 | gone. What stays: which closure a call is in, what can panic, code under a `cfg`, attributes, code that the graph does not mention |
| `stored.rs`: `Graph::known`, `AllNames`, `Seer`, `STD_TRAITS`, `STD_ITEMS`, `find_not_std` | about 450 of 1,967 | gone. `is_doubtful` too, once method calls have types |
| Reasons `operator`, `deref`, `coercion`, `question-mark`, `for`, `await`, `drop` | 7 | one reason, "a type is not known", with its cause. `held-value`, `package-drop`, `parameter` stay: there the type is known and does not decide |

The line counts are estimates. What it can bring, at most: of 51,037 pieces that are `can't tell` (derived code included, tests not), 33,466 have one of these seven reasons. 3,343 have only them, 13,474 have only them and calls of methods or trait items whose type is not known.

## Steps, each with its test first

0. Count, before anything is built: for each place of the table, how often are its types known today (`wren/m-calls`)? This says whether the rest waits for unknown types (`Vec::new()`, closures, numbers).
1. Operators, `*x`, `x[i]`: keep `runs`; row 4. Judge: calls in rustc's MIR on 13 packages. Missing has to be 0, or a gap at that place.
2. Conversions, casts, the steps of `*`. Judge: `Adjust` in rustc's THIR, by place. All `coercion_*` programs in `tests/rustc_reach`.
3. `?`, `for`, `.await`.
4. Drops, not certain. Judge: each `drop` in MIR whose type runs something has a row or a gap. Too many are counted.
5. `check-reach` takes the rows, **one reason at a time**, with both ways in one run. Each piece that becomes `clear` is judged by MIR. Only then the old rule goes. The programs stay for good.

## Other ways, and why not

- **All at the end, with final types.** One pass, simple. Wrong for row 2: with final types ploke sees `&String` and `&str` where rustc made them equal, or the other way round, and says nothing about the difference.
- **Lower to our own MIR first, then read calls and drops from it.** The cleanest form, the one of rustc, and needed for data flow later. But scopes of temporaries (which changed with edition 2024), patterns and moves have to be right before the first
  call comes out. The notes of `Typing` are what such a step would read, so nothing is lost by doing it later.
- **Improve the rules in `check-reach`.** Today's faults show where that ends.


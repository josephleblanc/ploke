# Trial: rustc's newer trait solver inside ploke

Branch `wren/m-next-solver`. The solver is a dependency of `xtask` only; nothing in the product uses it, and nothing here
is merged without the owner's word. `cargo xtask compare-solvers <name-version>` asks it the questions of
`compare-rustc --inside` in place of ploke's own solver, about the same record of the program, and rustc 1.101 judges.

## First numbers: `indexmap-2.14.0`, 4,000 questions, the whole record of `std`

| | right | undecided | wrong | refused by rustc |
|---|---|---|---|---|
| ploke: has the type the trait | 1,444 | 52 | 0 | 1,168 |
| newer: the same | 1,447 | 49 | 0 | 1,168 |
| ploke: what is `<X as Tr>::Out` | 830 | 1 | 0 | 505 |
| newer: the same | 898 | 1 | 0 | 437 |

- The 68 more values are no gain: ploke leaves them open, rustc refuses them, as they name something private.
- The newer one decides 3 questions more, such as `T::Out: Debug` without a bound on `T::Out`. ploke stops at "`std` has
  more impls of `FnPtr`". That is a small gap of ploke, and can be closed there.
- The zeros are earned: a fault in my translation gave 12 wrong answers at once, all `Send` and the like.

| Release build, one question alone | half are below | 99 of 100 are below | slowest | all 4,000 |
|---|---|---|---|---|
| ploke | 6.8 us | 670 us | 8,301 us | 158 ms |
| newer | 17.1 us | 260 us | 1,067 us | 139 ms |

**Translation, apart from it:** 14.3 ms once for the program with all of `std`, and 4.5 us for a question. With one table of
types for both there would be none.

## How small the adapter can be

Here it has 3,993 lines, and 211 in `syn_parser` that hand over the program. rust-analyzer has 16,629. The difference is
what is left out here: lifetimes, closures and `async` as types, computed constants, printing, error messages. Of the
3,993, about 2,400 are types and unknowns that any user of the solver writes, and 1,100 are the translation, which goes if
our types become such a table. Still missing for the bodies of functions: numbers without a type yet (`1`), closures, and
unknowns that live from one expression to the next. ploke's own files for this part have 3,677 lines.
**Lifetimes are needed after all:** here each is `'static`, so `fn(Stream<'a>)` counts as an `Fn(Stream)` for every
lifetime. ploke's solver had that fault too (repaired on `wren/m-solver-rules`). This one can decide it if it gets them.

## A cause for "undecided": yes, and without changing the solver

- The solver itself only says "ambiguous" or "too deep". Its proof tree (`inspect`) lists the goals of each step. Asked
  again for the undecided one among them, down to the last, it names the goal. This is about 80 lines here.
- What ploke did not read is told as an impl with a condition that nobody can decide. The condition carries the reason as
  its text: an unread trait, an unread type, a macro call, unread supertraits. It is the last goal, so the answer says
  "the impls of the trait equivalent::Equivalent". All 50 undecided questions of the package got such a cause.
- The price: a "no" is asked twice, first without these impls and then with them. The times above include it.
- **The danger is in what one forgets to tell.** The first run had 0 wrong answers and was still not sound: `Core<..>:
  Send` was a "yes" although a field is a type of `hashbrown` that nobody read. rustc says yes too, so no number showed it;
  only the line by line comparison with ploke's answers did. Three such places are closed, others can be there.

## What it takes

- 13 new packages (8 of rustc, and `derive-where`, `rustc-stable-hash`, `thin-vec`, `syn` 3, `synstructure` 0.14), and
  `ena` goes from 0.14.3 to 0.14.4. All compile with stable Rust 1.101, in 11 s for a debug build.
- Not looked at yet: vendoring, how often its interface changes, and what of the table on `wren/m-runs` fits.

## Next, if it goes on

1. The other packages: `hyper` and `anyhow` have 0 wrong. An earlier state had 20 in `cargo_metadata`, 4 in `petgraph`.
2. A list of all that ploke can leave open (`Doubt`), each with a test. Then the table of `wren/m-runs`, IDs, vendoring.

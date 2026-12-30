# Type parameters filled in for each caller

Lane `runs`, 2026-12-30. Status: decided by comparison, nothing built. It waits for the types of lane `calls`. Step 6 of
`design-runs-compared.md`.

`fn keep<T: Shape>(x: T) { x.area() }` runs another `area` for each caller, and drops another type. Today such a call is open.
In an earlier estimate with the types that rustc knows (`check-reach --limits`, four packages, 3,734 functions), 641 functions
stay open if all other work is done and this is not.

## Choice

**One answer for each function, with its own parameters left open, for our functions as for those of `std` and packages.** It is the form of
`design-outside-compared.md`, with one repair: a question keeps the arguments that are handed on with it. The first
proposal here, one version of a function for each list of types, is dropped.

## Measured in the machine code of `ploke` and `ploke-eval`

`check-reach --binary` reads debug builds, where each version of a function stands on its own. Its graph was changed as each way
would see it. "Lost" is a function of ours that reaches nothing today and then no longer does. Each cell: `ploke`, of 8,407 /
`ploke-eval`, of 19,896.

| Way | For our functions | And for packages | And for `std` |
|---|---|---|---|
| A. Each version on its own | 0 / 0 | 0 / 0 | 0 / 0 |
| B. All versions as one | 28 / 43 | 505 / 640 | 2,935 / 5,777 |
| **C. Questions of the own parameters, with the arguments** | **4 / 16** | **5 / 17** | **157 / 396** |
| D. The same, without the arguments | 95 / 278 | 275 / 583 | 613 / 1,486 |
| E. No callers: a bound means all its impls | 517 / 3,288 (traits of ours and packages) | | 1,462 / 4,759 (all traits) |

**What the numbers do not show**
- **The loss of C and D is at least this.** The binary has only what is used. A question that a caller would ask, and whose function is not there,
  counts as harmless: 656 of 5,951 questions in the first cell of C, 144,161 of 324,987 in the last one of `ploke`.
- A type that stands in no argument, such as what a closure returns, is not visible as a question.
- No unknown types are in a binary, so it cannot show what one unknown caller does.

## Why C

- **No list of versions.** `ploke` has 2,937 functions of ours with type arguments in 8,381 versions, `ploke-eval` 7,390 in 37,842.
- **An unknown type at one call** opens the questions of this call only.
- **It ends by itself.** A function has only so many parameters and items to ask of them. Versions need a limit.
- **One piece of code** for our functions, `std` and packages.

## What speaks against it

1. **Without the arguments it would miss a door.** This was run, and both doors open:

   ```rust
   fn apply<I: Iterator, F: FnMut(I::Item)>(all: I, f: F) { all.for_each(f) }   // asks (I, for_each), and nothing of F
   fn turn<T: From<U>, U>(it: U) -> T { T::from(it) }                           // asks (T, from), and nothing of U
   ```

   The impl behind `from` can run `show` of `U`, although `turn` has no such bound. So the question has to be `(T, from, {U})`: with each argument, of the
   trait and of the method, the set of own parameters and known types that stand in it. These sets are finite, too. With whole types in
   place of sets, as in the measurement, they could grow. The sets lose a little more than row C, and that is not measured.
2. **`T::Item` belongs to `T`.** The question is then asked of each type that `T` brings along. For `std` this costs next to nothing.
3. **What a function does with two types behind one parameter** is not kept apart. This is part of the numbers above.

## What stays from the first proposal

- **A function with parameters, asked alone,** stays "can't tell" with the cause `parameter`, and the report names its questions. A function
  without parameters has an exact answer for its callees.
- **Never silent:** a type at the call that is not known, and an associated type that does not get solved, are gaps for this caller.
- **Judge:** a function of ours that the binary runs for a call, and that is not in the answer for this call, is a fault, unless there is a gap on the way.
- **Small programs first:** two callers with other types, pairs of types that never meet, a parameter of the impl, `Self` in a default method,
  a constant as parameter, `T::Out` that is dropped, a closure as argument, one unknown caller beside a known one, a function that calls itself with a
  larger type, and the two above.

**Cost, an estimate and not measured:** a method lookup takes 70 to 148 microseconds without optimization. Our versions with type arguments have 32,109
calls in `ploke` and 128,546 in `ploke-eval`: at most 5 and 19 seconds on one thread, if each were asked again for each version. C asks fewer.

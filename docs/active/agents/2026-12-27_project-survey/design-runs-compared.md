# What runs because of a type: the two designs compared

2026-12-30, by the orchestrator, before drops are built (rule 12 of `MERGE.md`). First design: `design-runs-of-types.md`
(lane `runs`). Second, made without reading the first: `design-runs-independent.md` with 78 programs
(`counterexamples-runs-independent.txt`), branch `wren/m-runs-second`.

Status: decided by reading. The programs have not been run against ploke yet. That comes first, and its result can change
what is written here.

## Where they agree

- A body can drop each type of which it has a value. Neither follows scopes and moves as rustc does: a forgotten rule there
  would be a hidden door.
- What a type holds is found by a walk over its fields. An unknown type is a gap, unlike in rust-analyzer.
- Values behind `dyn` and function pointers are the weakest point.
- rustc's MIR is the judge.

## Where they differ, and what is taken

| | First | Second | Taken |
|---|---|---|---|
| The `Drop` of a type with parameters | Runs the `Drop`, and drops what is in the arguments | Runs the `Drop` **with its bounds**: `BufWriter<W>` runs our `write`, `PeekMut<L>` our `cmp`, `G<K>` with only `PhantomData<K>` runs `K::bye` | **Second.** The first misses these |
| The value that the code gives | Never dropped here | Dropped here if something else is dropped in the body: rustc 1.101 forgets it only by a fault | **Second** |
| A future | Open; the call of an `async fn` counts as running it | Holds its parameters and all values of its body | **Second** for its drop, **first** for running it |
| Code outside, signature known | All impls of outside traits whose header names one of the types in the call | The impls that prove the bounds, plus what can be called or dropped in the values, plus what was registered before | **Second**, as soon as lane `std` has signatures with bounds |
| Code outside, signature not known | The same as above | A gap with a limit | **First, only if it is shown to contain the second**: `outside_type_without_value`, `outside_impl_for_std_type` and `outside_type_of_our_impl` are said to break it. What it misses has to be added or be a gap |
| Code outside, body read | Not treated | The body answers | **Second**, later |
| Unknown type | A gap that holds back the function | A gap with a limit: what this package can get hold of. If no `Drop` there reaches a door, the gap is settled | **Second, on trial**, see below |
| A type parameter `T` | Open for all callers | Filled in for each caller | **Second**, as a step of its own after the others |
| `dyn` | Each type that has the trait | Each type that is turned into this `dyn` somewhere, also by code outside | First as the safe start, **second** when all conversions are known |
| `const` that is named, `thread_local!` | Listed | A program for `thread_local!`; `const` not named | **First** |

## The limit for unknown types

This can settle more functions than anything else here, and it is the easiest place to be wrong: it turns "cannot tell" into
"clear" by an argument about what a package can get hold of. So it needs more than the others:

- **Not in the list of the second design:** a package that is passed on by `pub use` or `pub extern crate`, and a macro of a
  dependency that names types of *its* dependencies through `$crate`. Both let a body have a value whose type stands in no
  signature. Each needs a program and a rule.
- It holds only for a body whose type parameters are filled in or stay a step of their own.
- A package that was not read makes the limit open.
- Judge: for whole programs, each type that rustc drops in a body of ours has to be inside of the limit. One miss, and the
  limit is not used.
- `check-reach` counts what is cleared only by this limit in a line of its own, so that it can be taken away again.

## Order

1. Run the 78 programs as they are against what is built. None of the 62 with a door may be clear.
2. Count, with the upper limits of `check-reach`, how many functions each of the steps below could settle. The order below
   changes if the numbers say so.
3. Drops of types that are known, with the bounds of the `Drop`.
4. What is given to code outside.
5. The limit for unknown types.
6. Type parameters filled in for each caller. Time and memory are measured first: nobody has numbers for it.

## Not decided here

The second design ends with a rule for the code of ploke: what holds a door does not become `dyn Error`, `dyn Any` or
`dyn FnOnce` outside of protected code. That is a rule for the owner to set. It is noted, not assumed.

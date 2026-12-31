# What runs because of a type

Lane `runs`, 2026-12-30. Status: built (operators, conversions, drops, and what `std` runs of what it is given). The types of expressions use the operators and `x[i]`; for drops and `std` only tests ask so far. Rules 12 and 13 of `MERGE.md`.

`a + b`, `*x`, `x[i]`, `x?`, `x.await`, `for`, the end of a scope and `v.sort()` can all run code of the package, and no
name in the text says which. For the deny list this is the largest group of open cases: 16,572 of the 29,178 functions that
`check-reach` cannot tell are held back by nothing but types, and `Drop` is the largest single reason (somewhere in 23,096,
the only one in 900).

Lane `calls` works out the type of each expression. This lane takes a type and says what follows from it. For operators it
gives the type of the result as well: both come from the same impl, and two lookups could disagree.

## The answers

Functions on `Impls`, in new files in `resolve/impls/`. Each takes `Ty`s and the `CodeSite`.

| Question | Function | Answer |
|---|---|---|
| `a + b`, `a += b`, `a == b`, `-a`, `!a`, `*a`, `a[i]` | `operator` | `Outcome` |
| `x?` in code that gives `R` | `question_mark` | `Outcome` |
| `x.await` | `awaited` | `Outcome` |
| `for p in x` | `each` | `Outcome` |
| a value of this type is dropped | `drops` | `Answer<Drops, Doubt>` |
| a value is given to code outside | `handed` | `Answer<Vec<Method>, Doubt>` |

```rust
pub struct Outcome {
    pub runs: Answer<Vec<Method>, Doubt>,
    pub ty: Answer<Ty, Doubt>,
}
```

`runs` and `ty` are two answers, as one can be known without the other. `map[key]` for a `HashMap`: `std_items.rs` does not
have this impl, so the type is open. But no impl of the package fits, so what runs is one of `std`, for sure. The other
way round, `T: Add<Output = u8>` has a known type and an impl that only the caller knows.

`Method` is that of the method lookup, so that `Impls::reach` goes on from there in one way for all calls. It says for
`T: Add` that every impl of `Add` can be meant.

`Drops { own, outside, open }`: the `Drop` impls of the package, the types of `std` and of other packages whose own drop does
something, and the types that only the caller or the value decides (`T`, `dyn Shape`). "Needs no drop" is `All` with three
empty lists, and only the walk over the fields can make it.

## How each is found

**Operators** (`rustc_hir_typeck::op::check_overloaded_binop`, `lookup_op_method`). No steps of `*`, no traits in scope, no
method of the type itself: only the one trait of the operator, for just the type of the left side.
1. The trait with the type of the right side. If an impl fits, it is this one.
2. If none does, the trait with an unknown for the right side. If just one impl is left, it says what the right side has to
   be, and the value is converted: `text + &string` gives `&str` by `String::deref`. This step runs code too, so it is in
   `runs`.
3. Else a gap.

Numbers, `bool`, `char` and pointers follow the rule of the language (`is_builtin_binop`): nothing runs.

**`x[i]`** (`place_op::lookup_indexing`, `try_index_step`). Here there are steps: at each of `T`, `*T`, .. first an array or
slice with a `usize`, then `Index<_>` with an unknown. The first step where that can hold decides, also if the index does not
fit there. An array is taken as a slice at the end. Each step before it runs its `Deref`.

**`*x`** (`autoderef`, `overloaded_deref`). `&`, `&mut`, pointers and `Box` are the language. Everything else runs `deref`,
or `deref_mut` if the place is written to. The caller says whether it is.

**`x?`** (`rustc_ast_lowering::expr::lower_expr_try`). `Try` is not stable, so its types are a closed list: `Option`,
`Result`, `ControlFlow`, `Poll<Result>` and `Poll<Option<Result>>`. Only `Result` runs something: `From<E> for F`, where `F`
is the error of what the code around gives: function, closure, `async` or `try` block. Any other type is a gap.

**`x.await`** and **`for`** (`lower_expr_await`, `lower_expr_for`): `into_future` and `poll`; `into_iter` and `next`. The
second one is looked up on the type that the first one gives.

**Drop** (`rustc_ty_utils::needs_drop::NeedsDropTypes`, `needs_drop_components`, `shim::build_drop_shim`). A list of types to
look at and a set of those that were seen, so that `Option<Box<Node>>` in `Node` ends.
- References, pointers, functions, numbers, `!`: nothing. A type with `Copy` has no `Drop`: this settles `T: Copy`.
- A struct or enum of the package: its `Drop` impl, found by its name alone, since Rust allows one only for all `Lamp<_>`; then
  each field. A union: only its own impl. A macro that nobody read on the type, or one that can make impls, is a gap.
- A type of `std`: a new list says what its drop does. If a type is not on it: its own drop does something, and everything in
  its arguments can be dropped. That is enough, since code of `std` knows our types only by its parameters. The fields in
  `std_items.rs` do not help: they are there for `Send`, and say `*mut T` for `Box<T>`.
- A type of another package: a gap, and its arguments as well.
- `T`, `impl Shape`, `dyn Shape`, a future: `open`. For `dyn Shape` later: only the types that have `Shape`.

**Given to code outside.** Code of `std` can run an impl of ours only where it is generic, and only of a trait that is not ours,
since it cannot name ours. What it is generic over shows in the call, but not always in a value that is given: `text.parse::<Lamp>()`
runs our `from_str`, `iter.collect::<Shelf>()` our `from_iter`, `x.into()` our `from`, `mem::take(&mut lamp)` our `default`. So the
question takes the receiver, all arguments, the type arguments, written or inferred, **and the result**, as a struct with a field
for each, so that none can be forgotten. An open one is a gap. (Corrected by the orchestrator: the first text had only the values.)

For each type in these, also in what its impls give (`Iterator::Item`): all methods in impls of traits from outside whose header names
the type, on either side: `impl From<Lamp> for String` too. That is every impl that can fit. Rust refuses `impl<T: Ours> Display for T`
(E0210): an impl of a trait from outside has to name a type of the package. `dyn Shape` counts as such a type (`impl Display for dyn
Shape`), and `T`, `impl Shape` and `dyn Shape` have the traits of their bounds, whose impls are open.

This takes `Display` for a `sort` too. An impl in `std_items.rs` says what it asks: `Option<T>: PartialEq` asks `T: PartialEq`, so only our `eq`
can run. There the answer is exact. When lane `std` has the bounds of functions as well, they go the same way.

It is also what a default method of `std` needs: `a != b` runs `ne` of `std`, which runs our `eq`; `a < b` runs our
`partial_cmp`; `&a == &b`, `Some(a) == Some(b)` run ours by an impl of `std`.

**Where a value is dropped** (`rustc_mir_build::scope`, `elaborate_drops`). For the check: in this body, some time, also
while a panic goes up. These count, each with its type:
- each local, parameter and value that nobody keeps;
- the old value of `to = new`, also for `self.lamp = new`, `*place = new` and `slot[i] = new`, which is in no local of this body;
- `base` in `Struct { a, ..base }`, if it is a value made there: what is left of it is dropped;
- a `const` that is named: each use makes a value, so `let _ = GUARD;` drops one. A `static` is never dropped, but the value in
  `thread_local!` is, at the end of the thread: it counts where the static is made;
- what is given to code outside, which can drop it at any time, with the types from the paragraph before.

Left out is only what is sure
to be moved out: the value that the code gives. An argument that is made before another one that can panic is dropped here if
it does.

**Closures** (`rustc_hir_typeck::upvar`). Captured are the local names of the code around, by value with `move` or if the body
moves them. rustc captures `a.b` and not `a`; taking all of `a` can only give more drops, never fewer.

## Other ways, and why not

1. **Write the operator as a method call and ask `Impls::method`.** One lookup for all. It gives wrong answers: a method of the
   type itself with the name `add` would win, `*` steps would be tried, and the trait would have to be in scope. rustc and
   rust-analyzer (`hir_ty::infer::op`) both have a lookup of their own for it, and so do we. `Solver::choose` is shared.
2. **Every drop can run every `Drop` impl** (rapid type analysis). It needs no type at all and misses nothing in the package.
   But one forbidden impl then makes every function forbidden, and `File` and types of other packages stay a gap everywhere. It
   is the right answer where the type is open by nature, and `reach` gives it there.
3. **Ask rustc.** Exact, and against the plan of ploke, which works before a child compiles. rustc is the judge here.
4. **Rows in the database for each type.** Types with arguments are without end (`Vec<Vec<Lamp>>`), and an impl that is added
   changes rows of other files. The answers are made when asked, with a memory for one run.

rust-analyzer has the same three answers for drops as here: `hir_ty::drop::DropGlue::{None, DependOnParams, HasDropGlue}`. It
takes unknown types as `None`, which is right for an editor and wrong for this check.

## Cases that break it, all to be tests

| Case | What goes wrong without care |
|---|---|
| `text + &label`, `Label: Deref<Target = str>` | the right side runs `Label::deref` |
| `impl Index<Lamp> for Vec<Shelf>` in the package | allowed by Rust; `Vec` is not always `std` |
| `impl Add<Lamp> for i32` | a number on the left is not always the language |
| `a != b`, `a < b`, `&a == &b`, `Some(a) == Some(b)` | the callee is of `std`, and ours runs |
| a type with its own method `add` | must not count |
| `for x in lamp`, `Lamp: Iterator` | `into_iter` is of `std`, `next` is ours |
| `x?` in a closure or `async` block | another `From` than that of the function |
| `struct Node { next: Option<Box<Node>> }` | no end |
| `struct N<T>(Option<Box<N<(T, T)>>>)` | types that grow: a limit, and a gap |
| `PhantomData`, `ManuallyDrop`, `MaybeUninit`, `rc::Weak`, `fn() -> Lamp` | contain a `Lamp`, and drop none |
| `vec::Drain<Lamp>` | only borrows, and drops each |
| a union with `Drop` | its fields do not count, its impl does |
| `#[pin_project]` or a derive that nobody read | can add fields and `Drop` |
| `Box<dyn FnOnce()>`, `io::Error`, `Command`, `Waker` | hold values whose types are gone |
| `HashMap<Lamp, u8>` when it is dropped | drops, but runs no `Hash` |
| `text.parse::<Lamp>()`, `collect::<Shelf>()`, `x.into()`, `unwrap_or_default()`, `mem::take` | our type is only in the result or the type arguments |
| `impl Display for dyn Shape`, `impl From<Lamp> for String` | the header names our type, but not as a struct, or on the other side |
| `self.lamp = new`, `*place = new`, `slot[i] = new`, `..base` | the old value is in no local |
| `let _ = GUARD;` for a `const` and for a `static`; `thread_local!` | the first and last are dropped, the second never |
| `spawn(work())` for an `async fn work` | no `.await`, and the code runs. The call of an `async fn` counts as running it |
| a closure in a field, called elsewhere | the caller has `Open` for `Fn`, which is never complete |
| `Arc<dyn Shape>`, dropped by another function | there it is `open`; if code outside holds it, giving it away counts |

## Judges

- `std::mem::needs_drop::<T>()` for types of `std` and of small cases: rustc says yes or no for each. A yes where ploke says
  "nothing" is a fault. The other way round is counted as "too much".
- Small programs with each operator: the calls in rustc's MIR against `runs`, the types against `ty`.
- `check-reach --mir`: in each function that is clear, every call and drop of rustc leads to clear code.
- `check-reach --programs`: 107 programs that reach something forbidden, none may be clear.

## What it does not solve

- Types of expressions: all of this waits for lane `calls`.
- What `std` itself does, such as closing a file: lane `std`.
- `T` is decided by the caller. Answers for one function hold for all its callers, so `T` stays open there. Answers for each
  `f::<Lamp>`, as `rustc_monomorphize` makes them, would be a design of their own.
- The independent design (rule 12) is made by an agent that the orchestrator starts, mostly as an attack on the drops. Until then
  only the operators were built. Now the drops are built too (`drops.rs`).
- An allocator of the package (`#[global_allocator]`) would run wherever `std` takes or frees memory. Nothing here says so.

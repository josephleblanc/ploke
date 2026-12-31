# Review: design-runs-of-types.md

2026-12-31. Programs: `reviews/unwritten-programs/` (`proof.rs`, `drops.rs`, `given.rs`, `start.rs`), compiled and run with rustc 1.101.0. ploke's side is read in `wren/m-all` (`resolve/impls/operation.rs`, `drops.rs`, `handed.rs`, `given.rs`), not run.

## In short

- Operators, `x[i]`, `?`, `for`, `.await` and the walk of a drop are sound. The rules match rustc's, and what is not known is a gap.
- **What `std` runs of what it is given has one hole (finding 1):** it follows the bounds, but does not look into a type of `std` that *meets* a bound. `io::Error` prints our error, and ploke would say that nothing of ours runs.
- The answer is used by tests only so far, so no verdict is wrong today. Repair it before `check-reach` asks.
- **The page is no longer what is built.** For calls of `std` it describes another rule, with other names. Whoever builds on it builds on the wrong one (finding 2).

## Findings

### Wrong "clear", as soon as the answer is used

**1. Code of ours behind a type that only a bound names.** (rustc ran it: `proof.rs`; ploke's side read in the code)

```rust
fn to_string(e: &io::Error) { let _ = e.to_string(); }   // e = io::Error::other(Ours)
```

This runs our `Display::fmt`. What ploke does:
1. The signature is `fn to_string(&self)` for `T: Display`. `called` looks for `dyn` and `fn` pointers in the types *of the signature*. There it finds `&T`, and a `T` "has none that the code could know of".
2. `through` asks who has `io::Error: Display`. `std_items.rs` has it (line 1227), an impl without further conditions. So `next.extend(more)` adds nothing.
3. Result: `All`, with nothing in it. "Nothing of ours runs."

The step that is missing: the impl of `std` for `io::Error` *does* know its type, and so what is hidden in it. The same in each of these, all run by rustc:

The last two need the full record of `std`, as `std_items.rs` does not have these impls.

| Call | Runs of ours | Bound that was met |
|---|---|---|
| `format!("{e}")` with an `io::Error` | `Display::fmt` | `io::Error: Display` |
| `args.to_string()` with `fmt::Arguments` | `Display::fmt` | `Arguments: Display` |
| `wakers.clone()` for a `Vec<Waker>` | the `clone` in the table of the `Waker` | `Waker: Clone` |

`Box<dyn Error>` behaves better: the impl for `Box<T>` asks `T: Display`, and `dyn Error` answers that with "open".
- `run_in` does look into the impl's own type if the *called* function is a method of that impl (`header`): `Clone::clone` on a `Waker` itself. It does not for a bound, nor for conditions of conditions. `Impls::operation` goes through the same function (`handed.rs`, `through`), so `a == b` is answered in this way too.
- For drops it was seen: `drop_of_std` has a rule for `io::Error` and `Waker`. For calls it was not.
- `design-runs-independent.md`, line 44, says it right: "What can be called or dropped in the arguments *and* in each type that the proofs name". It names `io::Error` and `Waker`, and has the program `outside_print_io_error`. That program has to be among the judges here. The test `known/tests/given.rs` has `to_string` only for our own `Lamp`.
- **Rule:** *for each condition that an impl of `std` (or of another package) meets, look into its subject type and trait arguments as into an argument of the call:* `dyn`, `fn` pointers, and pointers without a type. Fields such as the raw pointer in `io::Error` are the gap that `drop_of_std` already gives. One function for both, so that calls and drops cannot differ. How many calls get a gap by it is to be counted: `io::Error` is frequent. It need not be a gap for ever: only what is made into an `io::Error` somewhere can be in it.

### Wrong or misleading elsewhere

**2. The page describes a rule that was replaced.** (read in page and code)

| The page | Built |
|---|---|
| `handed(..) -> Answer<Vec<Method>, Doubt>` | `run_by_std`, `run_in`, `through` |
| "all methods in impls of traits from outside whose header names the type" (line 87) | the impls that prove the bounds |
| "When lane `std` has the bounds of functions as well, they go the same way" (line 93) | that is done |
| `Drops { own, outside, open }` (line 40) | `Answer<Vec<Method>, Doubt>` |
| The `Drop` of a type of `std`: "everything in its arguments can be dropped. That is enough" | with the bounds of the `Drop` impl too (`BufWriter<W>` runs our `write`) |
| `rc::Weak` "drops none" (line 142) | not in `HOLD_NOTHING`. It is counted as a drop: too much, and safe |

The old rule is not just older. `design-runs-compared.md` lists three programs that break it. As the page has the title and the status "built", it should have the built rule, and the old one under "Other ways".

**3. "Left out is only the value that the code gives" (line 107).** (rustc ran it: `given.rs`)
`design-runs-compared.md`, line 23, decided the other way: it is dropped if something else is dropped, "rustc 1.101 forgets it only by a fault". The program confirms that 1.101.0 loses it. The code follows the comparison (`CodeValues::given`). That is right, since the fault can be repaired in any release. The page should say so.

### Stays open, or a cost

**4. The order of the two questions for an operator.** (argument; no program found that differs)
Here: first with the type of the right side, then with an unknown. rustc (`check_overloaded_binop`): only with an unknown. If one impl is left, it gives the expected type, and the right side is converted to it.
- If the exact question finds an impl and the open one finds just one, it is the same impl. If the open one finds several, rustc takes the right side as it is, which is the exact question. So for code that compiles I expect the same result.
- What can differ is the *type of the right side* if that is still open: a number, a closure, `Default::default()`. There only the open question helps, and it has to come first. That is an argument for rustc's order, and `design-unwritten-calls.md` has it already (row 3).

**5. What a program has once.** (rustc ran `start.rs`)
The page names the allocator. Two others are missing: the panic hook, which each `a[i]` and `1 + n` can run, and the result of `main` (`Termination::report`, `Debug` of the error). Today a gap in `stored.rs` stands for the second. `given.rs` says for the hook "no part of the answer". That is fine if one place collects these, and `design-clear.md`, line 81, does, without `main`.

**6. `T` stays open for all callers.** The page says so and why. `design-parameters-by-caller.md` takes it up. No fault, but the largest cost of this page.

### The hard questions of the order

- **Is it enough to follow the bounds?** With finding 1 repaired: yes, for stable traits.
  - *Specialization.* I searched `core`, `alloc` and `std` for specialised impls and read their headers, and two of the bodies (`slice/cmp.rs`, the comparison of `Rc`). They look at `Copy`, `Eq`, `TrivialClone`, `TrustedLen`, `Freeze` and the like, or at types of `std`. None calls a method of ours that no bound asks for. What `given.rs` says about it is right. It can only make *less* run: `Rc<T>` with `T: Eq` skips our `eq` for the same pointer.
  - *`TypeId`.* `downcast` compares and calls nothing. What comes out has a type that stands in the call.
  - *`dyn`.* Counted, but only where a signature shows it: finding 1.
- **Where does a drop happen that no page places?** One: the old value where the new one is converted. This page has it right (line 98 and following), the code and `design-unwritten-calls.md` do not. See there, finding 1.
- **Union, `ManuallyDrop`, arrays of length 0, growing types, `Copy`:** as in rustc (`needs_drop_components`, `open_drop_for_adt`).

## Contradictions

| This page | The other |
|---|---|
| Values in the call, line 87 | `design-runs-independent.md`, line 44: also in the types that the proofs name. The code follows neither fully |
| The value that the code gives is left out, line 107 | `design-runs-compared.md`, line 23; `design-reach-tree.md`, line 43 |
| Type of the right side first, lines 48 to 52 | `design-unwritten-calls.md`, row 3 |
| The old value counts "with its type" | `dropped.rs` and `design-unwritten-calls.md`, line 34: with the type of `new` |
| A future: `open`, line 79 | `design-runs-compared.md`: its parameters and all values of its body. The code still has `open`, which is safe |

## Departures from rustc

| rustc | ploke | Chosen? | Reason, gain | Cost | Verdict |
|---|---|---|---|---|---|
| Reads the body of each function of `std` for the filled-in types (`rustc_monomorphize`) | Bounds and signature | chosen | No bodies of `std` needed; holds for each release | Says too much; finding 1 | keep the idea, **change**: look into types that meet a bound |
| Operator: open question first (`op.rs`, `check_overloaded_binop`) | Exact question first | happened | Fewer unknowns | Open right sides wait | **change**, cheap: one order in both pages |
| `Try` is a trait (`expr.rs`, `lower_expr_try`) | A closed list of five types | chosen | Not stable, so nobody can add one | A new type in `std` is a gap, not a fault | keep |
| Drop glue for each type (`shim.rs`, `elaborate_drop.rs`) | A walk over the fields with a set of seen types | chosen | The same answer without MIR | Growing types end in a gap | keep |
| `needs_drop` says yes for `dyn` and `T` | A gap that names the type | chosen | Never "nothing" for something unknown | Open pieces | keep |
| A closure captures `a.b` (`upvar.rs`) | It captures `a` | chosen | No analysis of places | More drops, never fewer | keep |
| A drop where it happens (`scope.rs`) | "In this body, some time" | chosen | Panics are covered without extra work | Moved values count | keep |

## Sources

- Our pages: this one, `design-runs-compared.md`, `design-runs-independent.md` in full. `design-clear.md`, `design-types-in-code.md`: nearly all, long lines cut. `design-parameters-by-caller.md`: not read, only named by others.
- Our code: `operation.rs`, `drops.rs`, `handed.rs`, `given.rs`, `dropped.rs` in full. `known/tests/given.rs`: the list of calls and most of the comparison.
- Reference: `destructors.md`, `special-types-and-traits.md`, `type-coercions.md`, `operator-expr.md`, `loop-expr.md`, `await-expr.md`: in full, some without link lines.
- rustc: `place_op.rs`, `autoderef.rs`, `elaborate_drops.rs` in full. Only parts: `op.rs` (lookup and the rules for built-in operators), `rustc_ast_lowering/src/expr.rs`, `scope.rs`, `shim.rs` (drop and clone), `elaborate_drop.rs`, `ty/util.rs` (`needs_drop`, `needs_drop_components`).
- `rustc_ty_utils::needs_drop`, which the page cites: could not get it, the folder is not in the local copy. `rustc_monomorphize`, `upvar.rs`: not read for this review.
- std 1.101: `slice/cmp.rs` lines 225 to 395, `rc.rs` (comparison), `fmt/rt.rs` lines 20 to 110, `process.rs` (`Termination`), headers of the specialised impls. Bodies of `sort`, `collect` and `HashMap`: not read. For these I rely on the bounds and on ploke's own test, which runs them.

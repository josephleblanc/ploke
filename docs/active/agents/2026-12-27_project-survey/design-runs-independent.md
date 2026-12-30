# Independent design: code that runs although nobody wrote a call

2026-12-30, branch `wren/m-runs-second`. Written without reading the other design. Programs: [`counterexamples-runs-independent.txt`](counterexamples-runs-independent.txt), 78, all built and run with rustc 1.101.0. Names that start with `drop_`, `outside_` or `quiet_` are programs there.

## The choice

1. **Drops: by the types that are present, not by scopes and moves.** A body can drop every type of which it has a value. That needs types only: no order of steps, no lifetime of temporaries, no moves.
2. **Outside code: by what it is given.** A call outside is given *proofs* (each bound, with the impls of ours that prove it), *values* (what is callable or can be dropped in them) and *what was registered before*. It can run nothing else. Once a body of `std` or a package is read, the body answers and the proofs become its check.
3. **Both give steps** from one *instance* (a function with its type arguments) to another, or a gap with a limit, worked out over the whole program as in rustc's collector.

## Drops: the ways

| | **A. Scopes and moves**, as rustc | **B. Types present** (chosen) | **C. Who makes a value answers for it** |
|---|---|---|---|
| How | Lower to steps; schedule drops for each scope; follow which value is still there | The types of all values in the body, then what each type holds | The maker's list has the `Drop`, whoever drops |
| Broken by | Each forgotten rule is a hidden door: `drop_only_while_panicking`, `drop_moved_into_callee_that_panics`, `drop_rest_of_struct_update`, `drop_future_with_local` | `drop_iterator_of_for`, `drop_future_of_await`, if only written expressions count; `drop_behind_reference_only`, if type arguments of calls do not | `drop_behind_reference_only`, `drop_static_through_guard`, `drop_dyn_error_made_by_into`: `start` opens the door, `main` is blamed |
| Too careful | Least | `quiet_value_given_back`, `quiet_value_stored`, `quiet_manually_drop` | Refuses the maker for what others do |

**What B costs, measured** on rustc's MIR of `ploke-io`, `ploke-db` and `syn_parser` (12,618 functions, no optimization): 9,842 drop nothing (78%). By types present, without the result place, it is 8,332 (66%), and there are 1.7 times as many pairs of function and type (types that are dropped somewhere in these packages). Four types of ours with a `Drop` are held by value in 64 functions and dropped in 18.
**What decides:** such an extra pair does harm only if that `Drop` reaches a door *and* the function never drops it. Few do (below). A mistake in A is a missed door, a mistake in B needs a wrong type. A can be put on top of B later, to take single types away with a reason; B stays its upper bound.

**Values of a body:** each expression after conversion, each parameter and pattern, also `_`; each place that is assigned to; the iterator of `for`, the future of `.await`, the carrier of `?`. That this is all follows from `as_operand` in `rustc_mir_build`: what is no constant becomes a temporary with the type of the expression. References do not count. A result made in last position counts only if something else is dropped in that body: if that panics, rustc 1.101 forgets the result, which is a fault that can be repaired (`quiet_result_while_locals_end`).

**What a type holds** (`needs_drop_components`, `drop_tys_helper`), as `Nothing`, or steps and holes:
- `Nothing`: numbers, `&`, `*`, `fn`, `Copy`, unions, `ManuallyDrop`, `PhantomData`, `[T; 0]`. So `&Vec<?>` is `Nothing` although it has a hole.
- A struct or enum: its `Drop` as an **instance with its bounds**, then all its fields. So `BufWriter<W>` runs `write` (`drop_bufwriter_writes`), `PeekMut` `cmp`, `Splice` `next`, and `G<K>` with only a `PhantomData<K>` runs `K::bye`.
- A closure: every outer name that it uses by value. A future: its parameters and **all values of its body**, since any can be alive at an `.await`. A needs a second analysis for that.
- `Box<dyn T>`: see `dyn`. A parameter `T`: a step "drop `T`", filled in by the instance.
- A type that comes again adds nothing, but the walk goes on (`drop_field_after_own_recursion`).

rust-analyzer (`hir-ty/src/drop.rs`, `has_drop_glue`) has this walk with `None`, `DependOnParams`, `HasDropGlue`. It cannot be copied: an unknown type and what a future holds are `None` there. Its MIR has no drop for the old value of an assignment, and none while a panic goes up (`mir/lower.rs`). rustc's `needs_drop` says yes or no; which code runs is in the drop shims (`build_drop_shim`).

## Outside code: the ways

| | **A. By type**: a type that goes out takes all its impls of foreign traits along | **B. By what is given** (chosen for signatures) | **C. Read the body** (chosen where there is one) |
|---|---|---|---|
| Needs | The types of arguments | The signature with bounds | All bodies, down to foreign functions |
| Broken by | `outside_type_without_value`, `outside_impl_for_std_type`, `outside_type_of_our_impl`, `outside_collect_from_result_type` | Bounds alone: `outside_downcast_without_bound`, `outside_print_io_error`, `outside_registered_before` | A function pointer that is followed by its field: `outside_field_set_by_reference` |
| Too careful | `Lamp: Ord` counts for `v.len()` | `quiet_lazy_map`, `quiet_read_only_list` | Hardly |

A generic function can do with a `T` only what it is given. For each bound rustc picks one impl, then one for each bound of that impl (`codegen_select_candidate`). So for a call outside:

1. **Proofs.** Solve each bound of the function, of the impl around it and of its associated types. **Every impl of ours in the proof is given whole:** all methods, constants (`outside_const_of_trait`), supertraits, and the proofs for its associated and hidden types (`T::F: Go`, the future of an `async fn` in a trait). `Vec<(u8, Option<K>)>: Ord` leads through three impls of `std` to `K::cmp`. For `H: Handler` the proof has `F: Fn()` in it, so the function is found.
2. **Values.** What can be called or dropped in the arguments *and* in each type that the proofs name, also behind `&`: closures, `fn` pointers, `dyn`, private fields of foreign types. `io::Error`, `Waker`, `Command` and `LocalKey` have no type argument that tells, and hold code of ours.
3. **Registered before.** `std` has a short list, from a search of its statics: panic hook, allocator, what runs when a thread ends, and three that stable code cannot set (allocation error, start of a thread, captured output). They are edges of the whole program. In other packages it needs their bodies: without them everything ever given to that package counts.

C is the same graph with more nodes. A closure in `map` then counts where `next` runs.

## Common to both

**Generic code.** The summary of a body is written once, in its own parameters. An instance fills them in. The answer for `keep<T>` is the union of the instances that exist, for each caller its own (`quiet_generic_with_other_type`). One merged set of types for each parameter is cheaper and useless: `Vec::push` would drop everything. A program that compiles has no endless instances; if ploke meets one because it knows less, it stops at rustc's depth with a gap. A type that *outside* code picks for a method of ours is a hole.
rustc makes 66,719 instances for the library of `ploke-tui`, 5,340 of them for drops, without those already in its dependencies.

**`dyn`.** Behind `dyn T` is every type that *becomes* `dyn T`, or a `dyn` with `T` above it, anywhere in the program: conversions in bodies, also inside of generic code and in the last field of a struct (`H<L>` to `H<dyn T>`), and each type given to a body that was not read if it has the trait (`L.into()`). Not each type with the trait (`quiet_dyn_never_boxed`), and none that lacks `Send` for `dyn T + Send`. rustc collects at the same places (`create_mono_items_for_vtable_methods`).
**`fn` pointers.** Every function made a pointer with that signature; better, if it is read from a field, only those that are written to this field, as long as nobody takes a `&mut` to it. These sets and the instances let each other grow, so it is one loop that only adds.

**Partly known types. Each hole has a limit.** In a body that is not generic (else the types filled in come on top), a value has a type that this package *can get*, or one behind a `dyn`. It can get its own types and those of its direct dependencies. A further package counts if one of its types stands in a signature, field, impl or hidden type of one that counts; if it is only used inside of bodies, it does not. So a hole drops at most what these types hold, and all that became a `dyn`: one shared node for each package, `AnyDrop(package)`. A hole in a proof of `Ord` runs at most the impls of `Ord` there. **If the node reaches no door, all holes that lead to it are cleared, whatever the types are.**

**A package that was not read** makes the nodes open that it counts for, and each call into it, with its name as the cause. Generic code and `dyn` lead further: `drop_type_from_package_above`.

**Why the limit matters most.** The registry on this machine has 2,348 `Drop` impls. By a search of the text, 54 have a door within 20 lines, most of these in tests, for other systems, or only `abort`. What is left is short: `tempfile`, `hf-hub`, `cc`, killing a child in `tokio` and `async-process`. Of about 40 of ours, only locks in `xtask` and guards in tests are near one. What they call further down was not followed. So the question is not "what is dropped here" for every value, but "can one of these few be here".
"Every package below" would be too coarse: `tempfile` is below all that uses `cozo`, by way of `swapvec`, which keeps only an open `File`. `ploke-tui`, `ploke-eval` and `xtask` use `tempfile` themselves.

**"Nothing is dropped here"**, cheapest first: no value with a type other than `Nothing`; all steps lead to `std` code that only frees memory (the allocator edge); the node `AnyDrop` is harmless. Never from an empty list: each value has an answer.

## How one notices that it is wrong

1. **rustc's drops, for each body:** each `drop(..)` in the MIR has a type that is in our list. rustc's list of compiled instances (`-Zprint-mono-items`): each function of ours in it is an instance here, reached from the same roots. A missing one is a fault. This tests `dyn`, pointers and proofs over a whole program.
2. **Two answers of our own:** what a read body runs must be a part of what the proofs allow. No rustc is needed. It also finds special impls in `std` (`default fn`) that run more than the bound says; a search showed none, which is no proof.
3. **The stack at a door,** in the test suite: each pair of frames must be a step in the graph.
4. The 62 programs that open the door must never be cleared; of the 16 `quiet_*`, the number cleared is the measure. A planted fault (a `Drop`, one bound, one conversion to `dyn` taken away) must fail 1.

## What it refuses without need

| | With types only | With signatures of `std` | With bodies |
|---|---|---|---|
| Value moved on, given back, forgotten | refused, if its `Drop` reaches a door | same | same; way A would clear it |
| `v.len()` on a list of such values; a `map` that nobody runs | refused | refused | cleared |
| Any call of `std` with our types | open, limit "impls below" | proofs | exact |
| `Box<dyn Error>`, `Box<dyn FnOnce()>`: one door in the program counts for all | refused | refused | refused |

**The weakest point is the last line.** In a program with `tokio` all tasks are behind pointers. Its table has six pointers with one signature (`poll`, `dealloc`, `drop_join_handle_slow`, ..), so by signature dropping any `JoinHandle` runs every task. There the rule about fields is needed. After it, code that runs a task still runs all of them: a door in one spawned task counts for each `block_on`. The way out is a rule for code: what holds a door does not become `dyn Error`, `dyn Any` or `dyn FnOnce` outside of protected code.

## Assumed, not shown

- `unsafe` code of `std` and packages keeps to types: what is behind a raw pointer was given as a value or a proof. Ours is refused (U1).
- A `thread_local!`, `format_args!` or `select!` is expanded before this starts.
- The limit for holes ("can get") is argued, not tested on a whole program. Check 1 tests it.
- Cost: only the number of instances was measured, not the time or memory of the loop.

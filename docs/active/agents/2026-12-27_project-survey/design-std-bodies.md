# Design: what the functions of the standard library do

2026-12-30, lane `std`. Second half of [design-std.md](design-std.md). Built are [the steps that need no judgement of the bottom](#built-the-steps-of-a-function-2027-01-01): what a function of `std` calls, drops and is given to call, answered at our call. Where its Rust code ends is designed and not built: [the bottom](#the-bottom-of-std-box-h3). Question: for a function of `std` that ploke or one of its packages calls, what does it reach by itself, down to the foreign functions, intrinsics and assembly at the bottom? Until its body is read, `std::cmp::max` is "can't tell" like an unknown function.

## The idea

**Each function of `std` is read once for each toolchain, with its own parameters left open, and kept as a list of steps. A step that depends on our types stays a question and is answered at our call. A person judges the bottom, once for all of `std`, and not the thousands of functions at the top.**

## What was measured

The program `ploke` (default features, debug build), compiled together with the source of `std` and without inlining, then read from its machine code. "Function" is one in the source; the same function for several types counts once.

| | |
|---|---|
| Functions of `std` that ploke's own 13 packages call directly | 1,457, with 19,367 sets of types |
| From there all the way down | 5,897 functions, 171,006 with types |
| In the whole program, all packages | 10,504 functions, 304,188 with types |
| **Foreign names that all of `std` needs on x86-64 Linux** | **181**, 11 of them weak. ploke's packages reach about 100 |
| Also at the bottom | 279 intrinsics, 204 of them without a body; 15 places that make a system call by its number, each a constant; names given to `dlsym`; `asm!` |

So the bottom is a list of a few hundred lines.

**What the 1,457 do**, with panics and the allocator as edges of their own:

| | Functions |
|---|---|
| Arithmetic and memory only | 842 |
| The same, and they call what we give them (`T: Ord`, a closure) | 192 |
| A call through a pointer or `dyn`, nothing else at the bottom | 355 |
| Reach another foreign function: files, time, locks, random numbers, threads | 68 |

For 177 of them the answer differs with the types they are called with. The third line is too high: it counts a function as reached when only its address is taken, and some calls of `memcpy` as calls through a pointer. The next section has the right numbers.

**Edges that a program has once.** How many of the 1,457 reach a function that opens or changes files:

| Nothing cut | Panic cut | Panic, allocator and its error cut |
|---|---|---|
| 683 | 179 | 40 |

**The source, read with the tree of lane `calls`:** 31,842 bodies with 36,346 calls, 32,152 method calls and 23,830 operators. In 4,092 bodies (13%) something is not read, 3,609 of them in `core`. Nearly all are macros: `assert!`, `panic!`, `cfg!`, and those of the vector functions (`static_assert_uimm_bits!`, `simd_shuffle!`).

## The best case for steps

If ploke knew every type in `std` as well as rustc, what would the steps of the 1,457 say? What each function reaches is from the machine code above, with drops. What kind each step is comes from rustc's MIR of `std`, where the parameters are still open. Panic, allocator and its error are cut.

| The function | Functions | |
|---|---|---|
| Has only steps that are known. They can lead to a door | 779 | 53% |
| Asks something at our call: `T: Ord`, a closure, the drop of a `T` | 573 | 39% |
| **Stays open** | **101** | 7% |
| Not told: the names `FnOnce::call_once`, `call_mut`, `call` and `clone`, where our closures are called through `std` | 4 | |

Half of those that ask have 5 questions or fewer, one in ten has more than 66. This is an upper limit: a question that a function of `std` above it already answers is counted too. The most frequent ones are the drop of a `T` (428 functions), `FnOnce` (229) and `From` (208), counted without the questions inside of drops.

**How certain the 101 are.** 44 have no parameters: these are certain. The other 57 have parameters. 34 are open with each of the two or more sets of types that ploke uses, 23 are used with one set only. There the caller's type can be the reason and not the function. For five I saw that it is: `Option::insert`, `Result::inspect` and `RefCell::replace` drop the caller's `T`, and `Default` of `RefCell` and `RwLock` makes one. These ask and are not open. The other 52 are not checked one by one, so 101 is an upper limit and 44 a lower one.

**What they need.** I sorted the pointers into these five groups by hand, by their type and by where the MIR takes them from. [std-open-steps.tsv](std-open-steps.tsv) has each of the 101 with its group, its sets of types and its reasons, so that single lines can be checked. One function can need several:

| Where the pointer or `dyn` comes from | Functions | Need nothing else |
|---|---|---|
| A `dyn` that our code can have made: what an `io::Error` holds (its drop, 58 functions), `dyn Debug`, `dyn Error`, `dyn Any` | 74 | 6 |
| `Formatter`: the `dyn Write` that it writes to, and the values that it prints | 69 | 14 |
| **A parameter of the function itself**: `run_with_cstr(bytes, f)`, `Once::call(f)`, `reserve_rehash(hasher)` | 46 | 10 |
| A table or a name of C that `std` fills in one place: `OsFunctions`, `weak!` | 31 | 1 |
| A field of a constant: `LocalKey` | 13 | 2 |

So steps are enough, with two additions:

- **A call of an own parameter is a question like `T: Ord`.** The caller answers it, so a call has to say what it gives to such a parameter: a named function, a closure, its own parameter, or not known.
- **A function that is only handed on is a step of its own.** `Argument::new_display(&x)` runs nothing, but keeps the address of `Display::fmt` for whoever prints. With this counted as a call, 356 functions were open and not 94 (both without drops), most of them because of a panic message. It must not be dropped either: a panic message with a value of ours runs our `Display`.

The writer of a `Formatter` and the content of an `io::Error` are questions about the program as a whole, "which types become this `dyn`?", like the panic hook. The last two lines of the table are short closed lists.

**What this does not show:** how much of it ploke reaches with its own types (the second half of step 1). The names of the two sources were matched by package, trait, type and method: 8,918 of 9,287 were found, and none of those not found had a call through a pointer. Before drops were counted, `io::Error` was missing from the list without a sign.

## What ploke resolves with its own types (step 1, second half)

2027-01-01, `cargo xtask with-std count-calls --std`, std of 1.101.0, 190 s. The bodies of the five packages of the record are resolved with the keys that the record has (`StdRecord::add_to_itself`), so `Vec` in its own code and `Vec` in ours are one type.

| | Method calls with a complete answer | Known | Asks | Drops a `T` or `dyn` | Called value is a pointer or `dyn` | Open | All functions |
|---|---|---|---|---|---|---|---|
| core | 21,666 of 22,138 (97.9%) | 17,092 | 4,622 | 1,472 | 40 | 957 (4.0%) | 24,183 |
| alloc | 6,045 of 6,256 (96.6%) | 1,455 | 445 | 928 | 1 | 107 (3.6%) | 2,936 |
| libc | 60 of 60 | 464 | 27 | 0 | 0 | 5 (1.0%) | 496 |
| hashbrown | 1,140 of 1,160 (98.3%) | 375 | 35 | 204 | 2 | 27 (4.2%) | 643 |
| std | 5,689 of 5,961 (95.4%) | 2,455 | 264 | 823 | 12 | 171 (4.6%) | 3,725 |

Each function stands under the worst of **its own** steps. What the functions that it calls do is not in these numbers.

**The functions that ploke's own packages lead to**, matched by name: 1,204, of which 630 have known steps only, 62 ask, 421 drop something of the caller, 7 call a pointer or `dyn`, and **84 are open**. 205 more could not be matched. Nearly all of these are methods of traits (`Clone::clone`, `From::from`), where our call names the trait and not the impl. 70 are constructors and constants.

**Why the 84 are open** (one function can have several causes):

| Cause | Functions | Example |
|---|---|---|
| Generic functions and types declared inside of a function. They have no node, see [design-items-in-code](design-items-in-code.md), step 3 | about 40 | `fn check<T>(f: impl FnMut(T) -> bool) -> impl FnMut(..)` in `Iterator::all`; `DropGuard` in `Vec::retain_mut` |
| The name of a called function that a macro made counted as a dropped value. Repaired after this run | 14 | `assert_eq!` in `ExactSizeIterator::len` |
| The derive `ConstParamTy`, which only the compiler has and which stands on one enum of `core`. It counted as something that can give any type a method, also one known only as `T::Item`. Repaired after this run | 12 | `str::find`, `Peekable::peek`, `Iterator::cmp` |
| A name in a `pub macro` means what it means where the macro is defined; ploke looks it up at the call | 5 | `const_eval_select!` in `f32::clamp` |
| Types that only the compiler gives: `DiscriminantKind`, `Pointee` | 3 | `mem::discriminant` |
| Intrinsics without a body | 3 | `mem::transmute` |
| Packages without a record: `rustc_demangle`, `addr2line`, `object` | 3 | `Symbol::name` in a backtrace |

**What follows for step 2:**

- Types are not the obstacle. Most of the open ones have one cause, and it has a design.
- An intrinsic, with a body or without, is a name of [the bottom](#the-bottom-of-std-box-h3) and never "has no steps".
- The leads of our code have to name the impl of `std` and not only the trait's method, or a third of the calls cannot use the record.
- Judged by nothing yet: rustc's MIR of `std` is the witness for it, in step 2.

## What is stored

For each function one of: *steps*, *not read*, *each impl has to give it*, *a name of [the bottom](#the-bottom-of-std-box-h3)*. A step is one of:

1. a known function, with its type arguments in terms of the parameters around it;
2. a method of a trait on a type that has a parameter in it (`T::cmp`, `<Vec<T> as SpecExtend<T, I>>::spec_extend`), so also each choice between special impls;
3. a call through `dyn` or a function pointer, with where that comes from: an own parameter, a field, a constant;
4. a value that is dropped, with its type;
5. a name of the bottom, also those of a panic and the allocator;
6. a value that becomes a `dyn`, with its type (not built: a function that does this is not read);
7. a function that is handed on and not called;
8. a gap, with the same reasons and places as in our own code.

Two rules for what is kept. An `if` on a `const` parameter or on `size_of::<T>()` chooses between two branches, and the steps of both are kept. A method of a trait on a type with a parameter stays a question even if `std` has only one impl today, since our code can add one.

**Steps and not the tree.** This differs from what I wrote before. A generic body is checked without knowing its callers, in rustc too (`typeck` once, `Instance::try_resolve` for each use). So the caller's types can only decide which impl a step means, and kind 2 keeps that open. The tree would add about 800,000 parts and no answer. Should something else need it, it is made again from the source.

The form of the record goes to version 2. It stays one file for each toolchain and target, outside of the project's database, and no stored table changes. Size and memory are measured in step 2; entries stay as bytes until asked for.

## How an answer is made

- **Inside `std`, once:** functions that can call each other form a group (as in `design-check-reach.md`). Each group gets the names of the bottom, the edges and the gaps below it, and the open questions of kinds 2 to 4 in terms of its own parameters.
- **At our call:** the arguments are put in, and only the questions are asked, by the solver that answers for our code. Walking every function with its types, as rustc does, would be 171,006 walks for ploke. If questions grow without end (a function that calls itself with a larger type), the answer is a gap.
- **`dyn`:** every type that is turned into this `dyn` in the program, the rule of lane `runs`. It is needed inside `std` too: `fs::read` opens the file in a closure that it hands on as `&dyn Fn`, and its machine code shows `read` but not `open64`. `core::fmt` is one of the largest cases: 69 of the 1,457 go through `Formatter`, which writes to a `dyn Write`.
- **Three answers of different types:** reaches these, clear, open for these reasons. "Can panic" and "can allocate" stay in each of them.

**Panic and the allocator** are names of [the bottom](#the-bottom-of-std-box-h3). What a program has once is checked once for the whole program: who calls `set_hook` and with what, `#[global_allocator]`, and the hook of `std` itself. Two things stay with the caller: the drops that run while a panic goes up, and `Display` of a value of ours in the message, which the hook runs.

**Links that no path shows:** `extern "Rust"` names (16 in this program, such as `__rust_alloc` and `rust_begin_unwind`) and lang items are found by a closed list and by `#[lang]`. A new one is an error when the record is made. `cfg` is decided for the target, as today.

## How it is judged

| Witness, in `xtask` only | What it has to show | Cost |
|---|---|---|
| rustc's MIR of `std` | Each call and drop in it is a step of ours. More steps than rustc are counted too | 18 s, 262 MB on disk. Needs `RUSTC_BOOTSTRAP=1` and runs the build scripts of `std` |
| The program above | What a function reaches in machine code, we say too | 2 min 40 s, 2.7 GB on disk; reading it 1 to 2 min |
| Planted faults | A call, a drop or a `cfg` taken away makes one of the two fail | |

Resolved, open and missed are reported apart, and open ones by how many of our functions they keep from being cleared. The reader of machine code needs tests of its own: it was wrong three times before the numbers above, each time without a sign.

### First runs against the MIR (2027-01-01)

`cargo xtask with-std count-calls --std --mir` compares each call and drop in rustc's MIR of `std` with our steps. A call of rustc that ploke neither has as a step nor leaves open is "unsaid", and the command then fails.

| Run | Unsaid | What was wrong |
|---|---|---|
| First | 2,215 | Missing in ploke: what `?` and `for` run, `a..=b`, `Trait::method(x)`, `Trait::<T>::method(x)`, a text as a pattern |
| Second | 115 | Mostly functions inside of functions and impls that overlap |
| Third | 8 | All 8 were faults of the judge, which are repaired. It has not run again since |

The third run compared 36,073 calls and 4,456 drops in 10,834 functions: 32,612 calls are steps, 2,916 are chosen by the caller, and 429 are missing in a function that has a gap. ploke names 866 steps more than rustc. 36,399 bodies in the MIR fit no function of ploke (closures, derived code, code that is made for each type), so this says nothing about them.

Of the 1,213 functions of `std` that ploke's own code calls, 572 still reach a gap. The largest causes: types that `std` writes inside of a body, `std::simd`, `try` blocks, bounds for every lifetime, `asm!`, and the three packages without a record (`object`, `addr2line`, `rustc_demangle`).

## Other ways

| | Why not |
|---|---|
| **rustc's MIR as the source**, not the judge | The strongest other way: exact, 18 s, and it removes the weakest point below. But the owner wants no nightly rustc in the product, its text has no fixed form, and it runs build scripts. It could make a record that is *shipped* with ploke, which is question 21 |
| **Machine code as the source** | Knows only functions with types that exist already, and does not show what is behind a pointer |
| **A list of harmless functions, by hand** | 1,457 lines today for ploke alone, more with each edit, and a wrong line says "clear" |
| **`std` as three more packages in the graph** | Read again at each start |
| **Each call walked with its types** | Exact, and what rustc's collector does (`items_of_instance` and `collect_items_rec` in `rustc_monomorphize/src/collector.rs`), but for one program and not for each function |

What rustc and rust-analyzer do, read in their source (rustc at the commit of 1.101.0, rust-analyzer on 2026-12-30):

- `Instance::try_resolve` (`rustc_middle/src/ty/instance.rs`) finds the code that runs for a method of a trait. For `Debug::fmt` on a parameter `T` it gives `Ok(None)`: not known here. That is our "asked at our call".
- The cycle check of the MIR inliner is nearest to our question. `mir_inliner_callees` (`rustc_mir_transform/src/inline/cycle.rs`) keeps for each function the pairs of callee and type arguments, with the parameters left open, and `process` puts the caller's types in before it resolves each. These are our steps. Two differences: it skips what it cannot resolve, and it skips calls through a pointer. We have to report both as open.
- The collector counts a function as used where its address is taken, and all methods of a trait where a type becomes `dyn`. Drops are uses too.
- rust-analyzer lowers the bodies of `std` like those of any crate and runs them in its interpreter. Foreign functions are nine names by hand in `exec_extern_c`, and intrinsics are in `exec_intrinsic` (`hir-ty/src/mir/eval/shim.rs`). It has no question like ours.

## Weakest points

- **How well ploke works out types inside `std` is not known.** `std` uses special impls, `unsafe` and nightly forms more than any package. Step 1 measures it.
- **Solved: the prelude led out of the source (2027-01-01).** While `core` itself was read, `Some`, `None`, `Ok` and `Err` led to the table of `std` that is written by hand, and the signature around them to the source: two types that have to be equal and were not. Now the bodies are read in a second pass, after the record is made, and each type and trait of the source has its key in the record (`Keys`, `impls/known.rs`). So `Some`, `core::option::Option::Some`, `crate::prelude::v1::Some` and the signature have one type, and the traits of operators and of the prelude are those of the source too. Private fields and methods, which the record shows to nobody else, are seen in this pass by who may name them.
- **Special impls.** ploke's solver does not know that one impl can be more special than another. Where two of `std` fit, both have to count as steps.
- [The bottom](#the-bottom-of-std-box-h3) is judged by hand, and `unsafe` in `std` is trusted.
- All counts are for one program, one target, and a debug build with its extra checks.
- What this settles of ploke's own functions is not known. The limit today is 686 of 3,734 in eight packages.

## Whose names the bodies use (2027-01-01)

In the code of `core`, `Option` is an item of the package itself (`TypeKey::Own`), while a literal, an operator and each trait that the language knows lead into the record (`TypeKey::Std`). One type must not have two keys. Two ways:

| | Means |
|---|---|
| The record gives its items the nodes of the package (`Ours` in `known/stored.rs`, as for a package that its own tests meet again) | `Drop`, `Fn`, `Deref` and others become `TraitKey::Own`, and each place that asks for a trait of the language has to know both |
| **The package's items get the keys of the record** | Bodies of `std` are read as code that stands outside of it and may see all that is private. Fields, methods and impls come from the record, as at our calls |

**Taken: the second.** What a call means is then a `StdItem` with type arguments, and that is the step that is to be stored. It needs one table, from each node of `core`, `alloc` and `std` to its key, which the maker of the record has (`Numbers` in `known/make.rs`).

Both readers of `std` use this one table (`Keys`, `known/keys.rs`): the one that makes the record, and the one that only lists (`Impls::lists_runs`).


## What a step is (step 2, first part)

**This is a list for `count-calls --std`, and no answer of `check-reach` comes from it.** Its steps (`StdRun`) are not those that the record keeps (`Code::Steps`, see "Built" below), which are the only ones with a verdict. The list covers more forms (`?`, `a..=b`, special impls, `unsafe`) and is compared with the MIR of rustc; the record is stricter, and reads no `unsafe`. Step 6 of [the bottom](#the-bottom-of-std-box-h3) makes one of the two.

`impls/std_runs.rs` and `bodies/std_runs.rs`. Only when the code of `std` itself is read to be listed (`Impls::lists_runs`), each place in a body lists the function of `std` that runs there. No answer about other packages changes. A step (`StdRun`) is one of three:

| Step | When | Example |
|---|---|---|
| `One(item)` | exactly one function | `self.len()` on a `Vec` |
| `Impl(id)` | any function of this impl, with the defaults of its trait that it does not replace | a value handed to a function that asks `T: Write` |
| `Behind(type, trait)` | the function is chosen when the program runs | a method of a `dyn Write`, a call of a `fn()` |

- **A parameter gives no step.** In `fn f<T: Display>(t: T) { t.fmt(..) }` the function is chosen by whoever calls `f` with a `T`. When `std` does it, the caller's step names the impls for that type. When our code does it, the answer for our call has to (step 3). The same holds for the drop of a `T`.
- **Special impls.** `std` has impls that overlap (`default fn`). rustc takes the most special one that fits, after it knows all types. The solver does not know this and takes the first. A step therefore lists every impl of `std` whose header fits once its parameters are open. This can only name too much.
- **What is not known is a gap**, with its cause, never an empty list. A function with a gap is "can't tell".
- **A function without code** (one of C, or an intrinsic of the compiler) is a name of [the bottom](#the-bottom-of-std-box-h3).

## Steps

1. **Measure before the format is fixed.** The best case is measured, see above; it does not need our types. What is left needs the types of expressions (lane `calls`). Read the macros above, work out the types in the bodies of the 5,897 functions, count known, asked at our call, and open. Each is reported by how many of the 1,457 functions it concerns, not only by steps. Done on 2027-01-01, see above. The owner has said since that open designs do not hold up the work, so step 2 goes on and the numbers stand here for their review. The independent design is written (`design-outside-independent.md`).
2. Steps in the record, and [the bottom](#the-bottom-of-std-box-h3), which has steps of its own. In work: the record has the steps of functions without `unsafe` (see "Built"). The wider list of `count-calls --std` is not stored.
3. Answers for groups (one summary for each function, step 4 of the bottom), used by `check-reach` in place of "a path outside".
4. The other packages linked into `std` (`object`, `addr2line`, `unwind`, ..). `hashbrown` and `libc` are in the record.
5. Both witnesses with planted faults.

## Built: the steps of a function (2027-01-01)

`Option::map` is a `match`, a call of `f`, and the drop of what it was given. Its author did not know `T` and `F`, so these are questions: what does this closure do, what does this `T` drop? The record keeps them (`Code::Steps`, `impls/known.rs`), and each call of ours answers them with its types (`impls/steps.rs`). `x.clone()` of an `Option<Own>` then leads to `Own::clone` for certain, and to `Option::clone` as `quiet`: code that was read and that adds nothing. An empty list, as for the `clone` of `u8`, is the simplest case. It needs no name of the bottom and no answer of a person.

**A question that has no answer leaves the whole call as it was**, one of a function that nobody has read. That holds for each function of `std` below it too.

**How a function is read.** When the record is made, ploke's own reader of code goes over every body in the packages of `std` with the types that the author sees. `is_quiet_expr` (`known/quiet.rs`) names each kind of expression. Then all that the code leads to has to be known (`type_resolution_v2/bodies/steps.rs`), and each function of `std` that it calls by its path has to be read too.

| A step | The question | Without an answer |
|---|---|---|
| A call of a function, with its types | What does that one run? | It is not read |
| A method of a trait: `x.clone()`, `T::clone`, `a == b`, `*x`, `for` | Which impl do the types choose? | Only the caller of our function knows the type; several impls fit; `dyn` |
| A call of an own parameter: `f(x)` | Whose code is it? A closure and a named function count where they stand in our code | `fn` pointer, `dyn`, a parameter of our function |
| A value that can be dropped | What does this type drop? | A part of the type is not known |

| Read | Not read, so the call stays open |
|---|---|
| `if`, `match`, `&&`, `loop`, `while`, `for`, `break`, `return`, closures | `unsafe`, also as an empty block; `unsafe fn`, intrinsics, a foreign ABI: read with step 4 of [the bottom](#the-bottom-of-std-box-h3) |
| Fields, private ones too, `&`, `*`, casts, tuples, arrays, structs, `=` | What can panic: arithmetic, `x[i]`, `-x`; and `panic!` itself, which ends in `unsafe` |
| `==`, `<`, `!`, calls and methods, private ones too | `?`, `a..b`, `[x; n]`, `async`, `const` and `try` blocks: nobody has looked at them yet |
| Macros that ploke expands | Other macros, an item inside of the code |
| | `default fn`: another impl can have its own (`impl_item_is_final`, `rustc_hir_analysis/src/check/check.rs`) |
| | An attribute of which nobody has said that it does nothing |

For a tuple rustc makes the code of `clone`, one call for each part (`build_clone_shim`, `rustc_mir_transform/src/shim.rs`), and so does ploke.

**A closure that `std` makes** is in the steps with what it holds (`StepArg::Closure`), and a function that drops it has one step for each type held. rustc drops a closure as the tuple of what it took from around it, wherever it is dropped (`open_drop`, `rustc_mir_transform/src/elaborate_drop.rs`; `NeedsDropTypes::next`, `rustc_ty_utils/src/needs_drop.rs`); a part that is only a reference drops nothing, and a function named as a value holds nothing. So `Option::get_or_insert(value)`, which is `get_or_insert_with(|| value)`, asks our call for the drop of that value, as a `Drop` of a `T` does; before 2 Jan that closure was dropped without a word (case 39). A part that is not known makes the function one that is not read. In 1.101 every closure that is read holds a reference at most (`a_closure_in_the_steps_of_std_holds_a_reference_at_most` in `tests/whole.rs`): the functions whose closure holds a `T` by value, such as `Option::get_or_insert`, `Iterator::eq_by` and `Intersperse::fold`, are not read for an `unsafe` block or a function inside of their code, so their programs stay "can't tell" until step 4 of [the bottom](#the-bottom-of-std-box-h3). Then they are found, and not cleared wrongly.

**How it is judged.** `tests/steps.rs` has over 90 calls of `std` with types of ours. For each, rustc prints what it makes code for (`-Zprint-mono-items`): each function of ours in that list has to be in the answer, and each one of `std` has to be one that was read. The same file has the calls that must stay open. This judge found two faults while this was built: `==` of an `Option<Own>` lost `Own::eq`, since both have the path `PartialEq::eq`, and what a `for` makes and drops was no step. `tests/quiet.rs` has each kind of expression, for a `std` of a few items. `tests/closures.rs` has each side of what a closure of `std` holds, for a `std` of a few items. Since 2 Jan (case 41) all of these run in the suite: the record of the real `std` comes from the cache of the user, as `with-std` keeps it, and is made from `rust-src` if it is not there, so a machine without that component fails and says so instead of skipping them.

**What is still coarse.** That a value was moved away is not looked at, as in our own code, so `Some(x.clone())` "can drop" an `Own`. In our own code `?` counts as part of the language, apart from its `From::from`; a function of `std` that has `?`, a `try` block or an `await` is not read, as the table says.

**Programs.** 31 programs `inside_*` in `tests/rustc_reach/fool.txt` open a door from a `clone`, `eq`, `cmp`, `hash`, `default`, `drop`, `from` or closure of ours that `std` runs inside of an `Option`, `Result`, tuple, reference or `Ordering`. None is called clear: 22 are found and nine are "can't tell". Each has a twin without the door, `quiet_inside_*` in `harmless.txt`: 21 are cleared, ten are not. What is open, and why:

| | Reason |
|---|---|
| `Result: PartialEq`, `partial_cmp` of a tuple, `max` and `<` by `cmp`, `Hash` of an `Option`, a `Hasher`, the allocator | An intrinsic or `unsafe`: [the bottom](#the-bottom-of-std-box-h3) |
| The drop inside of an `Option` or `Result` | In the programs with a door only: it counts as possible, not as certain |
| A `T` of our function, a `fn` pointer | Only the caller knows it |
| `hash` of a reference with `DefaultHasher` | Its code is `unsafe`: the same |

Since 2 Jan (case 40) the suite judges these programs, and the eleven below, with the record of `std`, as `cargo xtask with-std check-reach --programs` does: `what_std_runs_of_ours_is_judged_with_the_record` in `xtask/src/reach/programs.rs` expects each answer (22 found, 13 "can't tell"; 21 cleared, 17 not), so a change that makes the steps of `std` answer nothing turns it red. Without the record the same command ends with "not missed any more, take them out of `KNOWN_MISSED`: quiet_inside_option_clone_from": that entry is missed only with the record. Four programs `inside_closure_*` and seven twins `quiet_inside_closure_*` are the sides of the closure rule with the real `std`: `get_or_insert` of a value and of a reference, `Intersperse::fold` with a separator that holds a `T`, `eq_by` with a closure of ours, `OnceCell::get_or_init`, `slice::fill`, and `get_or_insert_default` (a function handed on by name). With the record (`with-std check-reach --programs`, 2 Jan) the four that open the door are `can't tell` and the seven twins are not cleared, each for a function that is not read.

**A name that is not the one of `std`.** As long as `drop(1u8)` was "not read", it did no harm that ploke took `drop` for that of the prelude beside an item that it had not read. Now it would say "clear". An item of the module comes before packages, the prelude and the built-in types (`resolve_ident_in_lexical_scope`, `rustc_resolve/src/ident.rs`), so such a name is open if something unread can have it, here or behind a `*` import:

| Unread | In code | In a signature, field or header |
|---|---|---|
| An item that a build script decides, `#[cfg(loud)] fn drop(..)` | Open for its name, as a value, type or macro | The same |
| `#[cfg(loud)] use all::*` | Open for the names in `all`; for each name if `all` is not of this package | The same |
| `use low::*` and `use Mode::*`, where a build script decides the module, the enum or a variant | Open for each name that it has not | The same |
| A file that is missing | Open for each name | Open for each name |
| A macro call that is not expanded | Open for each name | **Still taken as that of `std`.** A wrong "clear" needs a macro that makes a type called `Option` or `u16` |

The rule is asked in one place, where a lookup goes on to what is further out (`Place::lookup_once`, `resolve/unresolved.rs`), so it also holds for a block, for the path of a `use`, and for a `#[cfg(loud)] extern crate self as core;` in the whole package. In a `use`, what can have any name does not count for the first name, as in `use Mode::go`: rustc refuses it if a macro makes a `Mode` and a `*` import has one too (E0659). In `use self::Mode::go`, in `use low::Mode::go` and in edition 2015 rustc takes the nearer one and says nothing, so there it counts.

`thread_local!` makes a value for each name in its brackets. These are read from the text, each with its visibility (`local_statics`, `parser/nodes/unread.rs`); any name counts if the text is not what `thread_local!` takes. Whoever uses such a static has a gap with its name, and its first value and its `Drop` are behind that gap. There is no link to them.

In the block of a const this costs a little: `proptest` has `#[macro_use] extern crate rusty_fork`, a package with dependencies, so a derive called `Clone` can be that of a procedural macro there, and could make a second `FloatTypes` beside the impls of `bitflags!`. rustc takes the one in the block (`own_type_hidden_in_a_block_by_what_a_derive_makes` in `tests/rustc_reach/hidden.txt`). So the header of `impl FromIterator for FloatTypes` is open, and with it `Vec<_>: FromIterator<&str>` in the members that use `proptest`.

Members are the same: `#[cfg(loud)] fn fill(&self)` in an impl without a trait leaves the `fill` of a trait and of `Deref` open (`Unread::members`, `resolve/impls.rs`).

The last box is open on purpose: to fill it would change what 13 tests expect, and is for the owner or the orchestrator to decide.

## What more of `std` is worth, and what the bottom is worth (2027-01-01)

Measured with `check-reach` on ploke itself, at 36e29c019. For each piece of code, all doubts on all its ways were written down, each with the type: `String: Clone`. The clone of an `Option<String>` counts as two, `Option: Clone` and `String: Clone`. 55,898 pieces are "can't tell". **17,095 of them have no other reason than `trait-item` and `std`**; the rest of this section is about these. 2,485 of them are tests.

| What is known of `std` | Ends in | Settled | More |
|---|---|---|---|
| **Group a**: code that can be read as it is | `match`, fields, calls of other such code and of ours | **803** | |
| and numbers, slices, reading a `String`, `Vec`, `BTreeMap` | intrinsics, `unsafe` on pointers | 7,320 | 6,517 |
| and making, cloning, dropping these | the allocator | 13,674 | 6,354 |
| and `Arc`, atomic numbers | atomics | 14,330 | 656 |
| and `HashMap`, `HashSet` | the same, and random numbers for `RandomState` | 14,738 | 408 |
| and locks, `Once`, time, environment, `Formatter`, files | the system, or a pointer that hides what it calls | 15,359 | 621 |
| and traits of other packages, or of ours with an open type | not `std` | 17,095 | 1,736 |

**So what ends at the bottom is worth up to 13,935 pieces (the four lines after group a), and everything below it 803.** 9,669 of the 13,935 need nothing of group a. Without an answer for the bottom, 95% of these doubts stay, however well `std` is read. The reverse holds too: with the bottom alone few of them go, see [what the trials say](#steps-of-the-bottom).

These are upper limits. A group counts as known for all types; where our own `Hash` or a closure with a door is behind it, the piece becomes "forbidden" or stays open. Each function was sorted by its path and not followed by a tool: of group a I read `Option` and `Result` in the source, the others I know by what they do. Pieces that also have `drop`, `deref` or `operator` as a reason are not counted here, and H3 takes `std` away from those too.

**Group a in order of gain.** "Alone": only this one is missing. "Together": with all lines above it.

| | Pieces with it | Alone | Together |
|---|---|---|---|
| `Option::as_ref` | 563 | 165 | 165 |
| `Option::as_deref`. For a `String` inside it needs H3 | 317 | 82 | 247 |
| `Into::into` with an impl of ours | 183 | 77 | 324 |
| `Option::is_some` | 201 | 72 | 396 |
| `Option::map` | 636 | 31 | 439 |
| `Option: Clone` | 1,704 | 39 | 478 |
| `Option::is_none` | 125 | 34 | 516 |
| `Option: PartialEq` | 475 | 32 | 551 |
| `PhantomData: Clone`, `: PartialEq` | 79, 55 | 34, 33 | 618 |
| `Option: Default` | 185 | 30 | 649 |
| `unwrap_or`, `and_then`, `is_some_and` of `Option` | 327, 291, 206 | 5, 3, 6 | 701 |
| The others, at most 10 more each | | | 803 |

**What needs H3, in order of gain, with group a known.** The first 25 of about 820 lines:

| | Needs | Pieces with it | Alone | Together |
|---|---|---|---|---|
| `Vec: Drop` with its memory (so `String`, `PathBuf` too) | allocator | 7,369 | 469 | 573 |
| `String: Clone` | allocator | 2,955 | 10 | 1,679 |
| `String: PartialEq` | pointers | 1,586 | 668 | 2,469 |
| `String: Deref`, `as_str` | pointers | 2,043 | 416 | 2,930 |
| `slice::contains` | pointers | 1,246 | 418 | 3,832 |
| `Vec: Clone` | allocator | 1,265 | 0 | 4,358 |
| `PathBuf: Clone` | allocator | 985 | 3 | 5,047 |
| `str: ToString` | allocator | 1,183 | 21 | 5,621 |
| `Vec: Deref` | pointers | 1,443 | 174 | 5,832 |
| `slice::iter` | pointers | 1,355 | 4 | 6,090 |
| `str: PartialEq` | pointers | 524 | 110 | 6,272 |
| `str::contains` | pointers | 342 | 71 | 6,465 |
| `BTreeMap: Drop` | allocator | 870 | 13 | 6,591 |
| `PathBuf: PartialEq` | pointers | 323 | 81 | 6,766 |
| `Arc: Drop` | atomics | 785 | 6 | 6,887 |
| `String: Ord` | pointers | 247 | 149 | 7,055 |
| `Arc: Clone` | atomics | 278 | 0 | 7,222 |
| `Vec: PartialEq` | pointers | 217 | 2 | 7,387 |
| `Box: Drop` | allocator | 638 | 0 | 7,506 |
| `Vec::len` | intrinsic | 346 | 113 | 7,637 |
| `PathBuf: Deref` | pointers | 580 | 76 | 7,716 |
| `OsStr::to_str` | pointers | 181 | 114 | 7,830 |
| `Vec: Index` | pointers | 296 | 72 | 7,939 |
| `Arc: Deref` | pointers | 257 | 49 | 8,049 |
| `HashMap::get` | pointers, and calls `Hash` and `Hasher` | 232 | 39 | 8,154 |

The list is long and flat after that. So the kinds of the bottom are to be answered, and not single functions.

**Special impls come on top.** About 140 functions of `core`, `alloc` and `std` are `default fn`. Which one runs depends on the type, and ploke leaves all of them open. Among them are the ways to compare, clone and search slices, and `to_string`. So `String: PartialEq`, `Vec: Clone` and `slice::contains` need the bottom **and** this choice (`specialization_graph`, `Ancestors::leaf_def` in rustc).

## The bottom of `std` (box H3)

2027-01-02. **Built: the guard of rule 9** (`xtask/src/reach/c_names.rs`), the first half of step 1. **Nothing else of this section is.** It says how `check-reach` answers where the Rust code of `std` ends. Words: the **bottom** is what has no Rust code to read: a C function, a system call by its number, an *intrinsic* (a function that the compiler makes itself), assembly. A **door** is a forbidden function.

### The question

```rust
struct Lamp;
impl Drop for Lamp { fn drop(&mut self) { door() } }
fn start(all: &mut Vec<Lamp>) { all.truncate(0) }   // `unsafe { ptr::drop_in_place(rest) }` inside of `std`
fn calm(all: &mut Vec<u8>) { all.truncate(0) }      // the same code of `std`, and nothing of ours
```

rustc 1.101.0 ran both: `start` opens the door, `calm` runs nothing of ours. ploke says "can't tell" to both, since it reads no function of `std` with `unsafe` in it. Two easy answers are wrong. "`unsafe` in `std` is trusted, so it is harmless" clears `start`. Reading the code as it stands can do so too: `drop_in_place` calls `drop_glue`, and the body of that is **empty**, with the comment "Code here does not matter - this is replaced by the real drop glue by the compiler" (`core/src/ptr/mod.rs`).

The owner has settled: `unsafe` of the pinned `std` is trusted, as long as what of ours it can run is still followed. A name at the bottom without a line is an error. Only Linux on x86-64.

### How Rust defines it, and what rustc and rust-analyzer do

- **`unsafe` gives rights to the author and no new way to run code.** The Reference lists what it allows ([unsafety](https://doc.rust-lang.org/reference/unsafety.html)): follow a raw pointer, a `static mut`, a field of a `union`, call an `unsafe fn`, and a few more. rustc checks the word before it makes MIR, its form for the next steps (dev guide, "Unsafety checking"), and then drops it: `let Block { .., safety_mode: _ }` in `rustc_mir_build/src/builder/block.rs`. In MIR only a call, a drop, a failed `assert` and `asm!` run something (`TerminatorKind`, `rustc_middle/src/mir/syntax.rs`).
- **What runs in place of the source** is a closed list: `resolve_instance_raw` (`rustc_ty_utils/src/instance.rs`) gives an intrinsic, drop glue, or a shim, which is code that the compiler writes (`InstanceKind`, `ShimKind` in `rustc_middle/src/ty/instance.rs`), and only then the item. Impls that no source has are chosen in `resolve_associated_item`, same file. The table below rule 9 has them all. An intrinsic *with* a body can still be replaced by the backend's own version (`visit_instance_use` in the collector).
- **rust-analyzer's interpreter has the same order** (`detect_and_exec_special_function`, `hir-ty/src/mir/eval/shim.rs`): intrinsics, `extern "C"`, the allocator by its attributes, lang items (`drop_in_place` runs the drop of its type), `Clone` of tuples and closures; then the body. An unknown C name is an error there ("unknown external function"), never nothing.
- **What a C function does, no text of Rust says** ([external blocks](https://doc.rust-lang.org/reference/items/external-blocks.html): it is the author's promise). The list is our own design.

### The rule

> **The word `unsafe` changes no step. A body of `std` with it is read like any other. What is trusted is that types and pointers are what they claim to be, and nothing else. Where the source ends, a name is kept, and each name needs a line with a reason.**

| # | Rule | Otherwise | Checked by |
|---|---|---|---|
| 1 | An `unsafe` block, an `unsafe fn` and a raw pointer are read with the steps that there are: a call, a called value, a drop. `*p = v` drops the old value, for a raw `p` too. **A drop counts on each way out, also on the way up after a panic**: `v.insert(3, x)` on an empty `Vec` drops `x` inside of `std`. The steps have it today, since they do not ask whether a value was moved away. Whoever adds that question has to keep it | A kind of expression that nobody named: not read | The MIR of `std` (`count-calls --std --mir`), which has the drops of the way up too; `bottom_insert_unwind`, `bottom_btreemap_unwind` |
| 2 | **Before its source is read, a function is looked up in the closed list of those whose source is not what runs**: the table below. An intrinsic is a name of the bottom, with a body or without | Not read | A test over all of `std`. Each function with a `lang` of its own or an allocator attribute has one of three answers: replaced, as in the table; its body counts (`Range::new`, `panic_fmt`); or it is a method of a trait (`next`, `branch`, `from`, `clone`: 15 of about 50), and the types choose the impl, as today. One without an answer is not read, and the test fails |
| 3 | A name of the bottom is a step. The record says *which*, never *whether it is harmless*. So a changed line needs no new record | | |
| 4 | **The check asks the list, with the name and who calls: `std` or a package.** `std` chooses what it hands over (`ioctl` with two fixed orders), a package hands on what it gets | No line: open, with the name as the cause, and a test fails | `each_name_at_the_bottom_has_a_line`; `check-reach --binary --bottom` |
| 5 | **A function given to the bottom counts where it is named.** That is the rule for closures today, and rustc's (`ReifyFnPointer` in the collector). `pthread_create(.., thread_start, ..)` has the step `thread_start` | A pointer that the function got from elsewhere and hands on: a called value, so open | A test: an `extern` function or intrinsic with a `fn` in a parameter has to be on a line of the kind *runs what it is given* |
| 6 | A call of a pointer or `dyn` stays open, wherever the pointer comes from: a field, a static, a const, a number, `transmute` | The rule for makers (G2, G3) closes it later, and not this box | `bottom_error_dropped`, `bottom_wake` |
| 7 | An exception takes away **one door of one function**. What the types ask, the drops and every other door stay. There are only those that the owner has settled: `getpwuid_r` for `std::env::home_dir` and for `dirs-sys`. Reading files is none of them | Not clear | Planted: a second door in a function with an exception has to be found |
| 8 | What can panic says so (`x[i]`, `+` in a function with `#[rustc_inherit_overflow_checks]`, a call of `core::panicking`), and no verdict changes, as in our own code. Both branches of `ub_checks()` and `overflow_checks()` count, since our build decides them for the code of `std` that is made in it (`RuntimeChecks::value`, `rustc_middle/src/mir/syntax.rs`): a wrong `copy_nonoverlapping` ends the program without `-O`, and runs with it | If code outside of protected places sets a panic hook, each piece that can panic leads to that hook | `bottom_sum_panics`, `outside_panic_hook_from_before` |
| 9 | **Nothing is clear in a build in which a package gives the linker a name**: `no_mangle`, `export_name`, `linkage` or another attribute that `symbol_name_from_attrs` of rustc asks for, on a function or static, wherever it stands; `global_asm!`; or an `asm!` whose text defines a label with a name. Against the last only a lint speaks (`named_asm_labels`, `rustc_lint/src/builtin.rs`), which a package can turn off and Cargo silences in all that it downloads. Not only for who calls that name, since C and the compiler ask for names that no source shows: `__cxa_thread_atexit_impl` calls `calloc`, each panic asks for `_dl_find_object`, and `*a` of a large struct runs `memcpy`. A line with the package, the name and the reason frees the build. `#[global_allocator]` replaces the allocator only, and leads to that function. In editable code all of these are refused already ([design-clear](design-clear.md)) | The words are searched in the text of each package of the build, without what a `cfg` leaves out. This needs no body. **A `cfg` leaves out only what is off for sure** (`ActiveCfg::is_never`): by the platform, the features, what the build script said, and `--cfg` for rustc. That is in the settings and the variables of Cargo as they are now, and in its records of each build of the package that is still in the target folder. Of the profiles only `debug` is read, and what a profile changes is never off for sure. Without such a record nobody knows the flags, and a name such as `here` is on. A file that the settings take in by `include` is not read, and with one each answer is "can't tell", since the features can come from it too. Three cases count although rustc may make nothing of them: a macro that nobody calls, a member of the workspace that this program does not link, and a text in a package that runs while others are compiled, since it can become their code. **A name that only tests link counts for tests alone.** Open: a package that is not on disk, a build script without a known result whose file is included, and a file with such a word that nothing names and that a macro can lead to. rustc looks for the file of an `include!` or a `mod name;` in a macro from the place of its call (`Session::resolve_path` with `source_callsite`, `mod_file_path`), so it can be a file of another package than the macro. A macro can do so if an `include!`, a `mod name;` or a `#[path]` stands in it. Read for that are all files that its package is followed to, and its other `.rs` files but for tests, examples and the build script; those, and files with another ending, only if the package is open itself. **It can also write the line with a word that it is given**, as `$m!($f)` does with `include`. So `include` in a call counts, and `mod` without a name and its end, whichever macro gets it, and a `path = ..` beside a module. A whole `mod name;` or `mod name { .. }` counts if a macro that the package can call is able to write it anew: in another module, with `#[$a = $b]`, or from its parts (`$k $n;`) (`parser/expand/leads.rs`). In each of these cases every file of the package with the call that has such a word is open, whatever its ending is, and also if a `cfg` leaves it out where it is named. If a path with `..` is given or stands in the macro, the file can be anywhere, also if word and path come in two calls: a macro that writes a macro can keep the word. Which file the macro means is not asked. **C code of a package is not seen by this.** It leans on the review of packages with `unsafe`, to which the C code belongs (settled by the owner) | `bottom_memcpy_replaced`, `_calloc_asked_by_c`, `_unwinder_asks`, `_getpid_assembly`, `_getpid_replaced`, `_getpid_replaced_by_name`; `linker_*` and `quiet_linker_*`; `outside_global_allocator` |

**The closed list of rule 2.** Each line has a program behind which a door stands.

| Asked for | What runs | Program |
|---|---|---|
| `drop_glue::<T>` | The drop of `T` | `bottom_truncate` |
| The drop of a `Box<T, A>` | The drop of the `T`, then `Drop for Box`, then the drop of the `A`. The source of `Drop for Box` has the first only in a comment (`open_drop_for_adt`, `rustc_mir_transform/src/elaborate_drop.rs`) | `bottom_vec_box_nodropimpl` |
| `clone` of a tuple, a closure, an `async` block | One `clone` for each part. Of a function or `fn` pointer: a copy (`build_clone_shim`, `rustc_mir_transform/src/shim.rs`). For tuples this is built | `bottom_map_clone_closure` |
| `clone_from` of these | The body in the trait, `*self = source.clone()`: the clone, and a drop of the old value | `bottom_clone_from_tuple` |
| `call`, `call_mut`, `call_once` of a function or closure, also a closure taken as `FnOnce` | That function or closure. For a `fn` pointer rule 6 | `bottom_fn_mut_as_once`, `bottom_pointer_as_fn_once` |
| `poll`, `next`, `resume` of an `async` block or generator; an `async` closure; `async_drop_in_place` | The body that stands in the block, or glue of the compiler. Nobody has tried these here: **not read** | |

**Kinds of a line.** Each has a reason in the same line, which is read with it: a line without one is an error.

| Kind | Example | What it does to the answer |
|---|---|---|
| harmless | `strlen`, `getrandom`, `intrinsic:size_of`, `intrinsic:atomic_xadd` | Nothing |
| waits | Each name whose call can block until somebody else acts: another thread, the other end of a pipe or connection, a child. `syscall:202` (locks, channels, `park`), `pthread_join`, `read`, `recv`, `write`, `poll`, `waitpid`, `nanosleep` | Open, with "waits" as the cause, until the owner has answered question 1. Then nothing |
| ends | `abort`, `_Unwind_RaiseException` | "Can panic or end the process", beside the verdict. For a package `abort` is a door. A Rust function may be on such a line only if no type is asked in it: `core::panicking::panic`, and not `unwrap_failed` |
| runs what it is given | `pthread_key_create`, `__cxa_thread_atexit_impl`, `dl_iterate_phdr`, `intrinsic:catch_unwind`, `intrinsic:const_eval_select` | Nothing by itself: rule 5 has the function |
| door | `open64`, `unlink`, `pthread_create`, `getpwuid_r` | Forbidden, with the kind of door, unless an exception names the function on the way |

`pthread_create` is a door *and* runs what it is given. The kind is the worse one; rule 5 needs no kind.

**Doors stay at the top.** `File::open` stops the walk before `open64` is asked. So a door at the bottom is met only if a function of `std` has no line in `forbidden.txt` and should have one, or needs an exception. That proves from below that the list of doors is whole.

**The lines of `forbidden.txt` inside of `std`.** They go on counting there, since a door can lack a C name (`set_hook`). One thing changes: the lines of the kinds *ends the process* and *foreign code* (`abort_immediate`, `std::arch`, `transmute`) are meant for our code. For a call from `std`, the line of the bottom answers. Otherwise each `Arc::clone` "ends the process" by name.

### What is not seen, and what answers there

| In `std` | Why no step has it | What answers |
|---|---|---|
| `transmute::<*const (), fn()>(this)()` in the table of a `Waker`; `rust_oom`, which makes a function of an `AtomicPtr<()>` | The type was taken away | The *call* is seen and is open (rule 6). `transmute` itself is a harmless line |
| The drop of what is in an `io::Error` (`outer_drop`, a pointer in a struct) | As above | As above |
| Destructors of thread locals, run by C at the end of a thread | No caller | `destroy::<T>` is named where it is registered, and drops a `T` (rule 5) |
| `f` and the value behind `catch_unwind(do_call::<F, R>, data, ..)`, a `union` | The value goes through a raw pointer | `do_call` is named, and its own body calls `f` |
| `weak!` and `dlsym!`: a C function behind a pointer that the linker or `dlsym` fills | The pointer comes from a static | Open, until step 5 reads the name in the macro as a name of the bottom |
| `signal_handler`, `atexit` | C runs it at any time | `std` names only its own handler; it has neither `atexit` nor `qsort` |
| `memcpy` or `__udivti3`, which LLVM adds; C in `compiler-builtins` | In no source of `std` | Trusted by name, with rustc and LLVM, where rule 9 found no package that gives such a name |
| `cargo:rustc-link-arg=-Wl,--defsym=memcpy=other` in a build script | It is an order to the linker, and in no source that the program has | Cargo takes it only for the package of the script itself, so for the program and not for what it depends on. It belongs to the rule for build scripts of editable code: clear, or not allowed. Until that is built, **nothing** |
| `no_mangle` that code puts together out of parts, in a macro that runs (`format_ident!("no_{}", "mangle")`) | The word stands nowhere | The review, as for C code |
| Flags that come later: another `RUSTFLAGS`, `cargo rustc -- --cfg here`, a `RUSTC_WRAPPER`, a profile other than `dev` built with other flags | The answer is about the builds that are recorded and the settings as they are | **Nothing.** The answer of `check-reach` holds for these flags, as it holds for these features |
| `mod` or `include!` that a procedural macro puts together out of parts (`Ident::new("mod", ..)`, a tree of `syn`, the parts of a module that it is given) | The macro does not say that it leads to a file | The review, as for `no_mangle` out of parts |
| A static in `.init_array`, which runs a function of a package before `main` | It is no name, and no call | In editable code `link_section` is refused. In a package **nothing** yet: the function belongs to what a package runs by itself (box H1) |
| A fault in an `unsafe` block of `std` | | Trusted (the owner) |

### Form

```rust
// syn_parser, in the record of std: says which, never whether
enum Code {
    NotRead,
    Required,                                  // each impl has to give it. Today `None` means this and the next one
    Bottom(BottomName),                        // no source that counts
    Steps { steps: Vec<Step>, can_panic: bool },
}
enum Step { Call(..), Value(..), Drop(..), DropGiven(..), Bottom(BottomName) }   // `syscall(202, ..)`, `asm!`, `weak!`
pub struct BottomName(Name);                   // private. Made only from an `extern` item, an intrinsic, a constant number, or `asm!`

// resolve/impls/steps.rs: what a call of ours runs in `std`
pub struct Ran { methods, dropped, bottom: BTreeSet<BottomName>, can_panic: bool }

// xtask/src/reach/bottom.rs: says whether. The only reader of `bottom.txt`
pub struct Bottom { lines: .. }                // private; only `Bottom::read` makes one
pub struct Line { kind: Kind, reason: Reason } // private; `Reason` only from a text that is not empty
pub enum Kind { Harmless, Waits, Ends, RunsGiven, Door(DoorKind) }
impl Bottom { fn of(&self, name: &BottomName, by: Caller) -> Result<&Line, NoLine>; }
```

- **There is no way to "nothing" past the list.** `Ran` gives its methods only together with its names, `of` has an error and no default, `Kind` is matched without `_`. `Code::None` goes away: whoever treats a C function like a method without a body does not compile (the style of [ADR-014](/docs/design/adrs/accepted/ADR-014-strict-private-typed-ids.md)).
- **Rule 9 cannot be forgotten.** `Facts` cannot be made without a value of the type `CNames`, whose fields are private and which only the search over all packages of the build makes (`CNames::search`). Each name in it has its package, the word and the file, and is the reason `linker-name` of every piece. A line that frees a build has to name these, and comes with the list.
- **Where it runs:** names come from the maker of the record. The resolver hands them on with the call. Only `xtask` knows the list.
- **One summary for each function of `std`.** What a function reaches without a question (names, "can panic", functions of `std` on the way) is joined once when the record is loaded. At our call only the questions are asked. Today a call is walked anew each time, gives up after 200 functions (`MOST`), and notes each of them as a lead. With `unsafe` read, the ways get longer.
- **After an edit** of ours nothing here changes: the record belongs to the toolchain. After an edit of the list only the check runs again.

### One list for both checks

`bottom.txt` exists on the branch `reach-rustc`, where its 544 C names and 51 other lines were checked against the question "could this stop the loop?". None was wrong. This section asks more (who waits, who gives a name, which door has an exception), so some lines change. It is a provisional start.

| There today | What happens to it |
|---|---|
| `xtask/reach/bottom.txt` (`reach-rustc`) | **Moves** to `xtask/reach/` of the main line and is the only list. Both checks read this file. New in it: a reason in each line, the kinds *waits* and *runs what it is given*, and the lines that are missing |
| Its parts `[given]`, `[direct]`, `[never made]` | No bottom, but help for that tool's way to follow values. They go to a file of its own, so that `check-reach` cannot take them over. `[given] core::fmt::Write` is a **known fault**: it frees every call on a `dyn fmt::Write`, also of a log that protected code hands out. Program `fmt_handed_dyn`: clear there, and the door opens; ploke says "can't tell", and that stays |
| `[passes]` | **Does not come over.** It frees `File::open`, `fs::read`, `read_to_string` and `read_dir`, which are doors in `forbidden.txt`. These lines go away. The others go to the file of that tool. What `check-reach` needs of them is a question for the owner each time (number 3 below is the first) |
| Its reader (`reach-rustc`, `src/lists.rs`) | Gives up the part for `bottom.txt`. The new reader has no dependency, and the other tool includes the same file by `#[path]` |
| `proposed-harmless.txt` | Its reasons move into the lines. **The file goes away** |
| `xtask/reach/cut.txt` | Its C names in `[panic]` and `[memory]` go away: that judge asks `bottom.txt`. Its Rust paths stay |
| `xtask/src/reach/binary/bottom.rs` | Stays, and becomes a judge: a name in the machine code of `std` without a line is a failure |
| The record (`Code::Steps`), `impls/steps.rs` | Stay, with the form above. In `known/quiet.rs` the arm for `BlockKind::Unsafe` and the question `is_unsafe` go away |
| `forbidden.txt` | Stays as it is, for the top |

**To repair in the list:** `getpwuid_r` is a door (glibc can load a module that `/etc/nsswitch.conf` names), with the two exceptions of rule 7, which ask only for the own user (`home_dir` has a line at the top too, as it reads the environment). `flock` is harmless there, while `File::lock` is a door since 1 January: it becomes a door, also for `File::unlock`. Under *harmless* there, and *waits* here: `read readv recv recvfrom recvmsg write writev send sendto sendmsg splice sendfile64 copy_file_range fcntl poll epoll_wait waitpid waitid pthread_join pthread_mutex_lock clock_nanosleep nanosleep pause syscall:202`. Better reasons: `sqlite3_step` and `sqlite3_close` (they run the SQL; `prepare` and `exec` are the doors), `TempPath` (any path; making one is a door), rayon's `Job` (also `install`, `scope_fifo`, `in_place_scope`), `SSL_*free` (closes, and runs functions that were stored), `onig_sys::*` (a pattern can take all compute), `ioctl` (`std` sends only `FIONBIO` and `PIDFD_GET_INFO` on Linux), and `core::result::unwrap_failed` (see the trials below). Missing: `intrinsic:transmute` and `transmute_unchecked`, `breakpoint`, the ten helpers of `posix_spawn`, `__umodti3`.

### Other ways

| | Why not |
|---|---|
| **Name harmless functions at the top**: `Vec::truncate`, `String::clone` | Hundreds of lines, and `Vec::truncate` is harmless for `u8` only. The list would need types |
| **Stop at each `unsafe`**, as today | Safe, and 95% of the doubts about `std` stay |
| **Trust a whole function of `std` that has `unsafe`** and ask only for the traits in its signature | `truncate` has no bound, and drops a `T`. The drop would have to be guessed from the signature |
| **Say "harmless" in the record** | A changed line would need a new record, and two versions of ploke would judge differently by what lies in a cache |
| **Take the calls from rustc's MIR** | Above, "Other ways": no nightly rustc in the product. It is the judge |
| **Names by hand in code**, as rust-analyzer | Its nine names run a few tests. A list for a person has to be read by a person |

### Could a wrong "clear" come from it?

49 small programs, [counterexamples-std-bottom.txt](counterexamples-std-bottom.txt), run with rustc 1.101.0, with today's `check-reach` and the record of `std`, and with the check of `reach-rustc`. 32 reach for a door through the bottom, 17 open none.

| | Programs | Today | `reach-rustc` |
|---|---|---|---|
| A drop or a trait of ours behind `unsafe`: `truncate`, the last `Arc`, `mem::take`, `mem::replace`, `dedup`, `sort_unstable`, `size_hint`, the end of a thread | 10 | No clear: "can't tell", most with the way to the door | Forbidden |
| A function that `std` keeps in a raw pointer or hands to an intrinsic: `catch_unwind`, `Once`, `LazyLock`, `array::from_fn` | 4 | Found | Found |
| What only a pointer knows: the error in an `io::Error`, a `Waker` | 2 | Can't tell | Can't tell |
| A drop on the way up after a panic: `Vec::insert`, `BTreeMap::insert` | 2 | Can't tell | Forbidden |
| Code that no source has: `clone` of a closure, `clone_from` of a tuple, what is in a `Box` | 3 | Can't tell | Forbidden |
| A `fn` pointer out of a const, a pointer or a closure as `FnOnce` | 3 | Found | Found |
| `sum()` that panics, with a hook of ours | 1 | Can't tell | Clear, "can panic" (rule 8) |
| **A function of ours takes the name of one of C**: `getpid` for `process::id()`, by `no_mangle` or in assembly; `calloc`, `_dl_find_object`, `memcpy` | 7 | Can't tell, by rule 9, and the one behind `env::var_os` is found, since that has a line | **Clear, and the door opens,** for all 7. Editable code may not do this, a package may |
| Calm twins | 13 | None is clear | All are clear |
| Calls that can wait: `read_line`, `recv`, `join`, `println!`. With a silent other end each was still running after 2 s | 4 | None is clear | All are clear. Here they have to say "waits" |

**Two trials show where a careless step would be wrong.** ploke was changed for them only, and nothing of that is kept. The small programs of the suite were run:

- *`unsafe`, arithmetic and intrinsics read like other code.* `v.clear()` of a `Vec<L>` became **clear**, though rustc runs `L::drop` (`drop_behind_reference_only`): the empty body of `drop_glue`, so rule 2. Today its attribute `lang` keeps it from being read, and nothing says why.
- *Each function that is called `.._failed` taken as the end of the program.* `r.unwrap()` became **clear**, though rustc runs our `Debug` (`outside_unwrap_prints_error`): in 1.101 `unwrap_failed<T: Debug>(msg, error: T)` gets the error itself. The line for it in `bottom.txt` gives a reason that is no longer true ("gets the error as `dyn Debug`").

In both, a piece with `v[i]` became clear in a program whose `main` sets a hook with a door (`outside_panic_hook_from_before`): rule 8.

Stays open, and is never "clear": a pointer or `dyn` that is called (rule 6), a function of `std` in which a value becomes a `dyn`, `default fn`, `asm!` in a package.

### Steps of the bottom

**`unsafe` alone is not what keeps most functions open.** Measured on ploke itself, at 8e19349ee, 77,687 pieces of code:

| | Clear | Can't tell | Of these, for `trait-item` and `std` only |
|---|---|---|---|
| Today | 12,337 | 55,479 | 21,964 |
| First trial: `unsafe`, arithmetic and intrinsics count as read | 14,696 | 53,128 | 19,609 |
| Second trial: ranges, `const` blocks, values of consts, unknown attributes and what a `cfg` left out as well; a panic ends the walk | 15,902 | 51,921 | 18,425 |

Both trials clear too much, as the two cases above show, and still only 2,359 and 3,565 pieces more, not 13,935. In the second one 7,332 functions of `std` stay unread because something in them has no type. The names that hold up most others are `ptr::sub`, `is_null`, `copy_nonoverlapping`, `NonNull::new_unchecked` and the panics. What these share, read in the source: a function or an `extern` block inside of the body, mostly written by the macros `assert_unsafe_precondition!` and `const_eval_select!`. That most of the other functions wait for the same is a guess. So step 3 comes before step 4, and the gain of both is not known before step 3 is measured.

Each step is measured with `check-reach --pieces` before and after, on the same commit and after `cargo check --workspace --tests`; then `--against` names each piece that changed. It is started as `cargo xtask with-std check-reach --pieces <file>`. `check-reach --programs` has to clear no program with a door. And `reach-rustc` judges the same commit: a piece that is clear here and forbidden there is a fault of one of the two, and is looked at by hand.

| | What | Fails first | Goes away | Risk |
|---|---|---|---|---|
| 1 | **Built: the guard of rule 9.** The attributes that `xtask/src/reach/unsafety.rs` refuses in editable code and that give a name (`gives_symbol`) are searched in packages too. Its programs are in `tests/rustc_reach/linker_names.txt`. **To build: the one list**, with kinds and reasons, its reader, the repairs above. The list changes no answer about ploke, but for its tests: lines for `generator` and `basic-cookies` make them clear again (see Cost) | `a_line_without_a_reason_is_refused`; `--binary --bottom` with the names that have no line | `proposed-harmless.txt`, the C names of `cut.txt`, the part for `bottom.txt` in `reach-rustc`'s `lists.rs` | Small. `reach-rustc` has to answer as before, but for `getpwuid_r`, `flock`, reading files, what waits, and a build of rule 9 |
| 2 | **The record says which**: `Code::Bottom`, also for an `extern` block inside of a body (`panic_impl` in `panic_fmt`), the closed list of rule 2 with its test, `can_panic`. No piece may change | `each_name_at_the_bottom_has_a_line`, over all of `std`, in both directions: a line for `std` whose name is gone from it is an error too. For an intrinsic with a body, the body is read before its line is written, since rustc may run it | `Code::None` | Small |
| 3 | **What stands in the way and is no `unsafe`**: functions that `assert_unsafe_precondition!` and `const_eval_select!` write into a body count for the code around them (rule 5 of [design-items-in-code](design-items-in-code.md)), if they have no parameters of their own; what makes the value of a const or `const` block runs while rustc compiles, and is no step. The value itself has its type like any other: to call it, drop it or hand it on is a step (`(const { inst_partition::<T, F>() })(..)` in `core/src/slice/sort/unstable/quicksort.rs` runs our `cmp`); what a `cfg` left out of `std` is not there | In `tests/quiet.rs`, one of each for a `std` of a few items; for a const also one that holds a function and one whose type has a `Drop` | The arms for these in `is_quiet_expr` and `is_quiet_code` | Middle: each is a rule of its own |
| 4 | **`unsafe` is read**, by all nine rules, with the exceptions and one summary for each function. Names of the allocator stay open | `quiet_bottom_mem_take` and `quiet_bottom_max` are not cleared. `quiet_wait_*` do not say "waits". Planted: without the line for `drop_glue`, `drop_behind_reference_only` has to fail, and so has the program of each other line of rule 2. No `bottom_*` may be clear | The arm `BlockKind::Unsafe`, `is_unsafe` in `can_be_read`, `MOST` | **The largest.** A wrong "clear" can come from here. All new bodies are compared with the MIR (`count-calls --std --mir`), and somebody else reviews it |
| 5 | **The allocator**, by the last part of rule 9; `weak!` names | `quiet_bottom_string_clone`, `_arc_last`. `quiet_bottom_map_new` waits for question 3. `outside_global_allocator` stays not clear | | Middle |
| 6 | **One list of steps.** The MIR is compared with those that the record keeps | | `StdRun`: `impls/std_runs.rs`, `bodies/std_runs.rs` | None for the answers |

One thing that the judge has to learn in step 4: rustc names `<C as Ord>::max` among the functions of ours, though the code is that of the trait in `std`. In the trials it called seven such functions "not reached". `KNOWN_MISSED` has one more by name (`clone_from`); it needs the rule.

### Cost

- **The record** grows from 4.44 to 4.58 MB in the first trial and to 4.68 MB in the second.
- **Time:** `check-reach` on ploke took 39 and 41 s in the trials (release build). Today's run cannot be compared, since its cache was empty. That the summaries cost less than the walk at each call is a guess.
- **Rule 9** takes "clear" from the tests of ploke, and from nothing else. Of 60,905 pieces without tests 10,776 are clear, and the guard finds no package of the program that gives a name. Of 17,502 in tests none is clear; before the guard 1,680 of then 17,437 were. Two packages do that. `generator`, which `ploke-tui` needs through `loom` for its tests, has a `global_asm!` for Linux on x86-64. That is the only one that gives a name; in others with such a word a `cfg`, a feature or the known flags leave it out. `basic-cookies`, which `httpmock` needs, can give one: it includes what its build script writes through a macro of `lalrpop-util`, and the check takes that result as one of another build, since the reader of Cargo's records finds `bit-set` with other features (three versions of it are in the build). That doubt about the script was in the report before too. **Without Cargo's records of the flags nothing in the program would be clear**: `blake3` (`blake3_neon`), `openssl-sys` and `rustversion` have such a word or an `include!` under a name that only a script or a flag sets. That is so in a target folder in which nothing was built, and if somebody has built with such a flag, until that build is deleted. All tests count, also those of members that do not link it. With the guard ploke is read in 40 seconds instead of 32 (the quickest of several runs on a busy computer), and a whole run takes 262 to 277 seconds of processor time instead of 191 to 215. With C or assembly, five packages are built: `blake2b-rs`, `blake3`, `onig_sys`, `ring`, `sqlite3-src`. None gives a name that the part of the list for `std` has. `onig_sys` gives three that libc has too (`re_search`, `re_match`, `re_compile_pattern`): one for its review.
- **Waiting** costs each piece with `println!`, a lock, a channel or a read from a connection, until question 1 is answered. How many that are was not counted.
- **By hand:** the reasons for about 600 names, most of which exist in `proposed-harmless.txt` and in the review of the list. A new release of Rust needs a look at each name that is new or gone; the test of step 2 names them.

### To decide by the owner

Nothing holds the steps up. Three points need a yes or no later; until then the careful way holds.

1. **Waiting.** `Mutex::lock` twice in one thread waits for ever, and so does `read_line` if nobody writes. Nothing starts and nothing is deleted. That is harmless only if whoever starts a child ends it after a time (Q1 in the [list of gaps](/docs/active/agents/2026-12-30_protection-gaps.md)). *May a function that can wait be cleared before that limit exists?* My advice: yes, since an endless `loop {}` of ours is cleared too ([design-clear](design-clear.md), last part). Until you answer: "can't tell", with "waits" as the cause.
2. **The allocator of a library.** If ploke judges a library alone, it cannot see which allocator the final program sets. *Is "clear, with the allocator of `std`" enough there?* Until you answer: for a program yes, since all its packages are seen; for a library alone "can't tell".
3. **Files that `std` opens for itself.** `HashMap::new` asks the system for random numbers, and if that fails it opens `/dev/urandom` (`std/src/sys/random/linux.rs`). `thread::available_parallelism` reads files of the system. The caller cannot choose the file. The head of `forbidden.txt` names both as left out on purpose, but reading files outside of protected places is not clear. *May these two be exceptions?* My advice: yes, since nothing of the caller goes in. Until you answer: "can't tell". Up to 408 pieces wait for the `HashMap` (table in "What more of `std` is worth").

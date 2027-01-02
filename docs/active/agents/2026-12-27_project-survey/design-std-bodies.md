# Design: what the functions of the standard library do

2026-12-30, lane `std`. Second half of [design-std.md](design-std.md). Built are [the steps that need no judgement of the bottom](#built-the-steps-of-a-function-2027-01-01): what a function of `std` calls, drops and is given to call, answered at our call. Question: for a function of `std` that ploke or one of its packages calls, what does it reach by itself, down to the foreign functions, intrinsics and assembly at the bottom? Until its body is read, `std::cmp::max` is "can't tell" like an unknown function.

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
| A call through a pointer or `dyn`, no other ground | 355 |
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
- An intrinsic without a body must be a line of the ground and never "has no steps".
- The leads of our code have to name the impl of `std` and not only the trait's method, or a third of the calls cannot use the record.
- Judged by nothing yet: rustc's MIR of `std` is the witness for it, in step 2.

## What is stored

For each function one of: *steps*, *not read*, *has none* (foreign, intrinsic). A step is one of:

1. a known function, with its type arguments in terms of the parameters around it;
2. a method of a trait on a type that has a parameter in it (`T::cmp`, `<Vec<T> as SpecExtend<T, I>>::spec_extend`), so also each choice between special impls;
3. a call through `dyn` or a function pointer, with where that comes from: an own parameter, a field, a constant;
4. a value that is dropped, with its type;
5. panic, allocator, or allocation error;
6. a name of the ground;
7. a function that is handed on and not called;
8. a gap, with the same reasons and places as in our own code.

Two rules for what is kept. An `if` on a `const` parameter or on `size_of::<T>()` chooses between two branches, and the steps of both are kept. A method of a trait on a type with a parameter stays a question even if `std` has only one impl today, since our code can add one.

**Steps and not the tree.** This differs from what I wrote before. A generic body is checked without knowing its callers, in rustc too (`typeck` once, `Instance::try_resolve` for each use). So the caller's types can only decide which impl a step means, and kind 2 keeps that open. The tree would add about 800,000 parts and no answer. Should something else need it, it is made again from the source.

The form of the record goes to version 2. It stays one file for each toolchain and target, outside of the project's database, and no stored table changes. Size and memory are measured in step 2; entries stay as bytes until asked for.

## How an answer is made

- **Inside `std`, once:** functions that can call each other form a group (as in `design-check-reach.md`). Each group gets the ground, the edges and the gaps below it, and the open questions of kinds 2 to 4 in terms of its own parameters.
- **At our call:** the arguments are put in, and only the questions are asked, by the solver that answers for our code. Walking every function with its types, as rustc does, would be 171,006 walks for ploke. If questions grow without end (a function that calls itself with a larger type), the answer is a gap.
- **`dyn`:** every type that is turned into this `dyn` in the program, the rule of lane `runs`. It is needed inside `std` too: `fs::read` opens the file in a closure that it hands on as `&dyn Fn`, and its machine code shows `read` but not `open64`. `core::fmt` is one of the largest cases: 69 of the 1,457 go through `Formatter`, which writes to a `dyn Write`.
- **Three answers of different types:** reaches these, clear, open for these reasons. "Can panic" and "can allocate" stay in each of them.

**Panic, allocator, its error** end the walk at a closed list of functions. Each is then checked once for the whole program: who calls `set_hook` and with what, `#[global_allocator]`, and the hook of `std` itself. Two things stay with the caller: the drops that run while a panic goes up, and `Display` of a value of ours in the message, which the hook runs.

**The ground** is a list with one line for each name and what it can do: nothing, reads, changes files, starts something, waits, ends the program. A name without a line is open. Intrinsics that run what they are given (`catch_unwind`, `const_eval_select`) are steps of kind 1 or 2.

**Doors stay at the top**, since `File::open` and `File::create` both end in `open64`. The bottom proves that the list of doors is whole: each way up from a line that is not harmless has to meet a door or a reviewed exception, such as `HashMap::new` (random numbers) or `Mutex::lock` (waits). The 68 above are the size of that work for ploke's own calls. An exception holds for one version of `std`.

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
- The ground is judged by hand, and that `unsafe` in `std` does what it says is trusted.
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

**This is a list for `count-calls --std`, and no answer of `check-reach` comes from it.** Its steps (`StdRun`) are not those that the record keeps (`Code::Steps`, see "Built" below), which are the only ones with a verdict. The list covers more forms (`?`, `a..=b`, special impls, `unsafe`) and is compared with the MIR of rustc; the record is stricter, and asks nothing about `unsafe`. To make one of the two needs box H3, since most of what only the list has ends in `unsafe`.

`impls/std_runs.rs` and `bodies/std_runs.rs`. Only when the code of `std` itself is read to be listed (`Impls::lists_runs`), each place in a body lists the function of `std` that runs there. No answer about other packages changes. A step (`StdRun`) is one of three:

| Step | When | Example |
|---|---|---|
| `One(item)` | exactly one function | `self.len()` on a `Vec` |
| `Impl(id)` | any function of this impl, with the defaults of its trait that it does not replace | a value handed to a function that asks `T: Write` |
| `Behind(type, trait)` | the function is chosen when the program runs | a method of a `dyn Write`, a call of a `fn()` |

- **A parameter gives no step.** In `fn f<T: Display>(t: T) { t.fmt(..) }` the function is chosen by whoever calls `f` with a `T`. When `std` does it, the caller's step names the impls for that type. When our code does it, the answer for our call has to (step 3). The same holds for the drop of a `T`.
- **Special impls.** `std` has impls that overlap (`default fn`). rustc takes the most special one that fits, after it knows all types. The solver does not know this and takes the first. A step therefore lists every impl of `std` whose header fits once its parameters are open. This can only name too much.
- **What is not known is a gap**, with its cause, never an empty list. A function with a gap is "can't tell".
- **A function without code** (one of C, or an intrinsic of the compiler) is a line of the ground.

## Steps

1. **Measure before the format is fixed.** The best case is measured, see above; it does not need our types. What is left needs the types of expressions (lane `calls`). Read the macros above, work out the types in the bodies of the 5,897 functions, count known, asked at our call, and open. Each is reported by how many of the 1,457 functions it concerns, not only by steps. Done on 2027-01-01, see above. The owner has said since that open designs do not hold up the work, so step 2 goes on and the numbers stand here for their review. The independent design is written (`design-outside-independent.md`).
2. Steps in the record, the closed lists of edges and ground. A test fails for a name without a line. In work: the record has the steps of functions without `unsafe` (see "Built"). The wider list of `count-calls --std` is not stored.
3. Answers for groups, used by `check-reach` in place of "a path outside".
4. The other packages linked into `std` (`object`, `addr2line`, `unwind`, ..). `hashbrown` and `libc` are in the record.
5. Both witnesses with planted faults, then the ways up from the ground against the list of doors.

## Built: the steps of a function (2027-01-01)

`Option::map` is a `match`, a call of `f`, and the drop of what it was given. Its author did not know `T` and `F`, so these are questions: what does this closure do, what does this `T` drop? The record keeps them (`Code::Steps`, `impls/known.rs`), and each call of ours answers them with its types (`impls/steps.rs`). `x.clone()` of an `Option<Own>` then leads to `Own::clone` for certain, and to `Option::clone` as `quiet`: code that was read and that adds nothing. An empty list, as for the `clone` of `u8`, is the simplest case. It needs no ground and no answer of a person.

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
| `if`, `match`, `&&`, `loop`, `while`, `for`, `break`, `return`, closures | `unsafe`, also as an empty block; `unsafe fn`, intrinsics, a foreign ABI: this is box H3 |
| Fields, private ones too, `&`, `*`, casts, tuples, arrays, structs, `=` | What can panic: arithmetic, `x[i]`, `-x`; and `panic!` itself, which ends in `unsafe` |
| `==`, `<`, `!`, calls and methods, private ones too | `?`, `a..b`, `[x; n]`, `async`, `const` and `try` blocks: nobody has looked at them yet |
| Macros that ploke expands | Other macros, an item inside of the code |
| | `default fn`: another impl can have its own (`impl_item_is_final`, `rustc_hir_analysis/src/check/check.rs`) |
| | An attribute of which nobody has said that it does nothing |

For a tuple rustc makes the code of `clone`, one call for each part (`build_clone_shim`, `rustc_mir_transform/src/shim.rs`), and so does ploke.

**A closure that `std` makes** is in the steps with what it holds (`StepArg::Closure`), and a function that drops it has one step for each type held. rustc drops a closure as the tuple of what it took from around it, wherever it is dropped (`open_drop`, `rustc_mir_transform/src/elaborate_drop.rs`; `NeedsDropTypes::next`, `rustc_ty_utils/src/needs_drop.rs`); a part that is only a reference drops nothing, and a function named as a value holds nothing. So `Option::get_or_insert(value)`, which is `get_or_insert_with(|| value)`, asks our call for the drop of that value, as a `Drop` of a `T` does; before 2 Jan that closure was dropped without a word (case 39). A part that is not known makes the function one that is not read. In 1.101 every closure that is read holds a reference at most (`a_closure_in_the_steps_of_std_holds_a_reference_at_most` in `tests/whole.rs`): the functions whose closure holds a `T` by value, such as `Option::get_or_insert`, `Iterator::eq_by` and `Intersperse::fold`, are not read for an `unsafe` block or a function inside of their code, so their programs stay "can't tell" until H3 is answered. A `yes` on line 1 of H3 then finds them, and does not clear them wrongly.

**How it is judged.** `tests/steps.rs` has over 90 calls of `std` with types of ours. For each, rustc prints what it makes code for (`-Zprint-mono-items`): each function of ours in that list has to be in the answer, and each one of `std` has to be one that was read. The same file has the calls that must stay open. This judge found two faults while this was built: `==` of an `Option<Own>` lost `Own::eq`, since both have the path `PartialEq::eq`, and what a `for` makes and drops was no step. `tests/quiet.rs` has each kind of expression, for a `std` of a few items. `tests/closures.rs` has each side of what a closure of `std` holds, for a `std` of a few items. Since 2 Jan (case 41) all of these run in the suite: the record of the real `std` comes from the cache of the user, as `with-std` keeps it, and is made from `rust-src` if it is not there, so a machine without that component fails and says so instead of skipping them.

**What is still coarse.** That a value was moved away is not looked at, as in our own code, so `Some(x.clone())` "can drop" an `Own`. In our own code `?` counts as part of the language, apart from its `From::from`; a function of `std` that has `?`, a `try` block or an `await` is not read, as the table says.

**Programs.** 31 programs `inside_*` in `tests/rustc_reach/fool.txt` open a door from a `clone`, `eq`, `cmp`, `hash`, `default`, `drop`, `from` or closure of ours that `std` runs inside of an `Option`, `Result`, tuple, reference or `Ordering`. None is called clear: 22 are found and nine are "can't tell". Each has a twin without the door, `quiet_inside_*` in `harmless.txt`: 21 are cleared, ten are not. What is open, and why:

| | Reason |
|---|---|
| `Result: PartialEq`, `partial_cmp` of a tuple, `max` and `<` by `cmp`, `Hash` of an `Option`, a `Hasher`, the allocator | H3: an intrinsic or `unsafe` |
| The drop inside of an `Option` or `Result` | In the programs with a door only: it counts as possible, not as certain |
| A `T` of our function, a `fn` pointer | Only the caller knows it |
| `hash` of a reference with `DefaultHasher` | Its code is `unsafe` |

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

## What more of `std` is worth, and what box H3 is worth (2027-01-01)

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

**So H3 is worth 13,935 pieces (the four lines after group a), and everything below it 803.** 9,669 of the 13,935 need nothing of group a. Without an answer to H3, 95% of these doubts stay, however well `std` is read.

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

The list is long and flat after that: what H3 has to answer is the kinds of the bottom (may a call of the allocator, an intrinsic, a raw pointer in `std` count as running nothing of ours?), and not single functions.

### What could go wrong with each line (for the owner)

**A "yes" trusts what the compiler and the allocator do by themselves, and not a function.** `HashMap::get` would still be read. Its `unsafe` blocks would be read like other code, and each `T: Hash`, closure or drop in them stays a question to our call. So code of ours that `std` runs openly is found with a yes too. What a yes can miss is code that is run without a trace in the source of `std`. The third column is the list of those cases.

| Line | Pieces more | What could run ours all the same | What guards it | My advice |
|---|---|---|---|---|
| **0. `discriminant_value` and arithmetic intrinsics**: `Ordering::is_lt`, `cmp` of numbers | part of line 1 | Nothing. It reads a number, or makes one | A closed list of the intrinsics by name. An unknown one stays open. `<`, `max` and `min` of our own types end here | Yes |
| **1. `unsafe` on pointers**: `String: PartialEq`, `Vec: Deref`, `slice::iter`, `Option::take` | 6,517 | A pointer with its type taken away: `*const ()` that is cast back and called, as in a `Waker` or a `dyn`. `drop_in_place(p)` and `ptr::read(p)` run or make a `Drop` of an element | A call through a pointer or `dyn` stays open, as today. `drop_in_place` has to be a step, the drop of its `T`. `transmute` and a cast to a `fn` stay open. Programs: `drop_waker`, `outside_wake_by_table`, `drop_behind_reference_only` | Yes, with these three rules |
| | | A panic inside (`x[i]`, `unwrap`): the **hook** of `set_hook`, then drops of what is alive | As in our own code: "can panic" stays in the answer, and the report lists who sets a hook. Program: `outside_panic_hook_from_before` | |
| **2. The allocator**: `String: Clone`, `Vec: Drop` | 6,354 | Our own **`#[global_allocator]`**, or that of any package in the program. For a library, one in a program that we never see | Only "yes" if no read package has the attribute. If one has it, or a package is not read, each allocation leads to its `alloc`. A library gets the sentence "with the allocator of `std`". Program: `outside_global_allocator` | Yes, but the guard first |
| | | Too little memory: `handle_alloc_error` ends the program. Its hook needs nightly | A nightly attribute or `set_alloc_error_hook` in the program leaves it open | |
| | | **`Drop` of an element**: of a `Vec<Own>`, of a key | The drop of a `T` is a question, as above. Program: `drop_items_inside_std` | |
| **3. Atomics**: `Arc: Clone`, `Arc: Drop` | 656 | `Arc: Drop` drops our value if it is the last. ploke cannot know if it is | It counts as dropped, always. The atomic number itself runs nothing | Yes |
| **4. `HashMap`, `HashSet`** | 408 | Our own **`Hash`, `Eq`, `Borrow`**, and our own **`Hasher` or `BuildHasher`** | Questions to our types, as built for `Option`. `hashbrown` has to be read like `std`. Programs: `outside_hasher_of_builder`, `outside_borrowed_key` | Yes, after 1 and 2 |
| | | `RandomState::new` asks the system for random numbers | It is foreign code, so a line for `getrandom`: "reads, changes nothing" | That line is a decision of its own |
| `BTreeMap` (in 1 and 2) | | Our own **`Ord` or `Borrow`**, also one that breaks the rules of `Ord`. It can make the map wrong, but not run other code | `key.cmp(k.borrow())` is a question | As 1 and 2 |
| **A closure** (in all) | | `retain(\|x\| ..)`, `sort_by`: it is run by `std`. A closure that `std` makes around a value of ours drops it uncalled: `Option::get_or_insert(v)`, `Intersperse::fold` | It counts as run where it stands in our code, as today. A `fn` pointer or a parameter of ours stays open. What a closure of `std` holds is in the steps of `std`, and its drop is asked of our call (case 39, built) | No decision needed |

Two things that a yes does not settle:

- **Trust in `unsafe` itself.** If a block of `std` has a fault, anything can happen. The same is true for rustc. Nothing in ploke can guard it.
- **Special impls.** About 140 functions of `core`, `alloc` and `std` are `default fn`. Which one runs depends on the type, and ploke leaves all of them open. Among them are the ways to compare, clone and search slices, and `to_string`. So `String: PartialEq`, `Vec: Clone` and `slice::contains` need H3 **and** this choice. It is my work and no decision: rustc's rule is `specialization_graph`, `Ancestors::leaf_def`.

## The bottom: what a second tool does (2027-01-01)

The check of another agent that is built on rustc ("The deny list through rustc: dependency graph", a Claude doc; its code is not on our GitHub, this is from its text) has such a list, `bottom.txt`, in use. For box H3, which still waits for the owner:

- **Three answers** for each C function, with a reason in the same line: harmless, panic, door. One that nobody judged is "can't tell". As planned here.
- **The answer can depend on who calls:** `std`, or another package. This page does not have that, and should.
- **Lines of trust** for single functions above the bottom, such as `File::open`. The function is not read, but what the types of the call bring still counts (`as_ref` of the path). This is stronger than "harmless" and needs a reason of its own.
- **"Given":** for a trait such as `fmt::Write`, only the maker of the value is charged. A `Display` impl writes to a target that it does not choose. Without such a line, every impl that prints reaches every writer.

If its list can be fetched, each line is to be reviewed before ploke uses it. A wrong line says "clear".

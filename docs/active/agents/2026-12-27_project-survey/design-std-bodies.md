# Design: what the functions of the standard library do

2026-12-30, lane `std`. Second half of [design-std.md](design-std.md); nothing of this is built. Question: for a function of `std` that ploke or one of its packages calls, what does it reach by itself, down to the foreign functions, intrinsics and assembly at the bottom? Until its body is read, `std::cmp::max` is "can't tell" like an unknown function.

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


## What a step is (step 2, first part)

`impls/steps.rs` and `bodies/steps.rs`. Only when the code of `std` itself is read (`Impls::has_steps`), each place in a body lists the function of `std` that runs there. No answer about other packages changes. A step (`StdRun`) is one of three:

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
2. Steps in the record, the closed lists of edges and ground. A test fails for a name without a line. In work: the steps are found, but not yet stored.
3. Answers for groups, used by `check-reach` in place of "a path outside".
4. The other packages linked into `std` (`object`, `addr2line`, `unwind`, ..). `hashbrown` and `libc` are in the record.
5. Both witnesses with planted faults, then the ways up from the ground against the list of doors.

## The bottom: what a second tool does (2027-01-01)

The check of another agent that is built on rustc ("The deny list through rustc: dependency graph", a Claude doc; its code is not on our GitHub, this is from its text) has such a list, `bottom.txt`, in use. For box H3, which still waits for the owner:

- **Three answers** for each C function, with a reason in the same line: harmless, panic, door. One that nobody judged is "can't tell". As planned here.
- **The answer can depend on who calls:** `std`, or another package. This page does not have that, and should.
- **Lines of trust** for single functions above the bottom, such as `File::open`. The function is not read, but what the types of the call bring still counts (`as_ref` of the path). This is stronger than "harmless" and needs a reason of its own.
- **"Given":** for a trait such as `fmt::Write`, only the maker of the value is charged. A `Display` impl writes to a target that it does not choose. Without such a line, every impl that prints reaches every writer.

If its list can be fetched, each line is to be reviewed before ploke uses it. A wrong line says "clear".

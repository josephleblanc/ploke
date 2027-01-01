# Design: what the functions of the standard library do

2026-12-30, lane `std`. Second half of [design-std.md](design-std.md). Built is one small part, [the functions with no steps](#built-the-functions-with-no-steps-2027-01-01). Question: for a function of `std` that ploke or one of its packages calls, what does it reach by itself, down to the foreign functions, intrinsics and assembly at the bottom? Until its body is read, `std::cmp::max` is "can't tell" like an unknown function.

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
- **Known obstacle: the prelude leads out of the source (seen on 2027-01-01).** While `core` itself is read, `Some`, `None`, `Ok` and `Err` are found in the prelude and lead to `std::prelude::v1::Some`, a path outside. That is looked up in the table of `std` that is written by hand, since there is no record yet. So `Some(x)` has the `Option` of that table, and the signature around it has the `Option` of the source: two types that have to be equal and are not. ploke then takes no type in the whole body as known. Seen with all three forms of `partial_cmp` (floats, `bool`, `()`); each body with such a name has it. The paths of the prelude have to lead to the items of the source before more of `std` is read.
- The ground is judged by hand, and that `unsafe` in `std` does what it says is trusted.
- All counts are for one program, one target, and a debug build with its extra checks.
- What this settles of ploke's own functions is not known. The limit today is 686 of 3,734 in eight packages.

## Steps

1. **Measure before the format is fixed.** The best case is measured, see above; it does not need our types. What is left needs the types of expressions (lane `calls`). Read the macros above, work out the types in the bodies of the 5,897 functions, count known, asked at our call, and open. Each is reported by how many of the 1,457 functions it concerns, not only by steps. The numbers are discussed before step 2, whatever they are. Step 2 also waits for the independent design (rule 12).
2. Steps in the record, the closed lists of edges and ground. A test fails for a name without a line.
3. Answers for groups, used by `check-reach` in place of "a path outside".
4. The other packages linked into `std` (`object`, `addr2line`, `unwind`, ..). `hashbrown` and `libc` are in the record.
5. Both witnesses with planted faults, then the ways up from the ground against the list of doors.

## Built: the functions with no steps (2027-01-01)

`fn clone(&self) -> Self { *self }` of `u8` has an empty list of steps: it calls nothing, drops nothing and cannot panic. The record says so (`Code::Quiet`, `impls/known/quiet.rs`), and a use of it is stored as `quiet` in place of "any impl of `Clone`". It needs no ground, no list of edges and no answer of a person.

**How it is found.** When the record is made, ploke's reader of code goes over the bodies in `core`, for six traits (`Clone`, `Default`, `PartialEq`, `PartialOrd`, `Ord`, `Hash`) and the impls for types of the language: numbers, `bool`, `char`, `!`, `()`, `&T`. They come from macros there, which are expanded as in any package. Quiet is a body whose every expression and use is named as harmless (`is_quiet_expr`, `is_quiet_use`). An open use, arithmetic, an index, a loop, a macro or a call makes it one that is not read, as before. No impl is listed by hand.

| Trait | Runs nothing for | Stays open |
|---|---|---|
| `Clone` | each of these. For `()` the code is made by rustc | `clone_from`; tuples with parts and arrays, which clone their parts |
| `Default` | numbers, `bool`, `char`, `()`, `&str`, `&[T]`, `&CStr` | |
| `PartialEq` | `eq` and `ne` of numbers, `bool`, `char`, `()`; `eq` of `!` | `&T`, which calls that of `T` |
| `PartialOrd` | `<`, `<=`, `>`, `>=` of numbers, `bool`, `char` | `partial_cmp`: of an integer it calls an intrinsic. Of a float and `()` it does not, but `Some` of the prelude leads out of the source, and then nothing in the body has a known type |
| `Ord` | `cmp` of `()`, `!` | `cmp` of numbers and `char` calls an intrinsic, `three_way_compare` (the ground, H3); that of `bool` does arithmetic; `max`, `min`, `clamp` |
| `Hash` | `()`, `!` | All others: they call a method of the `Hasher`, which can be ours |

**How it is judged.** `what_scalars_run_is_read_from_their_code` has the whole list. `rustc_makes_nothing_else_for_what_runs_nothing` takes the address of each in one package and lets rustc print what it makes code for: these functions and no other. Programs on both sides are in `tests/rustc_reach` (`quiet_scalar_..`, `scalar_..`).

This is the first answer of step 2. The later kinds of steps take the place of "not read" and leave `Quiet` as it is.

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

## The bottom: what a second tool does (2027-01-01)

The check of another agent that is built on rustc ("The deny list through rustc: dependency graph", a Claude doc; its code is not on our GitHub, this is from its text) has such a list, `bottom.txt`, in use. For box H3, which still waits for the owner:

- **Three answers** for each C function, with a reason in the same line: harmless, panic, door. One that nobody judged is "can't tell". As planned here.
- **The answer can depend on who calls:** `std`, or another package. This page does not have that, and should.
- **Lines of trust** for single functions above the bottom, such as `File::open`. The function is not read, but what the types of the call bring still counts (`as_ref` of the path). This is stronger than "harmless" and needs a reason of its own.
- **"Given":** for a trait such as `fmt::Write`, only the maker of the value is charged. A `Display` impl writes to a target that it does not choose. Without such a line, every impl that prints reaches every writer.

If its list can be fetched, each line is to be reviewed before ploke uses it. A wrong line says "clear".

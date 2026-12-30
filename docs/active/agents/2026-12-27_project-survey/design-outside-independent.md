# Independent design: what code outside of ploke does

2026-12-30, branch `wren/m-outside-independent`. Written without reading the other design. Nothing of it is built. Programs:
[`counterexamples-outside-independent.txt`](counterexamples-outside-independent.txt), 29, all built and run with rustc 1.101.0.

## The choice

1. **Keep what a body does, not the body.** For each function of `std` and of the packages, one small *record*: whom it calls and with which types, what it asks of its own type parameters, what it
   drops, which pointers to code it makes and uses, which statics it touches, which C functions it names. One file for each package, made once. No rows in Cozo.
2. **The check joins the records in memory, at each run.** For each function it works out one *answer*: the doors it reaches, and **a set of pairs (own type parameter, item of a trait)**, such as `(K, Ord::cmp)`. Such a set
   cannot grow without end. So recursion needs no limit, and there is no copy of a function for each type.
3. **At a call from ploke** the types of the call fill the parameters: `(K, Ord::cmp)` with `K = Mine` leads to our `cmp`. Everything else that ploke gives is not run.
4. **Where a body is not understood**, the rule by signature that is built (`Impls::run_by_std`) takes its place for that body, and for the names in it all functions of that name below the package. Both are upper bounds.

## 1. The question

A piece of ploke calls `f`, which is not ours. Two things have to be known:
- **Doors:** can `f` reach a forbidden function by itself?
- **Back:** which code of ours can `f` run, now or later, by what this call gives to it or by what was given before?

The first does not depend on ploke. The second depends on both sides: the body says what it asks for, the call says what that is.

A right answer is never smaller than what can really happen. For each function outside that ploke names, one of these holds, and they are counted apart:

| | Meaning | Counts as |
|---|---|---|
| resolved, exact | Each step of the body and of all below it has one meaning | success |
| resolved, by a limit | Some step has several meanings, and none of them reaches a door or runs more of ours | success, in a line of its own |
| open | A step can be anything, or a C function is on no list | **no success**, with the cause and how many pieces it holds back |
| refused without need | Forbidden, and harmless in truth | cost, measured with the `quiet_*` programs |
| missed | rustc shows a step that the answer does not have | a fault. One is enough to stop using that part |

## 2. How others do it

| | What it does | What it may ignore, and we may not |
|---|---|---|
| **rustc, metadata** (`rustc_metadata/src/rmeta/encoder.rs`, `should_encode_mir`, `encode_mir`) | Writes the whole MIR of a function into the `.rmeta`, but only if it is generic or can be inlined. Another crate reads it from a table when needed (`LazyTable`) | A function that is neither is only linked. For us it is the most important one: it can hold the door |
| **rustc, facts about a body** (`cross_crate_inlinable`, `body_is_nounwind`; `deduce_param_attrs.rs`, `UsageSummary`: is a parameter changed, captured, dropped) | The nearest thing to an answer as here: a few facts for each function "that can only be soundly determined by examining the body", kept for other crates | They are hints for speed. Without optimization, or with incremental builds, they are simply not made. A missing one costs time, here it would be a hidden door |
| **rustc, inliner** (`rustc_mir_transform/src/inline/cycle.rs`, `mir_callgraph_cyclic`, `mir_inliner_callees`) | Walks callees with their types to find a cycle. A counter for each function (recursion limit / 8) ends types that grow; then the answer is "do not inline" | It skips what it cannot resolve: a type parameter, `dyn`, function pointers. "Not found" is harmless there |
| **rustc, collector** (`rustc_monomorphize/src/collector.rs`, `collect_items_of_instance`) | All functions with all types that a program needs, from `main`. Naming a function counts as using it; making a `dyn` counts for all its methods. Types that grow are an error | It knows every type. It never asks who *calls* a pointer, since the code has to exist anyway. It stops at functions that are compiled in another crate |
| **rustc, traits** (`codegen_select_candidate`, `Instance::try_resolve`) | One impl for each question, once all types are known | No type is ever unknown there |
| **rust-analyzer** (`base-db`, `LibraryRoots`, `Durability`; `hir-ty/src/mir/lower.rs`, `mir_body_query`) | Libraries are "assumed never to change", so their results are not even checked again. Bodies are worked out when somebody asks | An unknown type is an accepted answer. All of it is in memory, and gone when the program ends |

Taken: a file for each package that is read piece by piece (rustc), records that never change (rust-analyzer), facts about bodies (`UsageSummary`), naming counts as using (collector). Not taken: whatever leaves out what it does not know.

## 3. The ways

### Measured for this

A throwaway program reads the tokens of all sources and joins calls **by name only**, inside each package and those below it. Doors are the C functions that start programs, change files, open connections, start threads or end the process. Panics, `File::open`, `fs::read`
and the random numbers of `HashMap` are cut by hand. It does not see drops, operators or `Deref`, so the numbers in the first column are not an upper bound; they show what names are worth.

| 17 packages of ploke (no egui, no `ploke-eval`), 515 packages below, `std` | By names | Method calls left out |
|---|---:|---:|
| Functions of `std` that reach a door, of 15,087 | 2,086 (14%) | 134 (1%) |
| Functions of packages, of 167,647 | 86,886 (52%) | 2,560 (2%) |
| Names of methods that ploke uses, with a door behind them, of 866 | 643 | - |
| Functions of packages that ploke reaches | 92,307 | 9,484 |

- Reading 198 MB took 32 s with a cold disk and one thread. There are **657,000 different steps**, 4 for each function.
- **`x.name()` is what decides.** Nearly all of the 52% is one knot, tied by a few names: `len`, `get`, `clone`, `iter`, `as_ref`, `push`. In a run over all 698 packages, without the 60 most frequent names 24% are left instead of 49%, without 480 names 11%.
- The `std` that is installed names **185 symbols** that are not its own (`nm` on `libstd.so`). That is a list that a person can read. Of these about 40 are doors.
- 142 functions of `std` have a second form for some types (`default fn`).

### Compared

| | What | Size and time | Wins | Loses |
|---|---|---|---|---|
| **A. Signatures only** | The rule that is built, and a list of doors by hand | Nothing new. The record of `std` exists | Never forgets what a body does with our types | Says nothing of doors: for 500 packages the list by hand would be a guess. A bound counts whole: `insert` then runs our `eq` and `partial_cmp` as well. **Kept as the answer for a body that is not understood** |
| **B. All bodies in the database** | As ploke's own code | 9.5 M rows, 3.6 GB, 7 GB at the peak, 97 s | One form for all | Does not fit the machines. 99% is never asked. Versions share IDs. An answer still has to be worked out from it |
| **C. By names, no types** | The program above | 657,000 steps, 32 s | Simple. Hardly anything to misunderstand | 643 of 866 method names are open. **Kept as the limit for single unknown steps** |
| **D. From the compiler** | `--emit=mir` for each package, or relocations of the compiled code | A build of all packages first | Every type is right | Compiled code has no generic functions, which are just those that run ours. The build runs build scripts before the check. The text changes with each version. ploke wants to do without rustc here. **Taken as the judge** |
| **E. A copy for each type**, as the collector | `sort_by<Mine, {closure}>` and so on, from our calls downwards | rustc makes 66,719 for the library of `ploke-tui`; here again at each step of the loop | Most exact | One unknown type, and there is no copy to look at. Types that seem to grow need a limit. Can be laid on top of F later, since records keep types |
| **F. Records and answers** (chosen) | See below | Estimate: 10 to 40 MB of files for steps; made once for each package | Doors and "back" in one form. Work follows what changed. An unknown costs one step, not the body | Needs types inside of foreign bodies to be good. Two parameters of one function are kept apart, two uses of one are not |

**The strongest reason against E and for F:** a generic function can do with a `T` only what its bounds allow. So "which items does it use of `T`" is all that any caller needs, and it is the same for all types. E works that out again for each type.

**A stored answer in place of stored steps** would be smaller still. It loses: it is wrong as soon as the deny list or a package below changes, and it cannot show the way to a door. Answers can be kept for one state of all inputs later, if joining is too slow.

**One way for `std` and packages.** The form, the reader and the check are the same. `std` differs in three points only: its source comes from `rust-src`, its C functions are listed by hand, and it has second forms of functions. Of those every form counts.

## 4. The design

### The record of a function

```rust
struct Record { path: Path, params: Params, steps: Answer<Vec<Step>, Gap> }   // the types are those of `Ty`, in the parameters of this function
enum Step {
    Runs(Item, Args),         // a function of this or another package, with its types: `Vec::<T>::push`
    Asks(Param, TraitItem),   // `K: Ord`, and `cmp` is called; also a const, and an operator
    Drops(Ty),
    Through(Pointer),         // a call by `dyn Write::write`, by a function pointer (its signature, and its field if it is in one)
    Makes(Pointer, Ty),       // a value becomes `dyn Write`, a function or closure becomes a pointer
    Touches(Static),
    Foreign(Symbol), Assembly(Hash),
}
```

`Param` is the outermost one: an item asked of `T::Item` belongs to `T`. A closure is a record of its own, with the parameters of the function around it; who writes it can run it. The hidden type of `-> impl Iterator` is stored as what it is made of. Default methods of traits are records with `Self` as a parameter. Naming a function as a value is a `Makes`.

### Five examples

The steps are read from the source of 1.101.0, not made by a program. Panics and the allocator are left out: they are edges of the whole program.

| | Steps | Answer (all below joined) |
|---|---|---|
| `<[T]>::sort_by<F>` | `Runs stable_sort<T, {closure}>`. The closure: `Asks(F, FnMut::call_mut)`. Below: `Drops F`, `Drops Vec<T>` | doors: none. asks: `(F, call_mut)`, `(F, drop)`, `(T, drop)`. The last is too much: that `Vec<T>` is empty |
| `BTreeMap<K, V>::insert` | `Runs entry<K, V>`, `Runs OccupiedEntry::insert`, `Runs VacantEntry::insert`, `Drops K`, `Drops V` | doors: none. asks: `(K, Ord::cmp)`, `(K, drop)`, `(V, drop)`. Not `partial_cmp`, not `eq` |
| Drop of `io::Error` | `Repr::drop` → `CustomOwner::drop`: `Through(outer_drop)` → `Custom::drop`: `Through(error_drop)`. Both are fields with a function pointer. They are filled in `alloc/src/io/error.rs` with `drop_box_raw`, which drops a `Box<dyn Error + Send + Sync>` | doors: none. through: `(dyn Error, drop)`. So it runs the drop of each type that became a `dyn Error`. The type `io::Error` alone shows nothing of this |
| `fmt::write(&mut dyn Write, Arguments)` | `Through(dyn fmt::Write::write_str)`, and through the pointer in each argument | doors: none. asks: none. through: both, and **only from its arguments**, since it touches no static (below) |
| `Iterator::map<B, F>(self, f)` | `Runs Map::new` | nothing. `F` stands in the type that comes back, and the record of `Map::next` has `(F, call_mut)` and `(I, next)` |

### What the check does

1. **Load** the records that ploke's code can reach, following steps from file to file. About 92,000 functions of packages at the higher count above.
2. **Join.** Groups of functions that call each other (as in `spread.rs`), callees first. For `Runs(g, args)`: take the doors of `g`; for each `(P, item)` that `g` asks, look at the type in `args` for `P`:
   - it is a parameter `Q` of ours: `(Q, item)`;
   - it is a known type, such as `Vec<Q>`: the trait solver finds the impl, which is a function with a record: go on there, with its own asks for `Q`;
   - it is a `dyn`: a `Through`;
   - it is unknown: the limit below.
   A group is repeated until nothing is added. All sets are made of parameters, items and pointers that are written somewhere, so it ends. Types that grow (`deep::<Pair<T>>`) still ask only `(T, show)`.
3. **At a call from ploke** the same step, with the types of `design-types-in-code.md`. `(K, Ord::cmp)` with `K = Mine` is a step to our `cmp`. ploke's own generic functions get answers of the same kind, so `T` is no gap any more, and is settled by who calls.
4. **Pointers.** For each `dyn Trait` and each signature there is one set for the program: all that is made into it, in ploke or by a function that ploke gives its type to (`Makes(dyn Error, E)` with `E = Mine`). `Through` runs this set. To start with it is every type that has the trait. A function pointer that is turned into a number, a `*mut ()` or another
   signature belongs to all signatures.
5. **Less than that**, where it can be shown: code comes into a function by its arguments, by its type parameters, or from a static. If nothing below `f` touches a static that can hold code (its type has a `dyn`, a function pointer or a raw pointer in it), and no C function that is not on the list as harmless, then `Through` runs only what is in the arguments of this call. An argument whose type hides a pointer, such as `io::Error`, counts as the whole set of that pointer. So `format!("{a}")` runs the `Display` of `a`, and not every one of the program.
6. **Statics** hold what their first value is made of, and what is given to any function that touches them.
7. **Starts besides `main`:** the end of a thread, the hook of a panic, the allocator, statics with `link_section` in any package. A C function that some code of the build defines (`no_mangle`) leads there and not to the list. A C function that nobody defines runs every `extern "C"` function that became a pointer.
8. **Verdict** as today: a door, or a gap, or clear.

### Where types are not known

- **In ploke's code,** `v.insert(x, 1)` with an unknown key: all impls of `Ord::cmp` of ours, *and only this item*. If none reaches a door, the step is settled. The record alone made this limit small.
- **In a foreign body,** `x.name()` with an unknown `x`: every method `name` in this package and those below, all `dyn` with such an item, and each trait of a bound. This is safe because a body can name nothing from above: what comes from above comes through a bound.
- **In a foreign body with any unknown type** nobody can say which operator, `Deref` or drop runs unseen. So this body also gets everything that its bounds allow, for each parameter (the rule by signature), and the drops, operators and `Deref`s below. This has to come from the body being marked, not from a list of places that somebody remembered.
- **A macro call that is not expanded, or a name that leads nowhere:** open. No limit is claimed.

The first two are the largest gain and the easiest place to be wrong. They are counted in a line of their own.

### The lists

- `forbidden.txt` stays. Its paths are compared with the paths of records when they are joined, so a change of the list costs one run and no reading.
- **New, `foreign.txt`:** each C function as harmless or as a kind of door. What is not there is open. For `std` 185 lines.
- **New, `reviewed.txt`:** a function that reaches a door by its steps, and is harmless because of a *value*: `fs::File::open` calls the same `open64` as `OpenOptions`. Each line has the reason and the hash of the function's text. Another text, and the line counts no more. For `std` I expect about ten: the reasons are in the head of `forbidden.txt`.
  This list is trust and not proof. Both are for the owner, and are protected.

### How it stays right

A file is named by a hash of all that it was made from. A record with another name is not used, and one that is not there makes the package open.

| What changes | In the name | What happens |
|---|---|---|
| A dependency, its version, `[patch]`, a changed file in the registry folder | The hash of every file that was read | Its file is made anew, and those of the packages above it. The rest stays |
| Features, target, `cfg` | The set that Cargo uses for the whole build, not the default of the package | As above |
| The compiler | Release and commit, as for the record of `std` now | All are made anew, about once in six weeks |
| ploke's reader | A number, as `VERSION` in `known/stored.rs` | As above |
| The deny list and the two others | Nothing: they are not in the files | Only the check runs again |
| ploke's code | Nothing | Only the check runs again. This is each step of the loop |

**Versions of one package** are two files. Inside a file a function has a number, and a function elsewhere is (package of this build, number). So no ID has to change, and nothing outside is in the database. From ploke's code the path that `body_outside` has leads into the file, by the version that `dependency` names for that crate.

**Who makes them:** the parent, never the child, and outside of what a child can write. A child that can write a record has no check. A child that changes `Cargo.toml` is refused, or waits until the parent has read what is new. Its build scripts and macros are B1 and B2 in `protection-gaps`.

### Cost, estimated and not measured

- Making: 55 s to read as today, then types. ploke has 34 expressions for each body; for 168,000 functions these are 5.7 million, at the 60 microseconds that `design-types-in-code.md` allows about 6 minutes of one core, 90 s of four. Once.
- Memory while making: one package with its trees, and of those below only signatures. They are read entry by entry, as `known/stored.rs` does. So the largest package decides and not the sum: well below 1 GB.
- Each check: about 105,000 functions more than the 35,000 of ours, at the higher count, with 4 to 10 steps each. A pass over lists of numbers: I expect 1 to 3 s and less than 200 MB.
- **Stop and decide** if a check takes more than 10 s, or if more than 5% of the functions that ploke names are open for "type in a foreign body".

## 5. Programs that try to get around it

29 programs, each run. By hand: of the 23 that open a door 22 would be found, 1 is open, 0 cleared. Of the 6 harmless ones 3 would be cleared and 3 refused. **This is my own reading of my own design,** so it shows where I looked and not that it holds. The most useful ones:

| Program | What it hides | What catches it |
|---|---|---|
| `std_hint_that_nobody_expects` | `extend` calls our `size_hint`. A rule by hand says "`next`" | The body names the item |
| `std_adapter_in_between` | `write!(L, ..)`: our `write` is three steps away, behind a type of `std` that becomes a `dyn` | `Makes` keeps the type with its parameter |
| `std_waker_table`, `std_error_dropped_elsewhere` | The type at the call says nothing of ours | `Makes` where the value was made |
| `ext_pointer_changes_its_type` | `fn()` goes in, `unsafe fn()` is called | A changed pointer fits all signatures |
| `ext_name_filled_in_by_us`, `std_symbol_replaced` | `ext`, or `std`, calls a C name that *we* define | Names are looked up in the build first |
| `ext_registered_before`, `ext_static_makes_itself` | No argument at all | `Touches` |
| `ext_step_that_nobody_wrote` | A `Deref` in a foreign body | Types there; else everything that the bounds allow |
| `ext_const_that_is_code` | A const of a trait holds the function | An ask is an item, not only a method |
| `ext_hidden_type` | The door is in a closure of `ext`, and runs where `next` is called | The hidden type is stored |
| `ext_feature_of_another_member` | The door exists only in the build | The name of the file |
| `ext_assembly` | A system call without a name | Open until reviewed |

**Without a program:** two versions of one package where only one has the door (needs Cargo); a changed file in the registry folder; a record that a child wrote.

**How one notices a fault,** by rustc and not by us:
1. *Doors of `std` and packages:* the relocations of the compiled code. For each function that is there, each C function that it reaches has to be in its answer. For `std` this was done once, as the head of `forbidden.txt` says; here it is a test. It covers what is not generic.
2. *Asks:* small programs that call each of the 1,457 functions of `std` with a type whose every impl writes down its name. What was written has to be in the answer. This runs the real code, but only the ways that the values lead to.
3. *Steps:* `--emit=mir` for a package: each call and drop there is a step here. As `check-reach --mir` does for ours.
4. *Against the rule by signature:* what a record asks has to be part of what the bounds allow. No rustc needed. More means a mistake in the record, or a second form in `std`.
5. A step that is taken out of a record on purpose has to make 1 to 3 fail.

## 6. What stays open, and the order

**Even if all is built:**
- **C code.** SQLite, `ring`, `aws-lc`, `onig` and others are leaves. Each name needs a line, and a line is trust.
- **`unsafe` in packages.** All of this supposes that a pointer has the type that is written. A package that builds a function pointer from bytes is not seen. Nor is assembly.
- **Values.** `write(false)`, a path, a flag: refused or reviewed.
- **One set for each `dyn`.** One `dyn Error` with a door makes the drop of each `io::Error` forbidden, as in the earlier designs. Point 5 of the check helps where no value was stored. For `tokio`, which stores everything, it does not.
- **A static that can hold code and is touched by nearly all**, such as the logger of `log` or `tracing`. Then everything that logs runs every logger. That is true, and can be costly.
- **Second forms in `std`** can use a trait that no bound names. All forms are read, but the argument "only what the bounds allow" does not hold there; judge 4 has to look at the 142.
- **Whether the source is what was compiled.** For `std` the commit is compared. For packages the build has to use the files that were read (C2).
- Too much memory, endless loops and full disks are no doors, and are not seen here.

**Order.** Each step is of use alone:

1. **The two lists and judge 1 for `std`.** Then the claim "these paths are all doors of `std`" is a test and not a sentence in a file. No new reading.
2. **Steps of `std`, with names only,** and the rule by signature for "back". By the count above more than four of five functions of `std` reach no door even so. Measure on the 1,457 first; drops and operators are missing in my count.
3. **Types inside of `std`.** Then the record says what is asked, and the rule by signature is only needed for bodies that are not understood. From here on `insert` runs our `cmp` and not our `partial_cmp`.
4. **Files for packages, first the types and signatures only,** in the form that `std` has, with versions and features in the name. This also gives `design-types-in-code.md` the types of packages, and drops of their types.
5. **Steps of packages,** names and types together. By names alone it is not worth switching on: 52%.
6. **Statics and arguments** (point 5), then the sets of what really becomes a `dyn` in place of all that have the trait.
7. **ploke's own generic functions** in the same form.

**Least sure:** how many types in foreign bodies ploke can find out. Everything after step 3 depends on it, and I have no number. The cheapest test is step 3 on `std` alone: if more than 5% of the steps there stay unknown, packages will be worse, and D has to be thought about again for packages (not for ours).

## For the owner

- May `foreign.txt` and `reviewed.txt` exist? They are the places where a person says "harmless". Without them `File::open` can never be clear.
- Is it acceptable that a new dependency waits for a parent that reads it, some minutes, before a child with it is checked?

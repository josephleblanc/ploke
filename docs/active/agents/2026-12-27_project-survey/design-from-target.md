# Design: from the target backwards

2026-12-30, branch `wren/m-from-target`. A proposal. Of its parts, type inference (steps 1 and 2) and the records of packages are built since. The sample is [sample-from-target.txt](sample-from-target.txt). A second design from compiler
theory is written at the same time, and I have not read it. Numbers without a source are mine; how they were made is at the end. Estimates are called estimates.

**Requirement of the owner, given while this was written:** the deny list is not the only use of the graph. The graph models types and calls as completely as the source allows, for ploke
and for packages, since later questions (data flow) need them. So types are the spine here, and everything coarse is a second line beside a gap, never in place of the answer.

## In short

1. The 33,000 "can't tell" are not thousands of problems. They are mostly **one missing fact, the type of an expression**, which is then counted as method, drop, coercion and deref.
2. Types alone make little clear, since below nearly every function stands `std`. **Types and what `std` runs** together: at most 45%. Packages add the rest.
3. Coarse bounds do not replace types. By name alone they settle the method calls of 30% of the pieces that have an open one. They are worth having as a **limit in each gap**.
4. "Can't tell" hides four different things. Two of them are complete answers and should stop being called gaps: *it depends on the caller*, and *one of this list*.
5. The first thing to build is not in code of ploke at all: the **signatures and impls of packages**, in the form that `std` has. 57% of the method calls wait for them.

## 1. What the data says

**The sample.** 40 functions and methods that cannot be told, read one by one:

| What a person says | | |
|---|---|---|
| Harmless | 33 | |
| Harmless itself, runs what the caller gives | 6 | a closure, `T: Deserialize`, `impl PutRow` |
| The program decides at run time | 1 | two log lines |
| Something that the list is there for | 0 | |

What a machine has to know to say the same, each function once, by the hardest thing that it needs:

| Missing knowledge | of 40 | Example |
|---|---|---|
| Types from fields and signatures of ploke, signatures of `std`, what `std` runs, the features of the build | 20 | `chars().count()`, `&self.name` |
| Also signatures or names of a package, not its code | 4 | the fields of a `cargo_metadata` message; does `colored::*` bring another `None`? |
| Also what a function of a package runs | 9 | `serde_json::to_string`, `Sha256::digest` |
| Also what the caller gives | 6 | |
| Also what is set at run time | 1 | |

- **Closures:** 9 of 10 are harmless, all by the first group. Their parameters have no written type: it comes from the method that they are given to. So closures need the *order* of rustc's inference.
- **Derived methods:** four are harmless; six are `Debug`, `Serialize`, `Deserialize`, which work on what the caller gives.
- **The 10 clear ones** are getters, constants, a `match` that gives texts, an empty function. Nothing that does something is clear today. All 10 are right.
- By the way: code behind `include!` has the place of the `include!` line, so C6 and D7 send the reader to the wrong file. Files that belong to two targets count twice (2,218 of 51,719 lines).

**Why a reason is rarely the only one.** I expected the reason to be the depth of the call tree. It is not:
- **95% of the pieces have a gap of their own** (34,993 of 36,868), most of them two to four kinds. The median piece leads to no other piece at all today, since `x.name()` leads nowhere yet.
- `x.name().other()` with an unknown `x` is counted as method, drop of the result, coercion of what is passed on, and `Deref` of a field. **The reasons are symptoms of one fact.**
- So "only reason: drop, 528" does not say what drop is worth. A lane for each reason moves almost nothing until the last one is ready. Work should be ranked by missing *fact*.
- If all gaps that a type would settle go, 23,589 pieces (64%) have none of their own. With names and the right features 35,300 (96%). That is an upper limit, for the piece itself.
- **Then depth begins to count.** Each solved call shows what is below it. The number of clear pieces will hardly move for a while. That is not a sign that something is wrong.

**How far it can go**, by the machine code of `ploke` and `ploke-eval`. Written pieces that cannot be told today and are in these programs, 20,466:

| Reaches nothing | Only processor instructions (`std::arch`) | These, and something unknown | Unknown only | On the list |
|---|---|---|---|---|
| 45% | 2% | 12% | 23% | 18% |

Machine code is worse at some things than source: a text error of `serde_json` or a `memchr` that picks its version at the start are "unknown" there, and known in the source. So 45% is a floor for what is truly harmless, and about 80% the ceiling.
Of all our functions, derived ones too, 45% are harmless and never enter a package, 7% are harmless and do.

## 2. What has to be true for "clear"

Backwards, each line needs the next:

1. **No chain of calls from here leads to a function on the list**, except through an entry of protected code.
2. So for each piece the list of what it runs is **complete**, and so for all below it.
3. So each place in the code that can run something has an answer that says it is complete: calls, methods, operators, `?`, `for`, `.await`, conversions, drops, and what is handed to other code.
4. So each expression has a type, or the place has a limit under which nothing is forbidden.
5. So names, signatures and impls are known for everything that the code can name, in packages and `std` too: a trait that was not read can have a method of that name.
6. So the code is the code that is built: these features, this target, macros and derives expanded.
7. Outside of all that: memory is as Rust says. `unsafe`, C code and faults of rustc can break every line above.

A list of functions is only as good as line 1 of it. **Today's list mixes two things:** getting a power (`Command::new`, `File::create`) and anything below a path (`tokio::runtime`, `libc`, `std::arch`). Dropping the sender of a `tokio` channel counts as
"starts threads". Of the 1,156 names in `ploke-eval` that step to the list by code outside, 704 do so (or also do so) by dropping a value. The list should name where a power is *got*, and each C function at the bottom gets its own line, harmless or not.
One thing is missing on it: `std::env::set_current_dir` is safe Rust, and changes where a relative path in protected code leads.

## 3. The ways, as equals

"Settles" is about the 36,868 written pieces without tests. An attacker is a model that writes anything that compiles.

| Way | What it settles | What an attacker does | What it leaves for later questions |
|---|---|---|---|
| **A. Precise types first** | Own gaps of 23,589, with names and features 35,300 (upper limit). Clear: up to 45% once `std` is known too | Looks for a construct that ploke types wrongly. The defence is the comparison with rustc: wrong has to stay 0, open may be more | **Everything.** Data flow, "who calls this", proofs |
| **B1. Coarse: the name of the method.** If no method called `len` anywhere reaches the list, the type of `x` does not matter | 47% of the open method calls; all open calls of 7,419 of 24,425 pieces (30%). `new`, `lock`, `get`, `to_string` are spoiled by one bad user | Names his method like a harmless one. That helps nothing, as his own is in the set | A set of candidates. Nothing for data flow |
| **B2. Coarse: no `Deref` here reaches the list** | Nearly all of deref and coercion. ploke has two impls. Outside: `Lazy` (runs a closure that somebody wrote) and `Pin` (passes on) | Writes a `Deref` that opens a door: seen, it is ours. Hides it in the closure of a `Lazy`: the closure is a piece | The type stays unknown |
| **B3. Coarse: no `Drop` reaches the list** | **Nothing.** Three of our 28 delete a lock file, so one unknown drop could always be that; of 258 impls of packages 93 reach the list (lane `runs`) | - | - |
| **C. Effects at borders:** each package or function says what it can do, and only the border is checked | 250 of 493 packages never mention a file, a process, the network, a thread or C (a text search, not a proof). 99 of these have `unsafe` | Writes a false declaration, so it must be computed and not believed. Goes in by a closure or trait that he hands over | Summaries by package. Good for speed, useless without the calls inside |
| **D. Restrictions** outside of protected code | `unsafe`: 46 pieces have it. `dyn`: 19 pieces are known to call one directly. New packages: none are needed for an edit | This is what stops the worst: a pointer to anything, an exported name that replaces `write`, `asm!`, a planted package | Nothing lost. It adds no knowledge either |

**What the last two buy.** `unsafe`, `asm!`, `extern`, `no_mangle` and new packages outside of protected code: refuse them. It costs nearly nothing today, and without it no other line of this document holds. `dyn`: do **not** restrict it. It is everywhere in good code
(`dyn GraphNode`, `dyn Error`), and the types say who becomes one. A narrow rule can come later: what holds a door does not become `dyn` outside of protected code.

**Rapid type analysis** (only types that the program really makes count) was made for C++, where it and two simpler ways were compared; the best led 71% of virtual calls to one function ([1]). For us it is the right answer for `dyn`, and only there: rustc fills the table of a `dyn` at the place where a type *becomes* one,
and counts all its methods as used there ([2]).

**One more reading of the same facts.** If *every* unprotected piece is checked, a chain of ours that reaches the list has a last piece of ours that steps there itself. So "does this piece itself step to something outside that is on the list?" is enough for the deny list, and it does not add up down the tree.
Of 11,137 functions and methods in the two programs 70% step only to harmless code outside, 2% only to processor instructions, 4% to the list; for 23% the machine code cannot say.
- It is no shortcut around types: `x.spawn()` and `let t: _ = Default::default()` need them just as much. It is one more column in the report, from facts that are there.
- It tells the model which *line* to change, and it does not refuse 200 callers for one bad function.
- It promises less in one place: a value that protected code hands out (a `File`, a `TempDir`) can be used outside. Then the types that an entry gives back have to be looked at. The answer for the whole chain stays the main one.

Close to this, for others: Cargo Scan marks a closure as an effect where it is made, and calls 3,434 of 10,000 packages free of effects ([3]). Google's Capslock follows calls and takes every type that a value can have ([4]). Joe-E takes constructors such as `new File(name)` out of Java ([5]). None of them can do without calls and types either:
Cargo Scan asks rust-analyzer.

## 4. The design

**A with B1 and B2 as limits inside the gaps, C as the form in which code outside is kept, D as a precondition.**

**Four answers instead of one "can't tell".** Every place that can run something gets one of these, and a function gets the worst of those below it:

| Answer | Meaning | Complete? |
|---|---|---|
| *This one* | Exactly this function | Yes |
| *One of these* | `dyn`, a function pointer: rustc does not know which, but the list is closed | Yes |
| *As the caller says* | `T: Shape`, `f: impl Fn()`. Answered for each caller | Yes, as a question |
| *Not known, at most these* | ploke lacks a fact: which one, and the limit if there is one | No |

The check may use the limit. The graph shows it as what it is, a gap. A line of the report counts what is clear only by a limit.

**Phases.** Each may trust only what the one before it promises.

| # | Phase | Gives to the next | For |
|---|---|---|---|
| 1 | **The code that is built:** features, `cfg`, macros, derives | Every piece exists, or a gap stands where it is missing | ploke, packages, `std` |
| 2 | **Names, signatures, impls** | For each type all its fields, impls and bounds; for each trait all its items. "Has no such method" is an answer, too | the same |
| 3 | **Types in each body**, alone, from signatures only | For each expression its type, what the compiler puts in between, and the method | the same |
| 4 | **Steps:** what each place runs, drops and hands over, with parameters left open | A complete list of the four answers above | the same |
| 5 | **Fill in:** the parameters by each caller, `dyn` by the types that become one | No open parameter, except in functions that are asked alone | the program |
| 6 | **Questions:** deny list, who uses this, later data flow | | |

Only phase 6 knows the list. It must not leak into 1 to 5: a record that says "harmless" is worthless on the day the list or the question changes.

**Cycles**, and how each ends:

| Cycle | Solution |
|---|---|
| A macro makes names, a name finds the macro | Rounds until nothing new comes, as now; a name that a macro *may* still make is a gap |
| In a body: the type decides the method, the method decides the type | The order of rustc: unknowns, tried again when more is known. The type of `x` has to be known *at* `x.name()`: the methods are looked for on the type and on each step of its `Deref` ([6]) |
| A trait question that needs itself | A stack of open questions; the same question again is "yes" for `Send`, "no" or a gap otherwise |
| `impl Trait` hides a type that only another body knows | The type stays hidden, and the step is "what that function makes". No body waits for another one |
| Functions that call each other | One group, one answer (Tarjan), as now |
| Versions that grow (`f::<Vec<T>>` in `f::<T>`) | A limit as in rustc, then a gap for this caller |

**What is kept, and what an edit makes invalid.** rust-analyzer builds on one sentence: typing inside a function body never changes facts about anything else ([7]). Phases 3 and 4 have that here.

| Kept | Where, how long | Invalid after |
|---|---|---|
| Record of a package and of `std`: signatures, impls, types and steps | A file for each version, features, target and toolchain. Years | `Cargo.lock`, features, toolchain. Never by an edit of the loop |
| Types and steps of our bodies | By body, in a cache beside the database, by the hash of what was read | An edit in this body, or another answer to a question that this body asked |
| Answers for functions | Not kept. Computed over groups in one pass | Always |

- **An edit in a body** is cheap: this body again, then the one pass. Measured by lane `calls`: 0.3 s for a line in `ploke-core`.
- **An edit in a signature** is the expensive one: 22 s for `ploke-core` (same lane), since all above it is read again. The remedy is rustc's: each body notes *which questions* it asked (this field, "does `X` have a method `n`"), and is done again only if one has a new answer. rustc calls such results red and green ([8]).
  The notes are cheap if phase 3 writes them from the start.
- **Memory:** one record at a time while they are made, and only the parts that are asked while they are used.

## 5. What is there

**Keep:** the tree for each body with typed IDs. `Answer` with `All` and `AtLeast`. The third kind of type, *withheld*, in `design-types-in-code.md`: it is the best idea in these documents, and what rust-analyzer lacks. The record of `std` made by our own parser. One record for each package, steps and not verdicts.
Parameters filled in by each caller. The groups in `spread.rs`. All three judges: rustc's types, its MIR, the machine code.

**Change:**
- **Signatures of packages come before everything else.** `design-outside-compared.md` has them as step 1. In the branches I looked at, the record of `std` moves, and I found none for packages. Until then 38% of the method calls stay open however good the types are, because an unread trait *could* have that method.
- **Types from the outside in, now.** The first version works from the parts upwards, which the design itself names as the way that loses. It is fine as a start. The next piece has to be the unknowns, and no more special cases before them: closures, `collect()` and `Vec::new()` cannot be reached any other way.
- **The report counts missing facts**, not symptoms: "this expression has no type, because ..", and all that hangs on it. And it says the four answers apart.
- **A limit in every gap**, before more code makes gaps without one.
- **The list** by definition and not by path (a branch has started that), with the powers and the C functions apart.

**Throw away:** all 493 packages in one database (7 GB at the peak, nothing more clear: measured, and rightly not built). More rules in `check-reach` that guess types from text. The idea of one limit for all drops.

**On the wrong track is no lane, but the order is.** `runs`, `calls`, `std` and `bodymacros` each finish one symptom, and none of them moves the number alone. Parameters by caller and `dyn` can wait: they need types at each call.

**Order:** (1) features of the build, question 26: 712 pieces wait only for that, 10,877 have it. (2) Signatures and impls of packages. (3) Unknowns, closures, expected types. (4) Drops, operators, conversions from these types, for all bodies at once. (5) Steps of `std`, with the C functions at its bottom.
(6) Steps of packages, those that ploke calls first. (7) Callers and `dyn`. The refusal of `unsafe` and new packages can come at any time. It does not wait for anything.

**Expensive to turn back in some weeks:**
1. **The form of the record of a package.** Types of expressions in foreign bodies can be left out, but their steps must keep the type arguments. An answer to today's question instead of steps is a dead end.
2. **IDs without the version:** 50 names stand for several versions with the same IDs. Every stored fact about packages is built on them.
3. **A type that does not say why it is missing.** Each user of types learns to live with it.
4. **What a body asked** is not written down. Later every rule of phase 3 has to be touched again.
5. **Types of expressions thrown away after the check.** Data flow needs them, with what the compiler puts in between. Keep them by body, in one value. Rows in Cozo would be 924,000 for ploke, and nothing asks for them there.

## 6. The curve

Written pieces without tests, 36,868. Estimates, except where it says measured. "Graph" is the share of ploke's `x.name()` that lead to a complete answer.

| After step | Clear | How sure, and why | Graph |
|---|---|---|---|
| Today | 1,789 (5%) | Measured | 25% (first version of types, lane `calls`) |
| 1 Features | 2,300 to 2,500 | Sure: at most 712 more | 25%, but of the right code |
| 2 Signatures of packages | about the same | Sure. It opens the way only | 45 to 60% |
| 3 and 4 Types, and what follows from them | 3,000 to 8,000 | Unsure: `std` is below nearly everything | 90 to 97% |
| 5 `std` | 12,000 to 16,000 (33 to 43%) | Fairly sure of the top: 45% never enter a package and reach nothing | the same |
| 6 Packages | 19,000 to 23,000 (52 to 62%) | Unsure: nobody has measured types in foreign bodies | the same, and inside packages |
| 7 Callers, `dyn` | 23,000 to 27,000 (62 to 73%) | Unsure: 23% are "unknown" even in machine code | 97 to 99%, as one or as a closed list |

Of the rest at the end about 15 to 20% really reach the list, as it is today, and 10 to 20% cannot be told. A better list makes the first number smaller, not the second.

**What stays unknown, and why:**

| | In the check | In the graph |
|---|---|---|
| **rustc cannot tell either:** which `dyn`, which function pointer | Settled by the whole list, unless one of it reaches the door | The list is complete, the one is not known. At most 8% of our functions make such a call (3,869 of 48,172 in machine code, with drops of a `Box<dyn ..>`) |
| **Nobody can, from this function alone:** a parameter | A function that is asked alone has no yes or no, only for its callers | Complete, as a question |
| **What is set while it runs:** the logger, the panic hook, statics that hold code | The list of all that is ever put there. If protected code puts it there, it counts as its work | A list for each such static, not built |
| **No Rust to read:** C, assembly, system calls | A person judges each name, once | Ends at the name |
| **Broken by `unsafe`**, or by a known fault in rustc: safe code can keep a reference too long, open since 2015 ([9]) | Never provable. Refuse `unsafe`; for the fault an outer limit has to stand behind the check | The graph is right only for programs that obey Rust's rules |
| **Not built yet, and nothing in the way** | Package signatures and steps, unknowns in a body, statics, versions of parameters | The same |

"What does the value hold?" (the path given to `write`, the text given to `git`) is not a question about types. The graph makes it possible to ask, and does not answer it.

## 7. What I am least sure of

- **Types in bodies of packages.** They use more of the trait system than ploke does. If more than one step in twenty stays open there, step 6 stops far below my number. Measure on `serde_json`, `tokio` and `cozo` before the format is fixed.
- **"Unknown only", 23%.** I count half of them as harmless, from reading the causes, not from a count.
- The two programs hold 21,500 of the 36,868 pieces. For `xtask`, `ploke-egui` and unused code I assume the same shares.
- The sample is small: 33 of 40 means between 68% and 91% (95% interval).

**For the owner:** question 26 (features) is first in the order. Is `std::arch`, processor instructions, on the list? In the machine code 3,808 pieces reach nothing else that is on it. May code outside of protected places contain `unsafe`, or add a package? I would say no to both.

## How it was measured

- Pieces, gaps, steps: `check-reach` on `wren/merged` (`3ec3cecc4`) with `wren/m-bodymacros` (`379a7f0c1`) merged, changed to write all facts to a file: 53,676 pieces without tests, 36,868 of them written. The sample is from `d69fe7118`, some hours older.
- Machine code: `check-reach --binary ploke-tui ploke-eval` at the same state, changed to write its graph. A judge for one debug build on x86-64. "Names" are all functions of ours in it, derived ones and closures too: 48,172. "Itself" stops the walk at functions of ours.
- Names that can reach the list (B1): 2,443, from the functions outside of ploke in these two programs. More code gives more names, so 30% and 47% are upper limits.
- Packages (C): the 493 of `cargo tree -p ploke-eval -p ploke-tui -e normal,no-proc-macro`, words such as `std::fs`, `libc::`, `extern "C"`, `unsafe` in their sources without comments. 116 have none, 99 only `unsafe`, 35 only processor instructions.
- `Deref` and `Drop` of ploke: a text search in `src` folders.
- From others: 57%, 38% and 25% of the method calls, 0.3 s and 22 s (lane `calls`), 258 `Drop` impls (`runs`), 7 GB and the 50 names (`users`).

Sources, opened 2026-12-30. [1] and [5] only as a summary page, not the paper.
[1] [Bacon and Sweeney, fast static analysis of virtual calls](https://research.google/pubs/fast-static-analysis-of-c-virtual-function-calls) ·
[2] [rustc, the collector](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_monomorphize/collector/index.html) ·
[3] [Cargo Scan, "Auditing Rust Crates Effectively"](https://arxiv.org/html/2602.06466) ·
[4] [Capslock, caveats](https://github.com/google/capslock/blob/main/docs/caveats.md) ·
[5] [Joe-E](https://en.wikipedia.org/wiki/Joe-E) ·
[6] [rustc, method lookup](https://rustc-dev-guide.rust-lang.org/hir-typeck/method-lookup.html) ·
[7] [rust-analyzer, architecture](https://rust-analyzer.github.io/book/contributing/architecture.html) ·
[8] [rustc, incremental compilation](https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html) ·
[9] [rust-lang/rust#25860](https://github.com/rust-lang/rust/issues/25860)

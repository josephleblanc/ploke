# Design: what can each piece of code reach

2026-12-30, branch `wren/m-check`. For `cargo xtask check-reach`, a tool that measures how far ploke is from a deny list. It blocks nothing and nothing depends on it.

## What goes in

One type, `Facts` (`xtask/src/reach/facts.rs`). A **piece** is anything with code that can run: a function, method, closure, const, static, the function of a procedural
macro, and also code that is known to exist and was not read (a macro call in the place of an item, a build script). For each piece there is one `Answer<Vec<Step>, Gap>`:

- a **step** is what the piece can run: another piece, or a path outside of what is stored;
- a **gap** has a reason, the name as written and its place. `Answer::All` means that nothing is missing.

Today `Facts` is made from two sources. The *database* says what a name leads to and which names have no link. The *tree* of the same piece, with its macro calls expanded, says
what is written: each call, macro call, operator, `?`, `for`, `.await`, `*x`, `x[i]`, `unsafe`, and each value that is dropped. What the tree has and the database does not mention is a gap of its own
reason, "not in the graph". So the graph cannot look complete by being silent. Signatures, fields and headers are still read from the text (`source.rs`).

A closure is a piece, and whoever writes it can run it. A link that is known to be unsafe in the [review](review-call-graph.md) (faults 1 to 3) is a gap, not a step.

## What is computed

Two properties of the graph of pieces, which only grow along calls: the set of forbidden functions that are reached, and the set of reasons.

1. **Cycles.** Tarjan's algorithm puts pieces that can run each other into one group. All members of a group reach the same, so they share one answer. The groups have no cycles, and the algorithm gives
   them in the order "callee first".
2. **Many callers.** One pass in that order: a group has its own facts and those of the groups that it runs. Each group is computed once, each step looked at once. Both sets are bits in a number, so a step costs one `or`.
3. **The shortest way.** One search over the steps backwards, starting at all pieces that name a forbidden function. Each piece keeps the next step, so a way can be printed for each without storing it.
4. **How many functions a place blocks.** The groups again, callers after callees turned around, with one bit for each of 64 places at a time: is this caller above this place?
5. **"Only this reason".** From the sets of reasons: how many functions have exactly this one, and which reason to solve next, after those before it, settles the most.

`--pieces` writes the answer of each piece, and `--against` compares with such a file of an earlier run, piece by piece. Sums do not show a wrong answer: a fault that called 88 tests forbidden was seen only so.

**What the answers depend on besides the code:** the results of build scripts, which ploke takes from `target/`. The report begins with the packages where there is none that holds now, and the command that helps (`cargo check --workspace --tests`).
`count-calls` does the same. The file of `--pieces` has them in its first line, and `--against` refuses two runs that did not know the same. For a file without that line it only says so.

**Protected code** changes the graph before this: for pieces outside, a step from outside to an entry point is taken out, so the way ends there. A step to any other protected piece stays, and from outside a **certain** step to it makes the piece `forbidden`, as a way to a
door does (`design-clear.md`, section 4): the report names the way, and the line of `--pieces` ends with that piece. A step that is only one of several to such code is `can't tell`, with the reason `may-cross`. That is for the outside only: protected code may run
protected code, and a type that is only named runs nothing. For pieces inside nothing is taken out. So it is computed twice, and
each piece takes the answer of its side. Built on 2027-01-01; before, only a door made a piece `forbidden`, and 8 functions of ploke
were `clear` while they ran protected code that was no entry point. The programs are `tests/rustc_reach/protected.txt`.

**The answer** of a piece outside: a forbidden function is reached: `forbidden`; else there is a reason: `can't tell`; else `clear`. Inside, the first is `allowed`, and it says whether there may be more.
`clear` has no other way to come about: a piece without facts does not exist, and one that could not be read has a gap.

## A second way, and why not

**A walk from each function on its own**, as the test `what_start_reaches` does. It is shorter, and gives each function its full list of reasons with places. But common functions are walked again for each of their callers:
about 40,000 functions times the thousands that many of them reach. The usual repair, to remember the answer of each function while walking, is **wrong with cycles**: if `a` calls `b`, `b` calls `a`, and `a` then calls a forbidden
function, `b` is finished and remembered before that is seen, and looks clear. That is just the fault this tool must not have, and it shows only for some orders of the calls. With groups it cannot happen.

**As rules in Cozo** (`reach[a, c] := reach[a, b], step[b, c]`) loses too: the rule makes a row for each pair of function and what it reaches, which is what the bits avoid, and the ways and the bits of step 4 are not expressible.

rustc does it as the first way does, from the roots only (`rustc_monomorphize/src/collector.rs`, `collect_items_rec`, one shared `visited`), since it needs one answer for the whole program and not one for each function.

## What this cannot be better than

- The two lists are written by hand and provisional.
- A gap says *that* something is missing. How dangerous it is, it does not say.
- A piece that was made in a build with other features or for another system is not looked at. The report counts what stands under a `cfg` that is off.
- **Features that the build turns on and with which ploke did not read the package** (`unread-feature`): nothing in such a package is clear, and nothing that calls into it. In two small programs the check said clear and rustc ran the forbidden function: for a statement under such a feature, and for a function that exists once with it and once without. The report lists the packages with the features. It goes when each member is read with the features of the build.
- A panic is an edge of its own: `a + b` on numbers can panic without any call that is written, and then the panic hook runs, which a program has once. The report says how many `clear` functions can panic, and what sets the hook. The drops up the stack that run then are in the answers of the callers. Endless loops, deep recursion and memory are not looked at either.
- `clear` is about forbidden functions only. Changing what protected code reads (a setting, a static, a trait impl that it calls) can do harm without reaching any of them.

## How it is judged

- **Small programs** with a known answer, since rustc ran them (`--programs`): those of the call graph review, those of the second review of 1 Jan, others that aim at this tool, and harmless ones. Eleven files under `tests/rustc_reach/`, 704 programs. A test fails if a program that opens the door is `clear`. Since 2027-01-01 (`b6795c64b` to `bc6a2ef01`) each program is judged twice:
  - **By the verdict of `start`**, as before. A wrong verdict is told, `MISSED` or `WRONGLY FORBIDDEN`, and does not fail the command: today 1 and 4, the same as before the judge. The verdict still does not show a wrong link: every `x.name()` in code that runs has the reason `method`, so a program stays `can't tell` even if the call graph names the wrong method with certainty. Of the 18 programs with a macro in or on a trait, 16 had a certain and wrong answer, and none of them was missed by the verdict. The second judgement shows them.
  - **By what really runs.** `cargo xtask check-reach --programs --ask-rustc` lets rustc say of each program which functions of the program's packages it compiles into it (`-Zprint-mono-items`); that is kept in `*_ran.txt`. The rule in one sentence: each of them is a piece that ploke reaches from `main`, which runs `start`, or a gap on the way can hide it; what is neither is a **miss**, and the command fails. The rule is in one place, `ploke_test_utils::ran`, and `--programs` and the test `what_start_reaches` of `ploke-db` both call it, each with the pieces of its own reader (`xtask/src/reach/judge.rs`, `crates/ploke-db/tests/unit/what_start_reaches/judged.rs`).
    - **What a gap hides** is by its cause (`Scope`): a macro, code that was not read, `unsafe`, what the caller hands over, a value that holds a function: anything; `x.name()`, a name that the graph could not follow, an item of a trait: a function of that name and what is made inside that name; an operator: the methods behind the operators, `x[i]`, comparing and `*x`; `*x`: `deref`; a drop: `drop`; a derive: what `std` derives; a step into `std` or a package that was not read, a `dyn`: the methods of our impls, which that code calls back.
    - **Code that only a build script brings** is a piece for each function that is written in it, with its name and the gap `unread`. So a gap by name, such as the `fill` of `cup.fill()`, hides `#[cfg(loud)] fn fill(&self)` and what that runs.
    - **A gap is an excuse only when it is what happened.** A gap that hides a function of which no piece has the code hides anything, since the code is not here. A gap by name that hides nothing that rustc runs is doubtful: what ran under that name is not here either.
    - **Names.** rustc names a function by its way (`start::inner`, `hide::<impl H for L>::hi`, `<L as V<u16>>::go`, `start::{closure#0}`) and ploke by a path with the package (`app::start::inner`, `app::hide::<impl H for L>::hi`, `<app::L as app::V<u16>>::go`, `app::start::{closure}`). The type and the trait of an impl are compared by their last name, and by the arguments of that name when both sides write them: `V<u16>` and `V<u8>` are two impls. An impl inside of code is the impl alone in the path of ploke, and is matched strictly. A name that no piece has is `not matched`: open when a gap hides it, and never a miss, since nothing says that ploke is wrong about it.
    - **The other way.** What ploke reaches and rustc does not run is `not run`, and is a fault only when every step to it is certain.
  - **What it found on 1 Jan** (numbers of the last run of that night): 2090 functions found, 770 open with their gap, 0 missed; 248 names not matched, 95 of an impl inside of code (ploke makes a piece for some and none for others), 70 of a trait of `std` for a type of the program (code of `std`, a blanket impl or a method that the trait provides, taken for ours by its type), the rest methods that an attribute macro made, closures by another number, and functions that a macro made. 129 pieces not run, 27 by certain steps: `PartialEq::eq` of `L` and of `G` in four programs of `derives.txt` where rustc runs `lt`, `partial_cmp` and `cmp` only; closures that only receive a method call and are never called, with what they run (`closure_same_lifetime_copied`); code under a feature that is off or a `cfg` that is off (`feature_for_tests_only`, `switched_off_same_method`); and the four programs that are `WRONGLY FORBIDDEN` by the verdict. The verdict alone had shown none of the first three kinds.
- **rustc's MIR** (`--mir <package>...`), where every call and every drop is written down, also those that nobody wrote. Each of them in a `clear` function has to lead to code that is `clear` too. By induction nothing forbidden is reached then, which is stronger than to look for forbidden functions only.

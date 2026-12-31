# Review of design-from-target.md: the whole plan, backwards from the deny list

Read as the frame of the other pages. rustc 1.101.0 ran the programs (in `reviews/frame/`). What ploke does was read on `wren/m-all` (`926048849`) and not run. Kinds: 1 wrong "clear", 2 wrong answer, 3 stays open, 4 slow or complicated.

## 1. In short
- The direction is sound: names, then signatures and impls, then bodies one at a time, then steps, then the whole program. It is also rustc's order.
- Three interfaces are not. **A step carries no type arguments** (1), **phases 4 to 6 are one growing loop and not a row** (2), and **absence has no owner** (3).
- Before building further: one form of a step, with arguments, for our bodies, packages and `std`; and one loop instead of phases 5 and 6. Both are cheap now. Nothing built so far stands in the way, only the stored form.
- The page is a day old and behind its neighbours: `design-calls-through-values` and `design-outside-independent` already have parts of the repair.

## 2. Findings

**1. "Filled in by each caller" knows only calls. Kind 1 once phase 5 is built as written. rustc ran it (`fill.rs`); today ploke says "can't tell" (`Reason::Parameter`).**
`Door` is a type whose `area` opens the door. `go<T: Shape>` runs `T::area`. Each of these opens it, and in the first five no *call* hands `Door` to the function that asks for `T::area`:

| Who fills in | Program |
|---|---|
| A function used as a value | `let p: fn() = go::<Door>; p();` |
| A type that becomes `dyn` | `impl<T: Shape> Run for W<T>`, then `&W(Door) as &dyn Run` |
| A drop | `impl<T: Shape> Drop for G<T>`, then `let _g = G(Door);` |
| `Self` of a default method, by `dyn` | `trait Pre: Shape { fn pre(&self) { self.area() } }`, `&Door as &dyn Pre` |
| A const of a trait | `const H: fn() = go::<Door>;`, run as `(T::H)()` |
| `.await` or a `poll` by hand | `later(Door)` makes the value, `poll` runs it |

- *What follows:* `design-clear.md`, section 4: an open question that "nobody in the build calls" blocks nothing. In the first five the question is `go`'s or the impl's, and no call answers it. If only the item is kept, the door is gone.
- *Rule:* **every edge is (item, all type arguments), whatever makes it:** call, value, conversion to `dyn` or `fn`, drop, const, hidden type. "Nobody calls it" has to read "no edge of any kind leads to it". rustc has no other kind of edge (`Instance` in `rustc_monomorphize/src/collector.rs`).
- The page asks for arguments only for *packages* (section 5, "expensive to turn back", 1). Our own rows and `Facts` have none: see the review of the call graph, 1.

**2. Phase 4, phase 5 and the walk of phase 6 cannot run one after the other. Kind 1 if built as a row. Argument, and `group.rs` for the last point.**
- To fill `T` one needs the callers; to know what is `dyn` one needs filled types (`Box::new(Wrap(x)) as Box<dyn Run>` inside of a generic function); each new member of a `dyn` runs code that fills more. `design-calls-through-values.md` says so ("one loop that only adds"), and so does cycle G of `design-from-theory.md`. The page's table of cycles does not have it.
- "Functions that call each other: one group, one answer" is right for "reaches a door" and wrong for open parameters. `ping<A, B>` calls `A::area` and `pong(b, a)`, which calls `ping` back. `ping(Calm, Door, 0)` is silent, `ping(Calm, Door, 2)` opened the door. The question about `B` appears only in the second round.
- *Rule:* one worklist over (item, set for each parameter) and over the members of each `dyn` or `fn` group, from every start, until nothing is new. Groups (Tarjan) are an order for it, not an answer. Only after it ends does anyone say "clear".

**3. Absence has no owner. Kind 1. Programs are in the reviews of names, items in code, and both trait pages.**
"Has no such method is an answer, too" (phase 2). That answer is needed by phases 3 to 5, and it is true only if *everything that could add one* was read: macros not expanded, impls in bodies and in `const _`, derives, a package not read, a build script. The reviews of names (1, 2), of items in code (2), and of both trait pages (1, 2, 4, 5) each found another way in which one lookup forgot to ask.
- *Rule:* phase 2 hands over two things: the table, and **what could still add to it, by name, trait and type**. Lookup is not possible without the second. `design-from-theory.md` has the theory (a layer that uses "there is none" may only run when the layer below is finished); the frame does not.

**4. A question of (own parameter, item) cannot say what Rust can ask. Kind 3, kind 1 if it is shortened to the parameter. rustc ran it (`goal.rs`).**
`fn a<T>(x: T) where Vec<T>: Tr { vec![x].go() }`; the same with `(T, U): Tr` and `&T: Tr`. All open the door for `Door`. The subject is not a parameter, and asking `T` for `go` finds nothing: `Door` has no `Tr`.
- *Rule:* a question is a whole trait goal with parameters in it, as the solver has it, plus the set from `design-parameters-by-caller.md`. rustc's collector does the same: it puts the arguments in and asks again (`Instance::expect_resolve`). The review of `design-outside-independent.md` (1) reaches the same rule from other programs, and adds what the frame needs too: then the loop does not end by itself, so an argument that grows is *widened* at a limit, never dropped.

**5. "Its own step is enough for the deny list" (section 3, "One more reading") is not so. Kind 1. Our own measurement ran it.**
`measure-own-steps.md`, section 4: eight programs open a door and are fine by this rule, among them `protected_impl`, `protected_static` and `outside_table`. The page names one exception (values handed out). `design-clear.md`, section 6, already keeps the idea only for the message. *Rule:* strike the sentence, keep the column in the report.

**6. Circles that the table does not name.**

| Circle | Kind | What it needs |
|---|---|---|
| **Constants and types.** `[0u8; n()]` with a `const fn n`: the value 3 picks `impl Tr for [u8; 3]`, which opened the door (`constval.rs`) | 3. ploke doubts here (`Doubt::Consts`), which is right | A line in the table: bodies before types, for this one case |
| **Hidden types and bodies.** "No body waits for another one." But `Send` of a hidden type can pick a method (the review of traits across packages ran it), and box C5, step 6, plans to look | 1 when C5 is built | Hidden type as an extra output of that body, asked for by name, with a mark while it is being made |
| **Features, build script and macros.** `cfg` comes from a build script; macros need their package built. Both need programs to run in the sandbox for each child, before phase 1 (gate review, 9; build settings, 2) | 3, and a missing step | A phase 0 with its own inputs and answers |
| **`dyn` and the whole program** | 1 | Finding 2 |

**7. Starts have no phase. Kind 1. Known from the values review, 2; here it is about the frame.**
The plan walks from pieces. `.init_array`, exported functions, the panic hook and the allocator run with nobody above them. *Rule:* phase 1 gives a list of starts for each build. rustc has it as a step of its own (`collect_roots`).

**8. A limit that knows the list. Kind 1 or 4. Argument.**
"Only phase 6 knows the list." But B1 says "no method called `len` reaches the list". That sentence depends on the list and on every open call of every other body. Stored in a gap in phase 3 it is wrong after the next edit. *Rule:* a gap stores the *set* ("any method called `len`"), and the loop of finding 2 has a node for that set.

**9. "Does not wait for anything" (refusal of `unsafe`). Kind 1. Argument.** It waits for macros: `design-clear.md`, section 5, "runs after names, on expanded code". An `unsafe` made by a macro is not in the text.

**Sound:** the three judges; steps and not verdicts in records; `Answer`; "one missing fact" in place of many reasons; `dyn` counted where a type becomes one.

## 3. Contradictions

| This page | Other place |
|---|---|
| Steps and types by body in "a cache beside the database" (4) | `design-reach-tree.md`, line 54: no table, no row. `design-unwritten-calls.md`, line 39: new kinds in `body.links`. `design-gate.md`, 4.8: one value for each body, in the gate's own store. **Four owners of one fact.** |
| "No body waits for another one" | `design-traits-across-packages.md`, section 8, step 6; `design-package-records.md`, section 4, rule 2 |
| Edit in a body: 0.3 s | `design-types-in-code.md`: 4.7 s for the same line, 4.4 of it links |
| Types of expressions must be kept (5) | `design-call-graph.md`: trees are dropped when the package is stored |
| "Today: 5% clear, 25% of method calls" (6) | Inference and records are built since (the page says so in its first lines), and `design-clear.md` has 10.2% judged. The curve starts from an old point |
| Cargo Scan: 3,434 of 10,000 packages "free of effects" | The paper (4.1) looked at each package alone, *without* its dependencies. So it says little for way C |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| One node for each `Instance` (`collector.rs`) | One node for each function, open questions | Chosen | 2,937 functions in place of 8,381 versions in `ploke`; it can be stored; unknown types stay local | At least 4 of 8,472 functions lost, at most 111, by `design-parameters-by-caller.md`; needs 1, 2 and 4 | **Keep**, with arguments on every edge |
| Generic body keeps `mentioned_items`: `Fn(ty)`, `Drop(ty)`, `UnsizeCast`, `Closure(ty)` (`rustc_mir_transform/src/mentioned_items.rs`) | Several forms, no types in them | Happened | None | Findings 1 and 2 | **Change:** this is the form that phase 4 needs. Add place, cause, and trait goals |
| Collection is one recursion with roots | Phases 4, 5, 6 | Happened | Looks simple | Finding 2 | **Change** |
| Impls of a crate graph are complete before any body is checked | Known plus "may be more" | Chosen; ploke cannot expand all | Works with gaps | Finding 3 | **Keep**, but as a type that lookup must take |
| Bodies are asked for on demand, also for `impl Trait` and consts (query system) | A fixed order | Chosen | Simple, parallel | Finding 6 | **Unclear.** Settled by a count: how many calls wait for a hidden type or a const |
| Values of consts are *evaluated* and functions in them collected (`collect_const_value`) | What the initializer names | Chosen, not said here | No evaluator | Names too much, never too little | **Keep** |
| Each question noted with a fingerprint (red and green) | Fingerprint for a package | Happened | Built, and right | 22 s for a signature edit | **Change**, see the types review |

## 5. The frame, if started today
Without a dependency on rustc, a compiler engineer would build: (0) one build: files, `cfg`, script answers, macro answers, starts. (1) Names, with what could still add one. (2) Signatures and impls, each entry with a fingerprint. (3) For each body one small list of steps, still generic, with arguments, gaps, and the questions it asked. (4) One loop over all of it. (5) The policy. The database would hold a copy for search. **That is close to this plan.** The difference is the form of a step, the loop, and one owner for it.

Findings of other reviews that are about the frame, not one page: test and normal build in one answer (names 1, what counts 1); "no other impl" (traits 1 to 5, items 2); validity that depends on more than the package below (gate 6, second gate review 6); starts and gaps in protected code (values 2, 3); macros as a step for each child (gate 9); captures and hidden types that need finished bodies (closures 2, 7).

## 6. Sources
- *In full:* this page and the neighbours named above. Dev guide: overview, query, both chapters on incremental compilation, MIR, monomorphization, type checking summary, method lookup. rust-analyzer: architecture. `collector.rs`, `mentioned_items.rs`, `rustc_middle/src/mono.rs`. "Static Program Analysis", chapters 8 and 10 (text taken from the PDF, figures lost). Cargo Scan (HTML). Capslock, caveats. The first post of rust#25860, not its comments. Joe-E: the Wikipedia page.
- *Only parts:* `partitioning.rs` (about the first 260 lines); `item_tree.rs` and `call_hierarchy.rs` (not all of the tests or code); the page on generated code.
- *Not read:* the paper of Bacon and Sweeney; `mono_checks/`.

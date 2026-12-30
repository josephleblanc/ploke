# The design, seen from compiler theory

2026-12-30. Part 1 was written and committed before any ploke design or code was read, so that
it is an independent opinion. Part 2 compares. **[n]** is a source in the list at the end that
was opened for this; **(memory)** marks what was not looked up.

# Part 1: what the textbooks would say

## 1.1 The order

Read each step as "needs everything above it, complete, for every package it can see".

0. **Inputs.** The exact files, versions, features, target and `cfg` flags of the real build.
1. **Parse.** One file at a time, no dependencies.
2. **Names.** Macros expanded, modules built, imports resolved. Per package, dependencies first.
3. **Signatures.** Types of fields, parameters and results, generics and their bounds, the
   header line of every `impl`. No function body is looked at.
4. **Impl table.** Which type implements which trait, over all packages together.
5. **Bodies.** Types of expressions, which method a call means, conversions, closures. Each body
   alone: it reads steps 2 to 4 and, with two exceptions (cycle E), no other body.
6. **Hidden calls made visible.** Drops, operators, `?`, `for`, `.await`, automatic dereferencing:
   every one is a call, but where a drop happens is known only after the types are.
7. **Summary per function.** What it calls, which functions it uses as values, which types it
   turns into `dyn`, which calls depend on its caller's types.
8. **Linking.** Summaries of all packages joined into one call graph.
9. **Reachability and policy.** Who gets to a forbidden function, and is that allowed.

rustc has the same cut between 3 and 5: "collection" gets signatures and "will not visit the
body of the function in any way" [1]. A *type environment* (the table from names to types that
is given to the checker before it starts) is the first thing a type checker needs in a
textbook [2]. So **"all signatures before any body" is not a refinement, it is the main joint
of the building**. Packages compiled separately exchange just that: an interface. rustc's is
the `rmeta` file [3].

## 1.2 The cycles, and the known way out of each

| | Cycle | Way out |
|---|---|---|
| A | A macro can define names; finding a macro needs names | *Fixpoint* (repeat until nothing changes): rustc keeps a queue, resolves what it can, expands, repeats; no progress is an error [4] |
| B | Types name traits, traits name types (`T::Item`, supertraits) | Compute on demand, note what is in progress, report a true loop |
| C | A method needs the receiver's type; the type may come from a later method | Placeholders for unknown types, filled in by equations (*unification* [5]); a postponed list of trait questions, retried until none moves [6]; expected types pushed inwards, found types outwards (*bidirectional checking* [7]) |
| D | A closure's parameters come from the function it is given to, that function's result from the closure | Take the expected signature from the callee's bounds first, check closure bodies after the other arguments; decide `Fn`/`FnMut`/`FnOnce` last (memory) |
| E | `-> impl Trait` hides a type only the body knows; an array length can need a function run | Treat as an extra output of that body, asked for by name; rustc reveals it on demand [8] |
| F | Functions that call each other | *Strongly connected components* (groups that all reach each other) treated as one node |
| G | Who is called depends on which types exist; which types exist depends on who runs | Grow both together from the start points until stable (*on-the-fly* call graph) |
| H | A generic function calls itself with a larger type, for ever | A depth limit, then "any type" (a *widening*) |

A, C, G are true fixpoints. They end because the sets only grow. That is also the trap:

**Growing is safe only for questions of the form "which are there". It is wrong for "there is
none".** Method lookup asks the second kind: it tries candidates in order and takes the first
[9]. If one impl is missing at that moment, the answer is not smaller, it is *a different
function*. The same goes for glob imports against explicit names, macro shadowing, "only one
impl fits, so the type must be this", and default integer types. Databases have the rule for
it, *stratified negation* [10]: a layer that uses absence must run when the layer below is
finished. For us: **no method lookup before the impl table is complete, or else the answer
must be "all candidates, plus those that could still come"**.

## 1.3 What is known about the parts

**Order of computation.** *Attribute grammars* (Knuth, 1968: values computed on a syntax tree,
each with a rule saying which others it needs) give the general law: draw the dependencies,
sort them, and treat what is circular as a fixpoint of its own [11]. *Demand-driven* systems
do not sort by hand, each question asks its inputs; rustc and rust-analyzer work so.

**Updates after an edit.** Two ideas carry most of the gain.
- *Early cutoff*: recompute what changed, and stop where the result is equal to the old one
  [12]. rustc stores a fingerprint of each result and puts small "projection" questions as
  firewalls in front of large ones [13].
- The boundary that makes it work: rust-analyzer's core invariant is "typing inside a
  function's body never invalidates global derived data" [14]. It is step 3 against step 5.
- Facts that rarely change are marked *durable* and not even checked: 300 ms saved for the
  standard library at each keystroke [12]. General fine-grained tracking costs memory and
  time [15]; a whole-package cache for frozen code is simpler and does the same.

**Who can be called** (method on an unknown type), cheapest first:

| Method | A call `x.m()` may go to | Cost and precision |
|---|---|---|
| CHA, class hierarchy | every implementation for the declared type or trait | One lookup. Needs the whole program |
| RTA, rapid type | the same, only types created in reachable code | One pass; nearly as good at finding unreachable code as better ones [16] |
| VTA / XTA | types that can flow to this variable / method | Settles up to 26%, on average 12.5%, of the calls that RTA leaves open [16] |
| Points-to, 0-CFA | what each expression can hold | Up to cubic time [5] |
| k-CFA | the same, for each chain of k callers | k=1 sometimes not enough, k=2 "generally too expensive" [5] |

"For real-life programs [the first three] are often sufficiently precise" [5]. For Rust there
are measurements: on wasmtime (669,000 lines) RTA took 16 s, points-to with one level of
callers half an hour and 301 GB, with two levels it did not finish [17]. **With 8 GB the choice
is CHA or RTA**, with more precision only at chosen calls. Rust helps here: most calls have
one target fixed by types, unlike Java.

**Summaries.** The *functional approach* analyses a function once and stores its effect as a
function of its input [5]. *IFDS* [18] shows that for facts that travel independently this is
exact and becomes plain graph reachability. "Reaches a forbidden function" is such a fact, so
one bit for each forbidden kind and function, pushed backwards along calls, is exact *for the
given graph*. All imprecision sits in the graph.

**Generics.** Rust fixes generic calls at each use, so the exact graph has a node for each
(function, types), as in rustc's collector [19]. The alternative keeps one summary with
**holes**: "calls `T::read`, whatever T is", filled by each caller; a caller that is generic
itself passes the hole up. It is the same exactness for direct type arguments at a fraction of
the size, and it can be stored with a frozen package. In the *effect system* literature this
is effect polymorphism: `map` has the effect of the function that it gets.

**Function values.** rustc's collector counts a *mention* as a use: a function taken as a value
is an edge from where it is taken, and turning a type into `dyn` is an edge to all methods of
that trait [19]. No tracking of values is needed. The blame goes to who made the closure, not
who called it. Cargo Scan, a tool with nearly our goal, does the same deliberately [20].

**Other ways to the same goal.**
- *Capabilities*: a function can open files only if it was handed an object that allows it.
  Then the check is on types and names, not on call graphs. cap-std does it for Rust and says
  itself that it is "not a sandbox for untrusted Rust code" [21].
- *Isolation at run time* (seccomp, containers): sound against everything static analysis
  misses, but it stops the program late, and per process, not per module.
- Related tools: Cargo Scan (source, uses rust-analyzer), Capslock (Go; reports unsafe and
  foreign code as capabilities of their own [22]), Cackle ("assume that circumvention is
  possible" [23]). Cargo Scan calls its automatic result sound, and leaves unsafe code to a
  human reader; the other two say that they can be got around.

## 1.4 Conditions for a sound "clear"

*Sound* here: "clear" is never wrong. The authors of the soundiness manifesto know no
realistic whole-program tool that is fully sound; the honest form is a sound core and a
**written list** of what is assumed [24].

What each step owes to the next:
1. *Inputs*: the same code as the build. Another feature, version, or `cfg` is another program.
2. *Names*: every item there is, or a mark on the module "something is missing here". Without
   the mark, all "not found" answers below are worthless.
3. *Signatures and impls*: complete, or a mark on the trait or type.
4. *Bodies*: every call leaves with a non-empty set of targets that contains the real one, or
   as "open". A call that is dropped silently is the worst fault of all, because nothing later
   can see it. So count: calls in the text = calls resolved + calls open.
5. *Hidden calls*: every drop, operator and conversion listed. An unknown type of a dropped
   value is an open call.
6. *Summaries*: a hole is kept, never closed by guess.
7. *Linking*: the set of `dyn` targets is taken when all packages are in. A new impl in our own
   code can add a target to a call deep in an outside package.
8. *Policy*: open = reached, until explained.

An unknown must become **larger** at: unresolved receiver (all methods of that name, visible
or not in this file), unknown macro (any item, any call), `dyn` (all impls), function pointer
(all functions taken as values), unknown type argument (all impls of the bound), foreign code
(anything, including calling back any function given to it).

Rust features that break the usual argument:
- `unsafe`: a made-up function pointer, `transmute`, memory writes. With `unsafe` anywhere the
  call graph is an assumption, not a proof. So: forbid it in changing code, trust it by name
  elsewhere. Same for `extern`, inline assembly, `no_mangle` and `link_section` (code that runs
  before `main`).
- **Code that runs during the build.** Procedural macros "have the same resources that the
  compiler has" and share the security concerns of build scripts [25]. A check of the
  *program* does not cover `build.rs`, macros, or a changed `Cargo.toml`; and it happens when
  compiling, before any run.
- Calls with no caller in the text: drops, panic hook, allocator, thread-locals, `Debug` in a
  panic message, executors that poll futures, a logger stored in a global.
- `impl Trait`: the caller sees a trait, the program runs the hidden type.

One practical point that papers rarely state: almost everything can panic, a panic can print a
backtrace, and that opens files. Followed honestly through the standard library, *everything*
reaches files. So the line must be drawn at the public functions of `std` (as Cargo Scan does,
by module [20]), with the inside of `std` trusted by a written list, not analysed.

## 1.5 The design I would choose

1. **Two worlds.** *Frozen*: std and the outside packages, analysed once for a lock file and
   configuration, kept as one interface file per package. *Live*: ploke's own packages.
2. **Interface file**: names, signatures, impl headers, macro definitions, and one summary per
   function (targets, holes, functions as values, `dyn` conversions, forbidden kinds reached,
   open calls with reasons). No bodies. All a live body needs, readable without the rest.
3. **Pipeline with hard gates.** Names of all packages, then signatures of all, then the impl
   table, *then* bodies. Each gate says "complete" or carries marks. Bodies in parallel.
4. **Types in bodies**: unification with a postponed list, as rustc. Not a set of special
   cases by syntax: these never close, since each new form needs its own rule.
5. **One small lowered form** in which every hidden call is explicit, produced once after types
   are known. The later steps know only that form.
6. **Call graph**: exact targets where types fix them, holes for generics, CHA first and RTA
   when CHA is too coarse for `dyn`, mention = use for function values. No points-to.
7. **Reachability** backwards from the forbidden set, over groups of mutually recursive
   functions. For the live part from scratch at every step: it is a linear walk. Incremental
   work goes into step 5 (which bodies must be typed again), where the time is.
8. **Updates**: one fingerprint for the signature and one for the body of each function. Body
   changed, signature equal: only this body. Names or impls changed: retype the live part.
   A frozen package is never touched.
9. **Three answers**: clear / reached, with the path / open, with the reason. Open calls are
   ranked by how many functions they hold up, and the top one is worked on next.
10. **A cheap rule beside it**: in changing code outside protected places no `unsafe`,
    `extern`, `build.rs`, new dependency or new macro package, and no direct mention of a
    forbidden name. Purely syntactic, and it closes most of what the graph cannot prove.
11. **Tested against rustc.** For the current version, which compiles, list rustc's collected
    functions and calls, and check that ours is a superset. It is *soundness testing* [5]: the
    known cheap substitute for a proof. The check itself still needs no rustc.
12. **A sandbox behind it**, since rule 10 and the trust list are assumptions.

An outsider's first question would be "why not read rustc's own result (MIR)?" It has 1 to 6
done and correct. The price is a compiler of a fixed version, its memory, and running macros
before the check. If that is refused, 11 becomes the most important item on this list.

# Part 2: compared with what we do

Written after reading the designs. **In short: the design is that of the textbooks nearly everywhere,
and the testing against rustc is better than in most published tools. What was found late are
two orders of work (signatures, build features) and one question about the question itself: we ask
"what does this function reach?" where the check needs only "does it step outside wrongly?"**

## 2.1 The table

*same*; *reason* = different with a good reason; *no reason* = different without one; *missing*.

| Point of part 1 | What we do | |
|---|---|---|
| 0 Inputs equal the build | Members are read with their own default features, the build turns on more | **no reason** (4) |
| 1, 2 Parse, names, macros | Fixpoint for each package, links between packages after it, marks for what is missing | same |
| 3 Signatures first | Yes for our packages and `std`; not yet for the other packages | **missing** (3) |
| 4 Impl table complete, or a mark | `All` or `AtLeast` with the cause | same |
| "None" only from complete layers | A third state, *withheld*: rustc knows this type, we do not. It decides nothing | same; the best answer to this trap that I know |
| 5 Types in a body | rustc's way: expected types inwards, open questions in a list, closures last | same, begun |
| E Hidden types of `impl Trait` | A question of its own | same |
| 6 Hidden calls | No lowered form; a list of *sites* from the tree, each kind named, an error if a part was not visited | reason: rustc's form needs all types first |
| Drops | Every type of which the body has a value, no scopes | reason: a forgotten scope rule would hide a door |
| 7 Summary with holes, frozen code | Steps, and pairs (own parameter, item of a trait); a file for each package | same |
| 7 The same for our own generics | One version for each set of types (proposal) | **no reason** (6) |
| 7 One form of summary | Three: rows `body`, `Facts` of the check, records of `std` | **no reason**, shrinking (7) |
| G Who is behind `dyn` | All impls first, later only types that become this `dyn` | same (CHA, then RTA) |
| Mention = use | Closures: maker charged **and** caller open. `dyn`, `Drop`: caller only | **no reason** (2) |
| No points-to | None | same |
| 9 Groups, backwards search | Tarjan's groups, one pass | same |
| 9 What is asked | What each function reaches, through all others | **missing**: the local form (1) |
| Updates: when to type again | "An edit stays in its body", but no key says when that holds | **missing** (5) |
| `std`: where to draw the line | 181 foreign names judged by hand, compiled code shows that the list of doors is whole | reason: better than my 1.4, which only trusts |
| Code that runs in the build, `unsafe`, `Cargo.toml` | B1 to B4, U1, R7: refused, protected or recorded once. Not built | same |
| Superset test against rustc | MIR, machine code, small programs that were run | same, stronger than 1.5 |

## 2.2 What to change, most important first

**1. Check only the step that leaves unprotected code.** *Missing.* If every unprotected function is
checked, a call from one to another needs no answer: the other one is checked too. A door can
only be reached by some *first step* from unprotected code to (a) a door, (b) an outside
function that reaches one, (c) a protected function that is not an entry point. So each
function is judged by its own steps. This is how effect systems check purity (memory), and
part 1 did not see it either. It stands in `design-bodies-independent.md` ("Calls between
editable functions need no walk"). It was not taken over, and I found no reason why.
- *An open call shrinks too:* `x.area()` with unknown `x` matters only if some function
  called `area` is (a), (b) or (c). The same for `*x`, `?`, `T::area()`: is there any bad impl of that item?
- *Cost now:* one open call spoils all functions above it: 32,236 of 34,849 pieces are "can't
  tell". How many have an open call *of their own* is not in the documents; `check-reach` has it.
- *Cost later:* types of our own code would have to be complete before anything is allowed, and
  each edit needs the whole graph. Locally, an edit needs its own bodies.
- *A hint of the size:* my text search finds 134,099 `.name(` in `crates/` without test folders.
  6,605 (5%) share a name with the list, 5,728 of them only with `get` and `join`, free functions there.
  Not counted: outside functions that *lead to* a door. Of those in packages 52% do if methods are joined
  by name, 2% without methods. **So types inside outside packages are worth more than the last ones in ours.**
- *Condition:* no piece may be missing, and all are checked. *Cheap:* yes, a second verdict from the
  same `Facts`. The present one stays for "show the way".

**2. Charge the one who makes a value, not also the one who runs it.** *No reason.* A closure, a
function pointer, a `dyn` or a value with a `Drop` was made somewhere. If making counts as using,
as in rustc's collector, then the call through a pointer needs no answer. `design-call-graph.md`
plans it so. `check-reach` charges the maker of a closure or function value and leaves the caller open
as well; for `dyn` and `Drop` it has only the caller. The design for `std` keeps the caller open too.
- *The reason given* (`design-runs-independent.md`, way C): the wrong function gets the blame. That
  matters for a message, not for refusing a child: if unprotected code made it, the child is refused.
- *Cost now:* up to 101 of 1,457 functions of `std` stay open for this. *Later:* "everything that
  logs runs every logger", one bad `dyn Error` spoils each `io::Error`, and sets of all that became a `dyn` have to be kept.
- *Condition, for the owner:* protected code that hands out such a value has opened a door with it.
  Each such place must be named like an entry point. `unsafe` stays refused.
- *Cheap* now; not after those sets are built.

**3. Signatures of all packages before types in bodies.** *Missing, planned as step 1.* 57% of the
method calls wait for it. Cheap: the form exists for `std`. Until then, numbers about types in bodies say little.

**4. Read what is built.** *No reason.* 185 functions, 723 methods and 811 impls are compiled and not
in the graph; two of four test programs were "clear" wrongly. It is a gap now, which costs 644
pieces, and it changes signatures, so it comes *before* 3 is measured. Cheap; waits for the owner (question 26).

**5. A key for "type this body again".** *Missing.* Types of all bodies are estimated at 24 to 50 s of one
core, one body at 2 ms. The independent design had it: a fingerprint of the signatures and impls
that a package shows; the same key, the same types. Even one for each package is enough at first.
Cheap while no types are stored, and it belongs into the package files of 3.

**6. Do not build versions for each caller yet.** `design-parameters-by-caller.md` compares six ways, but
not the holes that the outside code gets. Holes give each caller its own answer too, with 2,937
summaries in place of 8,381 versions for `ploke`. And after 1, `T::area()` asks only for bad impls. It aims at
641 of 3,734 functions; measure what 1 leaves of them. Nothing is built, so nothing is lost.

**7. One form for "what a function does".** The step from text to tree is under way. Then let `Facts`
and the records share one `Step`. Now it costs doubts that are judged twice (repairs 1 and 2 in the
gap list); later two formats and two walkers.

## 2.3 Leave alone

- One body at a time, only from signatures, in parallel. Unification in rustc's order.
- `Answer`, gaps with a cause, *withheld*, "nothing in silence". These are the invariants of 1.4.
- No points-to analysis, no following of values, no control flow for drops.
- Steps and not bodies for outside code; a file named by the hash of its inputs, made by the parent.
- Groups for cycles. Panic and allocator as edges that a program has once (683 to 40 functions of `std`).
- Derives as text that equals rustc's, recorded answers for procedural macros, and all the judges.

## 2.4 Expensive to turn back in some weeks

1. **What "clear" means.** Lists, reports, test programs and the owner's reading grow around it. Settle 1 and 2 first.
2. **The form of the package files**, once `std` and 500 packages are written and judged in it.
3. Sets for `dyn` and versions for each caller, if built. Types stored without a key (5).

Cheap to turn back: IDs in bodies (private, 1.1 s and 114 MB), how a body is typed, `check-reach` itself.

## 2.5 Least sure

- How many outside functions still lead to a door once their bodies have types. Findings 1 and 2 gain
  much if it is near the 2%, little if near the 52%. **Cheapest test:** the machine code that `--binary` reads
  has the true answer for the outside functions in `ploke`. Take the names of the bad ones, and count
  the calls of ours with these names. No new analysis is needed.
- I built and ran nothing, and read code only in `xtask/src/reach` and parts of the type step. Findings 1
  and 2 are arguments. They have to pass the test programs before anybody relies on them.

# Sources

All opened on 2026-12-30. Free to read.

1. rustc dev guide, [HIR type checking](https://rustc-dev-guide.rust-lang.org/hir-typeck/summary.html)
2. Krishnamurthi (Brown), PLAI 2nd edition as web pages, [chapter 15, Types](http://cs.brown.edu/courses/cs173/2012/book/types.html); chapter 6 introduces environments
3. rustc dev guide, [Libraries and metadata](https://rustc-dev-guide.rust-lang.org/backend/libs-and-metadata.html)
4. rustc dev guide, [Macro expansion](https://rustc-dev-guide.rust-lang.org/macro-expansion.html)
5. Møller and Schwartzbach, [Static Program Analysis](https://cs.au.dk/~amoeller/spa/) (2026): 3.3 unification, 8.3 and 8.4 contexts and summaries, 10.2 cubic algorithm, 10.5 CHA/RTA/VTA, 12.3 soundness and soundness testing
6. rustc dev guide, [Trait resolution](https://rustc-dev-guide.rust-lang.org/traits/resolution.html) and [Type inference](https://rustc-dev-guide.rust-lang.org/type-inference.html)
7. Dunfield and Krishnaswami, [Bidirectional Typing](https://arxiv.org/abs/1908.05839) (abstract only)
8. rustc dev guide, [Opaque types](https://rustc-dev-guide.rust-lang.org/opaque-types-impl-trait-inference.html)
9. Rust reference, [Method calls](https://doc.rust-lang.org/reference/expressions/method-call-expr.html)
10. Wikipedia, [Datalog](https://en.wikipedia.org/wiki/Datalog), section on negation
11. Wikipedia, [Attribute grammar](https://en.wikipedia.org/wiki/Attribute_grammar); the general law is from memory
12. rust-analyzer blog, [Durable incrementality](https://rust-analyzer.github.io/blog/2023/07/24/durable-incrementality.html)
13. rustc dev guide, [Incremental compilation in detail](https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation-in-detail.html)
14. rust-analyzer, [Architecture](https://rust-analyzer.github.io/book/contributing/architecture.html)
15. rust-analyzer blog, [Three architectures for a responsive IDE](https://rust-analyzer.github.io/blog/2020/07/20/three-architectures-for-responsive-ide.html)
16. Tip and Palsberg (IBM and Purdue), [Scalable propagation-based call graph construction](https://se421-fall2018.github.io/resources/readings/oopsla00.pdf) (2000; Java programs)
17. [Rceus, pointer analysis for Rust](https://drops.dagstuhl.de/storage/00lipics/lipics-vol372-ecoop2026/html/LIPIcs.ECOOP.2026.1/LIPIcs.ECOOP.2026.1.html) (ECOOP 2026), table 2
18. Reps, Horwitz, Sagiv, [Precise interprocedural dataflow analysis via graph reachability](https://research.cs.wisc.edu/wpis/papers/popl95.pdf) (1995; opening only)
19. rustc, [the collector's own documentation](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_monomorphize/collector/index.html)
20. Zoghbi and others, [Auditing Rust Crates Effectively](https://arxiv.org/html/2602.06466) (Cargo Scan, 2026)
21. [cap-std](https://github.com/bytecodealliance/cap-std)
22. Capslock, [caveats](https://github.com/google/capslock/blob/main/docs/caveats.md)
23. [Cackle](https://github.com/cackle-rs/cackle)
24. [In defense of soundiness](http://soundiness.org/) (2015)
25. Rust reference, [Procedural macros](https://doc.rust-lang.org/reference/procedural-macros.html)

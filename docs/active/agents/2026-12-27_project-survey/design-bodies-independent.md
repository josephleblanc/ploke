# Design: reading the code inside functions

2026-12-30, branch `wren/m-body-design`. An independent proposal: the other design, its review and its branches were not read. `protection-gaps.md`, which I did read, quotes a few of its counts. Nothing is built. Measured on a build machine with 4 cores.

## The idea

1. **One small tree for each body, then types, then facts.** The tree is made while the file is parsed. Types are worked out for one body at a time and dropped. Only facts are stored: what this body calls, names, makes and hands over, each with its place.
2. **Whoever hands over a piece of code answers for it, not whoever runs it.** `run(Lamp)` with `T: Shape` hands over `impl Shape for Lamp`. So does turning a `Lamp` into `dyn Shape`, writing a closure, or naming a function as a value. Inside `run`, `t.go()` only says "runs what the caller gave". One rule covers generic calls, `dyn`, closures and function pointers, and no list of all impls is needed.
3. **A gap has a limit.** An unknown `x.spawn()` is still one of the methods called `spawn`; an unknown `T: Shape` is one of the impls of `Shape`. Types make an answer exact. Where they fail, the answer gets wider, not shorter.

Rule 2 is how rustc finds what goes into a program (`rustc_monomorphize/collector.rs`: `visit_rvalue` takes every method of a table when a value becomes `dyn`, and every function that becomes a pointer), but without a copy of each function for each type. rustc also keeps the generic form of this list with each function (`mentioned_items.rs`: functions, closures, drops, steps to `dyn`). The facts here are close to it.

**Why it misses nothing.** Generic code can run our code only through an impl, a closure or a function that it was given, and somebody wrote that down. Dropping needs no bound, so it is tied to making: `Door { .. }` counts for `Drop for Door`. The exceptions are `unsafe` code that makes values from bytes, and `std` choosing special impls by itself; both are listed under "What stays unknowable".

## Stages

| Stage | Where | Keeps | Dropped |
|---|---|---|---|
| 1. Lower | In the visitor, for each file, in parallel, while the `syn` tree is there | `Body`: nodes of 16 bytes, names, places counted from the start of the item. Macro calls that need a definition are holes | `syn` tree, as now |
| 2. Names | After modules, imports and macros are known | Holes filled with the expansion; blocks with items get a scope; each path has its item, local variable, or cause | Tokens of the holes |
| 3. Types | For each body alone, in parallel; reads signatures and impls only | Type of each expression, chosen methods, silent steps (`&`, `*`, to `dyn`) | At the end of each body, on its thread |
| 4. Facts | One walk over the typed body | `Facts` | `Body`, when its crate is stored |
| 5. Store | With the crate's other rows | One row for each body, one for each item that a crate uses | - |
| 6. Graph | On the first question about reach | Lists of numbers in memory | When a crate is stored again |

Stage 3 needs no other body: an `impl Trait` result is known by its bounds, as in rustc and rust-analyzer. That keeps it parallel, and an edit inside one body never changes the facts of another. The exception is an impl written inside a body; it counts as a signature.

Files of edition 2015 use `syn` 1. Their bodies are read again by `syn` 2 with the new keywords escaped, so there is one lowering and not two.

## Data

```rust
pub enum BodyOwnerId { Function(FunctionNodeId), Method(MethodNodeId), Const(..), Static(..), Local(LocalItemId) }

pub struct Body { owner: BodyOwnerId, nodes: Box<[Node]>, holes: Box<[Hole]>, scopes: Box<[Scope]> }
pub struct ExprId(u32);              // private; a place in one `Body`, made by lowering only
pub struct MethodCallId(ExprId);     // only from `body.method_call(expr)`, which looks at the node

struct Typed { types: Box<[TyId]>, chosen: Map<ExprId, Lookup>, steps: Map<ExprId, Vec<Adjust>>, gaps: Vec<Gap> }

pub enum Fact {
    Calls    { at: Place, target: CallTarget, why: Why },     // Why: Written, Question, For, Await, Operator, Deref, Format
    Names    { at: Place, item: ValueTarget },                // a function as a value, a const, a static
    Makes    { at: Place, item: ConstructorTarget },          // counts for its `Drop`
    HandsOver{ at: Place, given: ImplTarget, to: Receiver },  // to a bound, or into a `dyn`
    RunsGiven{ at: Place, of: GivenBy },                      // `t.go()`, `f()`: decided by who hands over
    Gap(Gap),
}
pub struct Gap { at: Place, cause: Cause, limit: Limit }
pub enum Limit { MethodsNamed(Name), ImplsOf(TraitTarget), Anything }
pub enum State { Complete, WithGaps(NonEmpty<Gap>) }          // of a body; a body without a row is an error
```

`Lookup`, `Adjust` and `Doubt` are those of `resolve/impls`. Targets are typed: one of ours, one of a stored package, or a path outside.

## The June principle

| | |
|---|---|
| Followed | Three separate worlds: items, types, expressions. An `ExprId` cannot become an item ID. It is made only by lowering, and `MethodCallId` only from a node that is a method call. The ends of each fact are typed. What is not proven is a `Gap`, not a missing row |
| Changed: owners | June had functions and methods. Consts, statics, array lengths and items inside of bodies run code too |
| Changed: kinds of calls | A macro call is a hole, not a call. "Dynamic" is no kind of syntax: `f()` is a call, and that `f` was handed in is a fact. Calls that nobody writes point to the expression that causes them, with `Why` |
| Changed: the main thing | June stored calls. Here a call is one kind of fact, since handing over and making matter as much |
| **Not followed: `CallId(Uuid)`** | No expression or call gets an ID of its own in the database |

**Why no ID in the database.** A hash with the place changes when a line above changes, and one with a counter when a call is added above. So such an ID says nothing about "the same call" over time, and history would fill with calls that only moved. It would also cost a row for each. A call is named as (body, number of the fact) and is valid for that version of the row, which Cozo's history keeps. Comparing calls over time is a comparison of two versions of one body. If notes on single calls are wanted one day, this has to be looked at again.

**What went wrong after June:** without a tree, each shape of code (`self.a.b()`, `Foo::new().x()`) needed its own case. Here the type of any expression comes from the types of its parts.

## How each point passes through

| Point | How | Gap |
|---|---|---|
| `x.name()` | Types from the outside in and back, as `FnCtxt::check_argument_types` (closures last) and `method/probe.rs` (`pick_core`); the lookup is `Impls::method` | Type of `x` open: `MethodsNamed` |
| Closures | Part of the body that writes them; its facts say "inside closure n" | - |
| Function values, `f()` | `Names` where it is written, `RunsGiven` where it runs | None needed |
| `dyn` | `HandsOver` where the value becomes `dyn`, with supertraits and default methods | A side of such a place open: `ImplsOf`, or `Anything` if the trait is open too |
| Generic calls | `HandsOver` for each bound that a real type meets, with what that impl needs in turn | `T` open: `ImplsOf` |
| Code outside that calls ours: `vec.sort()`, `to_string()` | The same: the bound `Ord` hands over our `cmp` | The same |
| `Drop` | `Makes`. "May be dropped here" is worked out for display, from the types of variables | `unsafe` |
| `?`, `for`, `.await`, operators, `Deref` | Kept as nodes; stage 4 adds the call from the type | `ImplsOf(From)` and so on |
| Macros | 30,366 of 32,830 calls in ploke are the language's own and have a node; the rest use the expander that exists | Not expanded: `Anything` |
| Items and `use` in blocks | A scope for each block, as `block_def_map`. 72 functions, 16 impls, 537 `use` in ploke | - |
| Files shared by targets | Lowered once. Names and types for each target, stored once with the targets if equal. Code of a library is worked out again for its tests only if a test impl has a name that it asked for | - |
| Dependencies | Signatures as now. Bodies on demand, once for each version and set of features | Not read: `Anything` |

## Questions

- **What does this use:** one row. **Who uses this:** one row for each crate that does. The answer tells calls from "handed over here" and from "can run it through `Shape`".
- **What can be reached:** a walk over the lists in memory. For a program it is complete. For one function, `RunsGiven` is shown as "whatever the caller gives", and all impls only if asked.
- **The deny list.** For each item outside the editable code, ploke keeps which low-level functions it can reach without passing a listed door. A body is refused if one of its facts names such an item, or if a gap could be one. Calls between editable functions need no walk, since each of these is checked itself. So an edit costs its own bodies only. The path from `main` is worked out for the message.
- A door that returns a value hands out what the value can do. `spawn` on a `Command` that a door returned is still refused, because `spawn` is named. Writing to a `dyn Write` that a door returned is not: the door answers for it.
- A refused gap can mostly be closed by whoever wrote the code, by writing down a type.

**Names alone are not enough**, measured with `tools/body_probe.rs`. 20 functions of `std` that start programs or change files, spread over 866 packages:

| | Functions of dependencies that reach one | Own functions that name one, of 20,493 |
|---|---|---|
| Methods left out: too few | 35,609 of 261,855 | 3,107 |
| Methods by name: too many | 192,530 | **15,347 (75%)** |

Paths were compared by their last two names, so both are rough. Types are needed for dependencies as well.

## Alternatives that lose

| | Why it is tempting | Why it loses |
|---|---|---|
| **A. Names only** | No types, a second for everything | The table above. And "who uses `Lamp::new`" stays a guess |
| **B. rustc's way: MIR, then a copy of each function for each type** | Exact, also where things are dropped | Needs all of stage 3 first, then control flow, moves and layouts. rust-analyzer's MIR fails for 15% of the bodies of `tokio` and 28% of `syn` (run without build scripts and procedural macros), and refuses `.await` (`mir/lower.rs`). What it adds, the exact place of a drop, no question here needs |
| **C. The caller answers: `t.go()` leads to all impls** | No `HandsOver`, simpler facts | Whatever calls `clone`, `fmt` or `next` on a `T` reaches every impl. Good as the wide answer for one function, useless for the check |
| **D. Nothing stored, read the text when asked** (rust-analyzer finds uses this way; from memory) | No rows, never out of date | Each check would do all bodies again, and there is no history |
| **E. A row for each call, reach in CozoScript** | Every query in one language | About 500,000 facts, twice, since ploke has no index of Cozo: about 150 MB beside a database of 215 MB. Walks in Datalog build large sets |

**Taken from the others:** rustc's order of work in `typeck_with_inspect`, and its silent steps (`ty/adjustment.rs`), which `thir/cx/expr.rs` (`apply_adjustment`, `overloaded_place`) turns into calls: that is stage 4. From rust-analyzer the flat tree with places kept apart (`expr_store`), but filled with holes, since ploke lowers before macros are known. **Not taken:** lifetimes, borrow checking, good error messages, and salsa: rust-analyzer needs 33 s and 6.7 GB for ploke with its dependencies before it looks at the first body.

## Stored, and cost

| Table | Rows for ploke | Size |
|---|---|---|
| `body_facts { owner, targets => text_key, signature_key, state, facts }` | about 25,000 | about 13 MB |
| `item_used { item, crate => owners }` | about 40,000 | about 8 MB |

That is 10% more rows and memory. It rests on counts from the probe (152,000 method calls, 86,000 path calls, 13,000 struct literals; 41,296 pairs of crate and name, names of variables included) and 150 bytes for a Cozo row; the 150,000 facts for handing over are a guess. The facts of a body are one value, like the lists in `crate_ids`; CozoScript cannot look inside, so tools ask through Rust.

| Work | Time | Rests on |
|---|---|---|
| Stage 1, ploke | 0.7 s of CPU, 0.2 s with four threads; 1.09 million nodes, 17 MB and 4 MB of names | Probe. `syn` takes 1.7 s of CPU for the same files |
| Stage 3, ploke, all bodies | **24 to 50 s of CPU, 6 to 13 s with four threads** | 920,000 expressions at 26 to 54 us |
| Stage 3 after an edit in one body | about 2 ms | 45 expressions on average |
| Bodies of all 866 packages, once | 3 to 6 minutes of CPU | 7.5 million nodes. On demand it is less |

The 26 to 54 us are what the best tools need, not a measurement of ploke: rust-analyzer 26 (`petgraph`), 30 (`syn`), 54 (`tokio`), and 64 for the small `rayon`, where starting up weighs more; rustc 35 (`type_check_crate` of `syn_parser`, with checks that ploke leaves out). So the first index would take about twice as long as the 9 s of today. Hence stage 3 runs after the index is usable, and after an edit only for bodies whose text changed or whose signatures did (`signature_key`: first for a whole crate, finer if measured to matter). Facts with an old key do not count, so nothing out of date passes the check. Asking `Impls::method` for each of 152,000 calls at 40 us would alone be 6 s, so answers are kept by type, name and scope.

**`std`.** Types end quickly without its signatures (`Vec`, `Option`, `Iterator`). `syn` 2 cannot read 121 of its 1,096 files, `Iterator` and `Deref` among them, because of new syntax such as `const trait`. Blanking five such forms before parsing leaves 4 files. So `std` can be read as a package, for each toolchain once; `rust-src` has to be installed, or its result shipped with ploke. `std_items.rs` then only holds what the source does not say.

## Steps, each judged by rustc

The judge is tried on a small program with rustc 1.101: `--emit=mir -Zmir-opt-level=0 -Zmir-include-spans=yes` gives each call, drop and step to `dyn` with its place, and `-Zprint-mono-items=lazy` every function in the program.

1. **Lower.** Every call in MIR has a node or a hole at its place. No body lost in the 13 packages.
2. **Names in bodies.** Targets of path calls equal MIR's: wrong = 0. "Who uses this" works for functions and types from here on.
3. **`std` signatures and types.** Chosen methods equal MIR's: wrong = 0, gaps counted by cause. **Stop here and decide:** with gaps in more than 5% of the method calls, or more than 60 us for an expression, full types are the wrong way for ploke. Then editable code has to write down the types that the check needs, and "who uses this" shows the rest as gaps.
4. **Calls nobody writes, handing over, making.** Every call and step to `dyn` in MIR has a fact, every drop a `Makes` or a type from outside.
5. **Store and ask.** For each program: all functions of rustc's list are in what ploke reaches from `main`. This finds errors in rule 2 as a whole.
6. **Dependencies and the deny list.** Planted ways around it (alias, macro, trait, closure, `dyn`, `Drop`, `Deref`, function pointer, re-export) are all refused. The low-level functions in rustc's list are all found.
7. **Edits.** After each of many edits, the stored facts equal those of a fresh index.

## What stays unknowable

- What foreign code, assembly and started programs do; what `unsafe` code does to memory. A body with one of them is marked, and refused in editable code.
- Code from procedural macros that are not run, and other builds (`cfg`, features, targets) than the one that was read.
- `std` picks special impls by private traits. It is one list for each toolchain, checked by step 5.
- Values: which path a door gets, whether a branch is ever taken, whether a loop ends. Code that never runs counts as if it did.
- That ploke's types equal rustc's: only as far as step 3 to 5 have compared.

## For the owner

1. Is a second number for "complete" right: usable after 9 s, calls complete some seconds later?
2. May `rust-src` be required, or should the read `std` be shipped with ploke?
3. Items inside of bodies need IDs (`LocalItemId`, from the body and the path in it). No ID of today changes.

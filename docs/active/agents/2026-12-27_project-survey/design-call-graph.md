# Design: a call graph

Proposal for task 10 in [RUN-2026-12-28.md](RUN-2026-12-28.md), 2026-12-28. Nothing here is built. It starts from scratch, as the owner asked; the earlier work (PR 74, `9f09e8d32`, `6114c8bd1`) gives one decision that still holds and a good list
of call shapes for tests.

## Two questions that need different answers

- **Navigation:** "what does this function call?" A wrong entry misleads. Leaving one out is a gap, and must be visible.
- **Protection:** "can this code reach a function that starts a process?" Leaving one out is the dangerous mistake. One too many only makes the rule stricter.

One list of edges cannot serve both. So the result of looking at a call has to say which of these it is, in its type:

```rust
enum Callee {
    /// Exactly this function, method or constructor.
    One(CallableId),
    /// One of these. The list is complete: nothing outside it can be meant.
    OneOf(Vec<CallableId>),
    /// An item of another crate, named by its path.
    Outside(ExternalPath),
    /// Not known, with the cause. For protection this counts as "can reach anything".
    Unknown(CallCause),
}
```

Navigation shows `One`, and `OneOf` marked as such. Protection follows all of them, and stops with "not proved" at `Unknown`. There is no edge that was guessed, as decided in June.

## Where the difficulty is

A rough count by text search, in the bodies and tests of ploke's own `src/` folders, and in 12 pinned crates:

| Shape | ploke | 12 crates | What it takes |
|---|---|---|---|
| `x.method()` | 118,211 (60%) | 39,901 (55%) | The type of `x`, then rustc's method lookup |
| of these, `self.method()` | 2,672 | 2,628 | The type is known from the impl |
| `Name(..)`, a constructor or variant | 30,288 | 14,957 | Name lookup, which exists |
| `f()`, `m::f()` | 28,072 | 10,898 | Name lookup, which exists |
| `Type::f()` | 19,553 | 7,386 | Name lookup, then the impls of the type |
| `..?` | 7,815 | 2,133 | Calls `From::from` |
| `m!(..)` | 25,722 | 9,579 | Expansion |

So about 40% of the written calls need only what exists now. The other 60% need the types of expressions. That is a small type checker, and the largest part of this work.

There are also calls that nobody writes: `Drop` at the end of a scope, `Deref` on the way to a method, operators, `for` (which calls `into_iter` and `next`), `.await`, and `Display` inside `format!`. Navigation can do without them. Protection cannot.

## Design

1. **Record calls while a file is parsed**, in parallel as now, for functions, methods, consts and statics. A call is not an item, so it has its own ID type, `CallId`, made from its function and its number in the body, and not from its position in the file. rustc numbers expressions
   in a body the same way. The number changes when a call is added above it, so nothing outside the graph should keep a `CallId`.
2. **A closure or a function inside a body belongs to the function around it.** Its calls count as calls of that function. This can only add edges. Items in bodies have no nodes (ADR-024), and this does not change that.
3. **Resolve after the module trees are built**, as types are now, with the same lookup and the same list of causes (`explain`). Order of work: paths and constructors; `Type::f` and `self.method()`; then expressions with types.
4. **Types of expressions, one body at a time.** Parameters, `let` with a type, constructors, fields, and the return types of calls that are already resolved give most of them. Bodies do not depend on each other in Rust, because signatures are written
   out, so this runs in parallel too. What it cannot type is `Unknown`, with a cause.
5. **When the type is not known**, a method call can still become `OneOf`: all methods of that name in the workspace, if the name cannot come from outside. Knowing that needs the method names of the dependencies, which is question 1.
6. **Trait calls.** For `T: Shape` or `dyn Shape`, `One` is the trait's method, and the impls are a second step, `OneOf`. A public trait can have impls elsewhere, so the list is complete only inside a closed workspace.

## Effects

Protection asks about effects more than about functions. In ploke's `src/` folders, test code included, the text has about 90 uses of `Command::new`, 1,300 calls that change files through `fs`, 17 `libc` calls and 56 uses of `unsafe`. The set of ways out is short: processes, files, network, `unsafe`, `extern` blocks (not
visited yet, F90), and inline assembly. Each is an `Outside` path on a list that the owner controls. "This function can reach `std::process`" is then a query, and the calls on the way are its explanation. An external function that is on no list is
unknown, not harmless.

The target written in June (`6114c8bd1:docs/workflow/evalnomicon/drafts/formal/detached-process-callgraph-proof-target.md`) says that every process ends with the runtime that started it. The call graph can show where processes are started and from where that is reached. It cannot show that they are
waited for. That needs a check of the code at those places, or a wrapper type through which every process must be started, which is simpler.

## How to know that it is right

As for items: rustc is the judge, from saved lists. rustc can print the MIR of a crate. Tried on a small file: every call is there with its path, also those that nobody writes (`Deref`, `Drop`, `for`, `?`), and calls through a function pointer show as such. `-Ztrim-diagnostic-paths=no`
keeps the paths whole. The impls are named by their position, so matching them to ploke's needs the spans. For the pinned crates, save for each function the set of its callees. Then report:

- **Wrong:** `One`, and rustc has another. Must be zero.
- **Incomplete:** `OneOf` without the one that rustc has. Must be zero.
- **Unknown**, by cause. This is the number that should fall.

The test cases of PR 74 cover axum, chrono, memchr and generic-array, with a list of shapes, and can be used as questions. Their answers should come from rustc.

## Questions for the owner

1. **May ploke read the signatures of dependencies** from the source that Cargo has downloaded? Without them, `x.push()` on a `Vec` field stays `Unknown`. This is the same question as in the [macro design](design-macro-expansion.md), and matters more here.
2. **Is "not proved" acceptable as the usual answer at first?** With 60% of calls depending on types, most functions will reach an `Unknown` until step 4 is far along.
3. **Should processes be started through one wrapper type**, so that protection can ask "who calls the wrapper" instead of proving the rest?
4. **Order.** Recommended: macros first, since calls inside `m!(..)` are otherwise missing, then steps 1 to 3 here, then a review of the numbers before starting on types.

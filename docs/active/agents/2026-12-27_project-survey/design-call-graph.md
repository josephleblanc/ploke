# Design: a call graph

Proposal for task 10 in [RUN-2026-12-28.md](RUN-2026-12-28.md), 2026-12-28. Nothing here is built. It starts from scratch, as the owner asked; the earlier work (PR 74, `9f09e8d32`, `6114c8bd1`) gives one decision that still holds and a good list
of call shapes for tests.

> **State on 2026-12-30 (branch `wren/m-calls`).** Steps 1 to 3 are built for everything that follows from names, behind the feature `body_uses`, which is off. Method calls and other names that need types are listed as such. Where the text
> below differs from this box, the box is right.
>
> - **Earlier attempts.** One is left as a branch, `feature/call-site-tracking-clean-20260802` (`9f09e8d32`; PR 74). Two decisions of it hold: a call is not a node, and one without a proven target gets a row with a status and no edge. It had its own
>   resolver for paths (`resolve/call_resolution.rs`), and it recorded only calls. Here the lookup is the one that imports and types use, and values, literals and patterns are recorded too.
> - **No `CallId`.** The key is the owner, the target and the kind. The places are a list in that row, in bytes from the start of the owner, docs included, so they also find the text.
>   Edits outside the item change nothing. IDs of existing nodes did not change.
> - **Names in code** (`parser/visitor/bodies.rs`, `resolve/type_resolution_v2/bodies.rs`), as the ribs of rustc: `let` holds from the next statement to the end of the block, parameters of closures and names of patterns in their arm or body. Items and `use` in a
>   block hold in the whole block, also above their line. An item in code does not see the locals around it. A name alone in a pattern is a constant or unit struct if there is one, and otherwise a new local name. Assumption: a name in lower case in a pattern
>   is always a local name, so a constant in lower case gets no row there. A name that is surely local has no row, unless it is called: then what runs is not known, and it is a gap with the cause "a value".
> - **`Lamp::new`** is the item `new` of the impls of `Lamp` without a trait, if there is just one. With several (`Lamp<u8>`, `Lamp<u16>`) the cause is "several", and with none "of a trait". `Self::x` in the impl of a trait also finds the item of that impl.
> - **Not read:** arguments of macro calls in code (a gap for each call), code of built-in derives, types in code, modules inside functions. Items inside functions have no nodes, so names that lead to them have the cause "in the body".
>   Code of items that a macro made is read, but it is in no file, so the comparison with rustc only counts its links.
> - **Stored:** `body_link {owner_id, target_id, kind => owner_kind, target_kind, places}` and `body_gap {owner_id => owner_kind, methods, macros, others}`. `body_gap` has each name once: methods called as `x.glow()`, macros that are not expanded, and the rest with the cause in front. Paths are written as `a::b`. "Who may call a method named `glow`" is `*body_gap{owner_id, methods @ 'NOW'}, is_in('glow', methods)`. Not stored: where a name without a link stands, and how often. If the builds of a package differ, a name can have several links, and it is a gap
>   only if no build has a link.
> - **Out of the package:** `body_outside` has, for each owner, the names that lead to other packages and to the standard library, with their full paths, the kind (call, value, literal, pattern) and the places. Imports and aliases are followed: `use std::process::Command as C; C::new(..)` is `std::process::Command::new`.
>   Names of the prelude are `std::prelude::v1::..`. `exported_member` has the `pub` items of the types and traits that others can name, with those that an alias leads to. Both follow from one
>   package alone. The pass that links packages (`replace_crate/link/code.rs`) makes `body_outside_link`, with the columns of `body_link`, and `body_outside_gap`, a list of cause and path for each owner. It runs again if either package changes. It is the same pass and
>   the same lookup as for imports and types. A name that a macro in the module may define gets no link, even if a glob import has it. Paths that lead only to the standard library have no row in `body_outside_gap`, since it is never stored.
> - **Queries** (`ploke-db/src/code_uses.rs`, no tool uses them): `users_of(item)` gives whose code names it, in all packages, each with its kind and places, and apart from that who may: the name fits, and what it leads to is not known. `uses_of(owner)` gives what its code names, and each
>   name without a link with the cause. `users_of_path(["std", "process"])` gives whose code names something outside, or anything below that path. Asking about an item of another kind is an error. In ploke `users_of` takes about 0.21 s (up to 0.4 s with 685 possible users), since a target is found by reading the whole table (71 ms of it for `body_link`), and `uses_of` 7 ms. A table that starts with the target would make it fast,
>   for about 5% more rows; worth it when a tool asks.
> - **Saved databases:** one made with the feature is refused without it, and the other way round, since the number of its data format is negative. Before that, it opened, and then storing a crate failed each time. All other rows and IDs are the same with and
>   without the feature; the test `the_data_format_is_known` compares them.
> - **The judge** is not MIR but two other outputs: `-Zunpretty=hir-tree` has what names decide, `-Zunpretty=thir-tree` what types decide (`Lamp::new`, and the method of every `x.glow()`, which the next step can use). Both have the place in the text, so each
>   name is compared by itself. Saved in `tests/rustc_bodies/`; run `cargo run -p xtask --features body_uses -- compare-rustc --bodies`.
> - **Against rustc**, 12 packages: 4,782 links are the same and none is wrong. 1,116 links in code that a macro made and 665 at places where rustc prints nothing (at the first count of 668: 585 in tests, 44 patterns such as `Self::Off`, 39 behind a `cfg` that is off) are **not checked**. Of the names
>   that rustc leads to the package and that have no link, 3,736 are method calls and 104 others need types. Each place is also compared with the text there: 71,174 names, none misplaced. rustix has few links because its `backend` is chosen by a build script that has not run.
> - **Links between packages against rustc**, once, with throwaway code, for 14 members of ploke with their tests (not `ploke-tui`, whose output does not fit in 8 GB, nor `ploke-eval` and the egui crates): 2,570 of the 6,770 linked places lie there, and all lead to the item that rustc has. For 2,499 the path or place is the same, 65 lead to
>   items that a macro made, for which rustc gives the place in the macro, and 6 were compared by hand. The other 4,200 are not checked. Without a link are 1,811 names, all but 4 method calls (those 4 stand in macro calls), 29 behind a feature that ploke does not turn on, and 4 of traits. Of the links inside these members
>   14,390 are the same, and the 2,748 that the comparison printed were sorted by kind: `Self`, two names for one test crate, items made by macros, and code that `#[tokio::test]` puts at the same place. None is wrong.
> - **Cost** on ploke's own workspace, release build, 20 runs each in turn: 9.05 to 10.02 s (medians), 10.7% more; rows 1,276,241 to 1,388,209, 8.8% more (57,406 links, 20,200 rows of gaps, 13,278 of names that lead out, 8,073 links and 5,733 rows of gaps between packages, 7,278 exported members); 300.1 to 333.4 MB, 11.1% more. So time and size
>   are slightly above the limit of 10%. The feature is still off; whether to turn it on is for the owner.
> - **What is known of the calls**, the measure for protection (`cargo run -p xtask --features body_uses -- count-calls .`, ploke with its tests, 2026-12-30). A call that is not known counts as one that may reach anything.
>
>   | 221,626 written calls | | |
>   |---|---|---|
>   | exactly one | 41,702 | 18.8% |
>   | one of a complete list | 71 | 0.0% |
>   | outside, with the full path | 35,191 | 15.9%: 27,057 standard library, 8,134 other packages |
>   | unknown: `x.name()` | 138,458 | 62.5% |
>   | unknown: item of a trait | 3,054 | 1.4% |
>   | unknown: a value is called | 1,481 | 0.7% |
>   | unknown: may come from a glob import | 1,104 | 0.5% |
>   | unknown: others | 565 | 0.3%: item in a body 228, built-in type 167, behind a feature 66, needs types 40, alias or `Self` of a foreign type 38, macro 25, inside an item 1 |
>
>   Besides, 718 places name a function of ours without calling it (`run(glow)`): they have the kind `Value`, so they are told apart from calls. 36,334 macro calls in code are not expanded, and calls in their arguments are not in the count.
> - **What a deny list still lacks** in these records:
>   - `x.name()` without the type of `x`, also when the method lies outside (`Command::spawn`). Lane `traits` answers this.
>   - Calls inside macro calls, which are only listed by the name of the macro.
>   - Calls that nobody writes: `Drop`, `Deref`, operators, `?`, `for`, `.await`.
>   - Code outside that calls ours back: `vec.sort()` runs `Lamp::cmp`, `lamp.to_string()` our `fmt`, and closures are handed over. `Outside` does not mean that nothing of ours runs.
>   - What a value holds when it is called. A function that is named and not called has to count as reachable from there.
>   - What a dependency does itself: `Outside` is a path, and what lies behind it is not read. A list has to name wrappers too (`tokio::process`, `duct`).
>   - One name for each function: `std::fs::write` has one, but `std::prelude::v1::drop` is `std::mem::drop`, `core::` and `std::` are the same, and packages re-export. The path is the one that the code and its imports have.
>   - A path such as `Command::new` with a foreign type can also mean an item of a trait of ours (24 places have a name for which that is possible).
>   - `unsafe`, inline assembly and `extern` blocks are not in these records.
>   - Targets, features and `cfg` that are not read.
> - **Forms that were measured** before `pace` (rows and MB more than without the feature): a row for each name, 26.6% and 24.4%; links by place and gaps by body, 7.8% and 8.1%; links by target and gaps by owner and cause, 8.6% and 9.4%; links by target and gaps by body, 6.6% and 7.5%, which was taken.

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

## Remarks on the interface for method lookup

On "The interface for method calls" in `design-trait-resolution.md` (`33bd663c1`, lane `traits`), read as its caller, 2026-12-30. The order, the comparison by the type of `self`, and stopping at a doubtful candidate fit. `One` against `Unknown` is the right split.

**What stands before the dot in ploke** (130,271 method calls outside macro calls, a rough count by syntax, tests included):

| Receiver | Share | What gives its type |
|---|---|---|
| result of a method call, also through a `let` or `?` | about 36% | `Method::output` of the call before |
| result of `f()` or `Lamp::new()`, the same | about 18% | the link that the body has, then the return type |
| parameter, `self`, and fields of these | about 19% | `type_at`, then the field |
| part of a pattern, `for`, closure parameter | about 13% | the type that is taken apart, `Item`, the bounds of the function called |
| literal | 6% | built in |
| `let` with a written type | 1.4% | a type in code, which has no node |

Of 134,218 method calls stored as gaps, 56,815 (42%) have a name that **no method in the workspace has**.

**Missing, the most important first:**

1. **"Not one of ours" as an answer.** Most calls lead to `std`. `Unknown` for `text.len()` cannot be told from a real doubt. Proposed: `Lookup::Outside { because }` if no method of that name in the workspace can be meant. By name alone this settles up to the 42%, without a type; the doubt left there is an item from a macro call that is not expanded.
2. **`declared` cannot be filled for traits of other packages.** `lamp.clone()` with a derived `Clone` runs a method of ours, declared in `std`. Proposed: `declared: Declared`, with `Here(MethodNodeId)` or `Outside(path)`.
3. **The type of what a link leads to.** Bodies have a `BodyTargetId` (function, method, struct, variant, const, static), not a type use. Needed: `type_of(site, target, arguments: &[Ty]) -> Ty`, with parameters of the item and its impl replaced by the written arguments or left `Open`. For functions it is the return type, for a struct or variant the type it makes. `async fn` has to give a future, so that only `.await` gives the inside, and `impl Tr` has to stay a type with only the bounds of `Tr`.
4. **Fields.** `steps` finds where to look, but not the type of the field with the arguments of the type put in: `field(site, ty, name or number) -> Lookup-like`, also for the fields of a variant. Patterns need it too.
5. **Types written in code** (`let x: Vec<Lamp>`, `as`, `::<..>`, closure parameters) have no `OrdinaryTypeUseId`, and a `use` or item in the block can change what their names mean. Proposed: `Ty` can be built from outside, with names that the caller has resolved. The caller also has to read it (`Result<T, _>` for `?`).
6. **Arguments of the call.** `x.collect::<Vec<Lamp>>()` decides `output`. `method` needs `arguments: &[Ty]`.
7. **`Lamp::glow(&lamp)`, `T::new()`, `<T as Tr>::f`.** The same candidates without the steps, constants included: 1,949 gaps "of a trait" and 85 "needs types" in ploke. `item(site, ty, name)`.
8. **Impls inside functions count everywhere** in rustc, and have no nodes. Bodies can list them with the method names; `Impls` should take such a list as a source of doubts. Otherwise `None` or a wrong `One` can follow. A case for the table: `fn main() { impl Lamp { fn x(&self) {} } }` and `Lamp.x()` elsewhere.

**Smaller:**

- `CodeSite.traits` holds for a scope, not for an owner, so a body needs several sites. `use a::*` in code brings traits that only a list of a module's names can give. A trait that is itself declared in the block has no `TraitNodeId`; it can be passed as a doubt with its method names.
- Inside an `impl` or generic function in code, `Self` and parameters are not those of the owner. Bodies know this and will not ask.
- **A trait of another package in scope is a doubt for every lookup**, if its method names are not known: a blanket impl there can take `self` by value and win. `use anyhow::Context` would then make each call in the file `Unknown`. The names of its methods are enough to remove that. The traits of the prelude need a fixed list.
- `runs` for a call through a bound is `None`; the impls it can reach are a second question, `impls_of(trait)`, wanted for "what can this reach".
- **Cost.** 134,218 calls in ploke. All of `body_uses` must stay below 10% of about 9 s, and names use most of that. A cache by type, name and traits in scope is worth planning.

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

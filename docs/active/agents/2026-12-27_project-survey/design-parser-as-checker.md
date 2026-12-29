# Design: how a changed parser earns the right to be the checker

Proposal for task 10 in [RUN-2026-12-28.md](RUN-2026-12-28.md), 2026-12-28. Nothing here is built, and nothing in `ploke-eval` was changed for it.

## The problem

The aim is to define what a child may not edit as a set of nodes in the code graph, finer than whole folders. The graph is made by the parser, and the parser is code that a child may edit. A child whose parser leaves out one function, by accident or not, can no longer be shown to have changed that function.

Today this cannot happen. `ploke-eval` compares hashes of files: its own folder and the listed manifests are outside what a child may touch, and the History seals that. No parser is involved. The first use of the graph for protection would lose this property, unless the following holds.

## Rule 1: a child is checked by a parser that it did not write

The parent runs its own parser on the child's source, before anything of the child is compiled. The child's parser takes no part in deciding whether the child is accepted. This is enough for every child that does not become a parent.

When a child does become the parent, its parser becomes the checker of the next generation. That is the step that needs evidence. It fits what `prototype1_state/mod.rs` already calls a protocol upgrade, planned for the day when the protected code itself comes into scope.

## Rule 2: files first, graph second

Protection by files stays below protection by nodes, and nothing accepted by the graph can override it. The graph may only free parts of a file that is protected as a whole, and only for a parser that has earned it. So the worst that a wrong graph can do is limited to files that someone chose to open.

These stay protected as files, because they change what code means without touching any item: `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/` (all four are today), and also `build.rs` and files that a macro includes. Two crates have a `build.rs`, `ploke-transform` and `ploke-eval`. The first can be
edited by a child today.

## Rule 3: "unchanged" covers what the item uses

A protected function can be unchanged and do something else, if a function that it calls has changed. So a protected set has to be closed: for every item in it, also the types, traits, impls and macros that it uses, and either the functions that it calls or a statement that they may change. Three things must be true of a check:

- Every use in a protected item is resolved, or leads outside the workspace. An unresolved name makes the set unproved. The report of task 4 gives the causes.
- Adding is a change too. A new `impl` of a trait for a protected type, a new item that takes precedence over a glob import, or a new macro of the same name can change what a protected item means. Comparing the *targets* of all uses before and after finds this. Comparing only the items does not.
- What the parser cannot see counts as changed: a call to an unexpanded macro in a protected module makes the check fail.

## What a new parser has to show

It is run beside the current checker, by the current checker's side, on code that neither the child nor its author chose:

| Evidence | Passes if | Exists today |
|---|---|---|
| Same input as rustc's saved lists, for pinned crates | No extra item that the current checker does not have; no item missing that it has | `compare-rustc`, 12 crates |
| Difference to the current checker on many packages | Every item and link that is gone is explained. More is fine | The 936 packages, by scripts outside the repository |
| Unresolved names, by cause | None that was linked before; no cause called "missed" goes up | `unresolved` |
| The protected set of the current generation | Both parsers give the same items, the same targets, the same hashes | No |
| Small edits to protected code, made on purpose | Every one is noticed by both | No. The rescan tests do this for eleven kinds of edit |
| Time and memory | Within a fixed limit, also on broken input | No |

- **The lists and the edits must be out of the child's reach**, and part of them unseen: a parser that is tuned on the 12 crates can pass on them. The owner's held-out benchmarks for scoring follow the same idea.
- **Every difference needs a cause that a program can check.** For items that is possible, because rustc's list says who is right. For links it needs the MIR lists from the [call graph design](design-call-graph.md).
- **Evidence cannot show that no fault exists.** It bounds how a fault can look: one that shows on none of the crates, edits and protected items. Rule 2 bounds what it can do.

Two parsers that share a fault agree with each other. Since all descend from one, comparing with an ancestor is weak against old faults, and only rustc's lists are independent. So the lists need to grow, and a new Rust version needs new ones.

## Steps, from what exists

1. Bring the comparison on many packages into `xtask`, with saved summaries, so that it can be repeated by anyone. It has been the most useful check of this survey.
2. "Edits on purpose" as a test: for a set of protected items, change the body, signature, attributes, an impl, an import and a macro, and require that the graph shows it. This tests the parser we have now.
3. A function that takes two graphs and a set of items, and answers *unchanged*, *changed* with the reason, or *not proved* with the cause. It decides nothing by itself.
4. Only then use it in `ploke-eval`, as a second check that can refuse and cannot accept.

Steps 1 to 3 are outside `ploke-eval` and change no authority. Step 4 is the owner's.

## Questions for the owner

1. Is the parent's parser as the only judge of a child acceptable, although every improvement then helps protection one generation late?
2. Should replacing the checker need a person at first? Recommended: yes, until several replacements have been looked at.
3. Should `build.rs` of `ploke-transform` be protected now? A child can edit it, and it runs during the build.
4. Is step 4's "can refuse, cannot accept" the right first use of the graph?

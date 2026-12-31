# Review of design-call-graph.md: how calls are stored

rustc 1.101.0 ran the programs (sources in `reviews/frame/`). What ploke does was read on `wren/m-all` (`926048849`) and not run. Kinds: 1 wrong "clear", 2 wrong answer, 3 stays open, 4 slow or complicated.

## 1. In short
- **The tree for each body is right**, and so is one row for each body with the gaps beside the links.
- **What is in the row is a list of names and not yet a call graph.** It has no type arguments (1), says "complete" about names and not about what runs (2), and cannot say two of the four answers of the plan (3).
- That does no harm today: only the measuring tool judges, and it reads the trees again. It becomes a wrong "clear" when the gate reads rows (`design-gate.md`, 4.8).
- Before that: one type for a step, with one owner, made while the types of the body are there. Changing the row costs a new format and new fixtures, which is cheap now.

## 2. Findings

**1. A link has no type arguments. Kind 1 once parameters are filled in from rows. Read in the code; rustc ran `fill.rs`.**
`body.links` is (kind, how, target, places) (`schema/body_uses.rs`), and `Step` in `xtask/src/reach/facts.rs` has only `to`, `line`, `is_sure`. `go::<Door>()` and `go::<Calm>()` are the same row. If `go<T: Shape>` runs `T::area`, the row cannot say whose. The program opens the door in six ways, five of them without a call that hands over `Door` (review of the whole plan, 1).
- *Today:* open (`Reason::Parameter`), so safe.
- *Rule:* **a step is an item with all its type arguments**, those of `Self` and of the trait too, written in the parameters of the owner, or a gap for the argument that is not known. `design-package-records.md`, section 6, demands this of packages. Our own code has no such demand on any page.

**2. `All` in a row means "all written names", and readers will take it for "all that runs". Kind 1 once a judge reads rows. rustc ran `ends.rs`; read in the code.**
```rust
fn quiet() { let _x = make(); }          // runs Door::drop
fn field(o: &Out) -> u8 { o.n }          // runs Out::deref
```
- `UseKind` has no kind for a drop, a field through `Deref`, or a conversion, and `Row::of` adds no gap for them. So by the code both rows are complete: one link, and none. `code_uses.rs` says so ("no name without a link"), and `check-reach` adds these places from the trees.
- The page's rule for the meantime, "who names a type reaches its impls", does not find the second one: `Out` stands in the signature and not in the code.
- *Rule:* two questions, two types: *what does this code name* (for search) and *what can it run* (for the check). The second cannot be made from the first. Until `design-unwritten-calls.md` is built, a row needs one gap for "places without a name were not looked at".

**3. Two of the four answers have no form. Kind 3, kind 1 by mistake. Read in the code.**
`Meant` is `One`, `OneOf`, `AnyImpl`. *One of a closed list* and *one of those that we know* are both `OneOf`; `T::area` in a generic function is `AnyImpl` and not "as the caller says". `design-clear.md`, section 5, sees this for `Step` in the tool, and not for the row.
- *Rule:* the row and the tool use the same enum.

**4. Nobody owns "what a body runs". Kind 4, and the source of most past faults.**
Four pages give it four places: rows in `body` (this page, and `design-unwritten-calls.md`), a cache beside the database (`design-from-target.md`, 4), nothing stored (`design-reach-tree.md`), a value in the gate's own store (`design-gate.md`, 4.8). Today `stored.rs` in the tool joins tree and rows by place and kind; `design-unwritten-calls.md` counts about 1,550 lines that only repeat what the types know, and all ten wrong "clear" of 2026-12-30 came from there.
- *Rule:* the typed body makes one list of steps, once. The gate stores that. `body` is a copy of it, for search. Two pages can then not both be right about it.

**5. One row holds facts that end at different times. Kind 4 today, kind 1 with the next step.**
A link by name ends with an edit in the package. One by type also ends with a signature of any package below. The row does not say which it is, so `OldTypes::is_by_type` guesses from kind and target. It guesses on the safe side.
- The next step breaks it. `design-unwritten-calls.md`: "nothing runs (`1 + 2`) has no row". What has no entry cannot be hidden when it gets old. See the review of the types page, 1.
- *Rule:* each entry says whether a type led to it, and "nothing, because of a type" is an entry too.

**6. A row does not say for which build. Kind 1. Found by others (names, 1; what counts, 1); the reason is here.**
The code of today has one owner for each target (`resolve_bodies` stops with "is in two targets"), so the page's line "links and gaps of all are kept" is out of date, and that part is solved. What is left is one package read once for its normal build, its tests and its profiles. The tree is already cut by `cfg`, so the choice is made before any row exists.
- rust-analyzer states it as an invariant (`architecture.md`): code after names exists only "in context of particular crate instance with specific CFG flags".
- *Rule:* the asker names the build. With one graph for all (several builds are parked by the owner), each `cfg` that differs between builds of the *same* order has to leave a gap.

## 3. The questions of the task
- **Is one body for each row right?** Yes. One write replaces all of it, gaps cannot be lost, places count from the start of the owner. The measured price is small (0.45 s for all of ploke). Rows for each link would only help queries by hand.
- **What does an edit of one function need?** (a) the row of that body, replaced at once: there. (b) What it asked of others, with the answers: missing. (c) A way from an answer to those who asked: only for links (`body_user`) and for names of gaps (`open_code_at`), not for "there is none". (d) No verdict in any row: right.
- **Does one node for each function lose something?** Not with finding 1 repaired. Measured in `design-parameters-by-caller.md`: 4 of 8,472 functions in `ploke`, 111 at most.

## 4. Contradictions

| This page | Other place |
|---|---|
| Trees are dropped when a package is stored | `design-from-target.md`, 5: types of expressions thrown away are "expensive to turn back" |
| Drop: "whoever makes a value answers for it" | `design-calls-through-values.md`, section 4: maker **and** caller, always both. The older rule lets eight small programs through (`measure-own-steps.md`) |
| "Code of dependencies: not now"; "items in code have no nodes" | `design-package-records.md`, `design-std.md`, `design-items-in-code.md` |
| Several targets: links of all are kept | The code: one owner is in one target |
| Fields are "`Answer`: complete" | Finding 2 |

## 5. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Calls are read from MIR, where every drop, `Deref` and conversion is a statement (`collector.rs`) | From a tree of the source, with rules for each hidden call | Chosen: MIR needs all types first | Gaps can stand where a type is missing; places are those of the text | Each hidden call needs its own rule. Missing ones are silent (finding 2) | **Keep** the tree, **change** the row |
| Generic body: `mentioned_items` with full types | Item only | Happened | Smaller rows | Finding 1 | **Change** |
| Only one resolved `Instance` for a call; a `dyn` call adds nothing, its table was filled at the conversion | A call of a trait item leads to "any impl" | Happened, before types existed | Works without types | Opens nearly every trait call | **Change** where the type is known; keep as the limit |
| `ItemLocalId`: a plain number in its owner | A hash of the content | Owner's decision | An old ID finds nothing, not something else | 1.1 s and 114 MB; no table uses it yet | **Keep**, cost noted |
| `for`, `?`, `.await` become calls when lowered (`rustc_ast_lowering/src/expr.rs`) | Kinds of their own | Chosen | A gap can say what was written | Three more rules | **Keep** |
| One HIR for each crate *and* `cfg` | One tree for each file, cut by one `cfg` | Happened | Half the work for tests | Finding 6 | **Unclear.** Settled by the count: how many bodies differ between the normal and the test build |
| The collector stores its result nowhere; it is made again for each build | Stored | Chosen, for search | Answers in 0.2 ms | Has to be kept current | **Keep** for search |
| rust-analyzer: `outgoing_calls` looks at written calls only and drops operators, closures and pointers without a word (`ide/src/call_hierarchy.rs`) | Gaps with a cause | Chosen | Honest | More to store | **Keep** |

"An over-approximation: too many edges but never too few" is the usual demand on a call graph ("Static Program Analysis", chapter 10). By that measure a row is not one yet.

## 6. Sources
- *In full:* this page; `design-package-records.md`, `design-reach-tree.md`, `design-unwritten-calls.md`, `design-clear.md`, `design-parameters-by-caller.md`, `design-calls-through-values.md`, `measure-own-steps.md`; `collector.rs`, `mentioned_items.rs`; dev guide on MIR and monomorphization; "Static Program Analysis", chapters 8 and 10 (text of the PDF without figures); rust-analyzer, architecture.
- *Only parts:* `design-gate.md` (in full as it was before its correction, then only 4.8); `call_hierarchy.rs` without most of its tests; rust-analyzer `expr_store.rs`, the first 130 lines; `rustc_resolve/src/late.rs`, one place. `lower.rs` and `nameres.rs` I did not open, so what the page says of them is not checked. In `rustc_ast_lowering` I only looked up that `lower_expr_for`, `lower_expr_try` and `lower_expr_await` exist.
- *Code of ploke, in full:* `schema/body_uses.rs`. *Parts:* `transform/body_uses.rs`, `code_uses.rs`, `bodies.rs`, `link.rs`, `reach/facts.rs`, `reach/spread.rs`, `reach/stored.rs`.
- *Not read:* the two other designs of section "Compared", nor the text of June.

# Calls through values: function names, pointers, closures, `dyn`, callbacks

2026-12-31. One design for four boxes, since they are one chain: a function becomes a value, the value is kept or handed on, somebody runs it.

| Box | | State |
|---|---|---|
| **G1** | Know each function whose name is used as a value | **Built.** Its rule was on no page; it is in section 4 |
| **G2** | A call of a function pointer or closure leads to all that it can be | Not built. The check says "can't tell" at the call, and charges whoever wrote the closure or named the function |
| **G3** | A call through `dyn` leads to all types that it can be | Not built. "Can't tell" at the call |
| **G4** | What we hand to outside code counts as called, such as `cmp` for `sort()` | In part: what the *bounds* of `std` let it run is known (`Impls::run_by_std`). Closures, results and packages are missing |

Words: a **door** is a forbidden function. **Protected** code may use doors, others enter it by **entry points**. **Editable** is all other code of ours. **Outside** is packages and `std`. A type is **erased** where the compiler forgets it: `Lamp` becomes `dyn Shape`, the function `go` becomes a `fn()`. An **erased type** is what it is then: `dyn Shape`, `fn()`.

## 1. The question

```rust
trait Sink: Send { fn record(&self, line: &str); }
static SINK: Mutex<Option<Box<dyn Sink>>> = Mutex::new(None);

struct Quiet; impl Sink for Quiet { fn record(&self, _: &str) {} }
struct File;  impl Sink for File  { fn record(&self, line: &str) { std::fs::write("log", line).ok(); } }

pub fn install() { *SINK.lock().unwrap() = Some(Box::new(File)); }     // `File` is erased here
fn step(names: &mut Vec<String>, by: fn(&String) -> usize) {
    names.sort_by_key(by);                                             // `std` runs `by`
    if let Some(sink) = &*SINK.lock().unwrap() { sink.record("step"); } // which `record`?
}
```

`step` writes a file, and neither its text nor its types name `File`. ploke has exactly this: `record_chat_debug_step` in `ploke-tui/src/llm/manager/session.rs` calls a `dyn ChatDebugSink` out of a static. The only implementation outside of tests is in `ploke-eval`, a package *above* it, and writes files.

**Without an answer** each such call is "can't tell", and so is all that stands above it. **A wrong "clear"** comes from each of these: a list of types that lacks one; asking only who made the value when protected code made it; a callback of `sort_by_key` that nobody counts.

## 2. How Rust defines it

- **Each function and each closure has a type of its own.** Reference, [function item types](https://doc.rust-lang.org/reference/types/function-item.html) and [closure types](https://doc.rust-lang.org/reference/types/closure.html). So `names.iter().map(go)` still knows `go`: the type parameter `F` of `map` is filled with it.
- **Erasing is a conversion at certain places.** Reference, [type coercions](https://doc.rust-lang.org/reference/type-coercions.html): "Coercion sites" (`let` with a type, arguments, fields, results), "Unsized coercions" (`T` to `dyn U`; `dyn T` to `dyn U` for a supertrait; the last field of a struct; `CoerceUnsized` for `Box`, `Arc`), and "Least upper bound coercions": `match n { 0 => go, _ => stop }` makes a `fn` pointer though nobody writes `fn`.
- **What a `dyn` can run:** Reference, [trait objects](https://doc.rust-lang.org/reference/types/trait-object.html): a table with "for each method of `SomeTrait` and its supertraits that `T` implements, a pointer to `T`'s implementation". The table has the drop, too.
- **[Function pointers](https://doc.rust-lang.org/reference/types/function-pointer.html)** come from functions and from closures that capture nothing.
- No text says which functions a given call can reach. rustc has no such answer either (next section).

## 3. How rustc and rust-analyzer do it

**rustc finds what must exist, not what a call can reach.** `rustc_monomorphize/src/collector.rs`:
- `visit_rvalue`: a cast to `dyn` calls `create_mono_items_for_vtable_methods`: all methods and the drop count as used **by the function with the cast**. `ReifyFnPointer` (function to pointer) and `ClosureFnPointer` do the same for one function.
- `visit_fn_use` acts only if the called type is a function item, so a call through a pointer adds **nothing**. `visit_instance_use` does the same for a call through a table (`InstanceKind::Virtual`).
- `collect_alloc`: functions and tables inside of the value of a static or const count, too.
- The conversions are found while types are checked: `coerce_unsized`, `coerce_from_fn_item`, `coerce_closure_to_fn` and `try_find_coercion_lub` in `rustc_hir_typeck/src/coercion.rs`. `coerce_unsized` gives up if the type is not known yet.
- `rustc_mir_transform/src/mentioned_items.rs` keeps for each body, still generic, `Fn`, `Closure`, `Drop` and `UnsizeCast { source_ty, target_ty }`. That is the closest thing to what ploke needs.

**rustc does group calls by type, for another purpose.** *Control flow integrity* stops a program at run time if a pointer call lands in the wrong place. The [Unstable Book](https://doc.rust-lang.org/beta/unstable-book/compiler-flags/sanitizer.html#controlflowintegrity) says: "aggregating function pointers in groups identified by their return and parameter types". In `rustc_sanitizers/src/cfi/typeid/itanium_cxx_abi/transform.rs`, a method of an `impl` gets the group of the same method of `dyn Trait`, and lifetimes are erased. This is the group that section 4 uses.

**rust-analyzer has no answer.** `is_dyn_method` (`hir-ty/src/method_resolution.rs`) says only that the call goes through the table. `outgoing_calls` (`ide/src/call_hierarchy.rs`) shows the method of the trait, and drops calls of closures and pointers without a word. Only its interpreter (`exec_fn_pointer` in `hir-ty/src/mir/eval.rs`) knows the target, from the value it is running with.

## 4. The rule for ploke

### G1: when a name is used as a value (built)

> **A path that stands as an expression is a use as a value, unless it is what a call calls or means a local name.**

The place does not matter, so there is no list of places to forget. All of these are one case, `Expr::Path` in `bodies/walk.rs`:

| Written | Stored |
|---|---|
| `keep(go)`, `.map(Self::go)`, `Hook { run: go }`, `return go`, `let f = go;`, `go as fn()`, `&go`, `[go, stop]` | `Value`, to the function or method |
| `static HOOK: fn() = go;` | `Value`; the owner is the static |
| `.map(T::name)`, `.map(Shape::area)` | `Value`, meant as `AnyImpl`: this item of the trait or that of any impl |
| `.map(Guard)`, `.map(Some)`: a constructor | `Value`, to the struct or variant. It runs nothing, but makes a value that can be dropped |
| `LIMIT`, `SINK`, a unit struct | `Value`, to the const, static or struct |
| `go()`, also `Lamp(1)` | `Call`. If `go` is a const or static, also the gap `OfValue`: what it holds runs |
| `run()` for a local `run`, `(self.run)()` | `Call` without a target, gap `OfValue` |

- **Stored** in the table `body`, one row for each owner. Column `links` has `(kind, how it is meant, target, places)`; paths into other packages stand in `outside` in the same form, and `body_outside` says where they lead. `body_user` is the way back: who names this function. The table is defined in `ploke-transform/src/schema/body_uses.rs`, and `code_uses` in `ploke-db` reads it.
- **Whether a `Value` is a function** is said by its target and not by the kind. A question "all functions used as a value" has to look at the target.
- **More careful than rustc.** rustc counts `map(go)` when it reads `map` with `go` filled in. ploke counts it where `go` is written. That is never less.
- **What is missing:** the type arguments. The row says `print` for `print::<Lamp>` and for a `print` whose argument is inferred. G2 needs them, and they are known only after types. A name in an attribute (`#[serde(with = "..")]`) counts only once the derive is expanded; until then the owner has the gap `PackageDerive`, which can mean anything.

### G2 and G3: one meeting point for each erased type

> **Where a type is erased, the function or type joins the group of the erased type. A call through the value leads to the group. The group is one node for the whole program.**

1. **Before erasing there is nothing to search.** `F: Fn()` is a type parameter: the call is "as the caller says", and each caller fills in one closure or function. The same for a closure in a generic struct (`Map<I, F>`). This is exact.
2. **The group** of a `dyn` is its trait with type arguments, associated types and `Send`/`Sync`; of a pointer its parameters, result, `unsafe` and ABI. Lifetimes are left out, as rustc does. A `dyn Fn(&str)` is a `dyn` like others, and its members are closures, functions and pointers.
3. **It is asked for one item.** `x.area()` leads to `area` of each member. Dropping a `Box<dyn Shape>` leads to the drop of each member.
4. **A group can be a member of another:** `dyn Sub` of `dyn Super`, `dyn T + Send` of `dyn T`, `fn()` of `unsafe fn()` and of `dyn Fn()`.
5. **Where the value was kept plays no role.** Field, static, `Vec`, channel, another thread: the value keeps its type everywhere, and so its group. `dyn Any` gives back only the type that went in. Only `unsafe` breaks that. It is refused in editable code ([design-clear.md](design-clear.md)) and trusted in packages.
6. **A parameter is asked from the caller, too.** If a function calls its own parameter `f: &dyn Fn()` or `f: fn()`, and never assigns it, the answer is "as the caller says", as for `F: Fn()`. If the caller is not known by name, since the function itself became a value, the group answers. By a text search this fits 111 of about 132 such calls in ploke.

**Who is in the group.** Two lists, each complete:
- **All that could be:** each type with an `impl` of the trait, in all packages and `std`; each function used as a value (G1) and each closure without captures whose signature fits. It needs signatures only.
- **All that were:** each type for which some code of the build has the conversion. It needs the types in all bodies. A generic conversion, `fn up<X: Shape>(x: X) -> Box<dyn Shape>`, is "X joins `dyn Shape`, as the caller says", and each caller fills in `X`.

ploke starts with the first list, and takes the second for a group **only if nothing open could add to it**: no conversion with an unknown type, no unread body, no unexpanded macro that can name the trait. This is decided for each group, so one gap about `dyn Shape` does not widen `dyn Error`. For `dyn Any`, `dyn Send` and `dyn Fn`, the first list is every type or every closure. They are of use only with the second.

### Who answers for it: the maker always, the caller where the maker is not checked

The existing pages disagree. [design-bodies-independent](/docs/active/agents/2026-12-27_project-survey/design-bodies-independent.md) and [design-from-theory](/docs/active/agents/2026-12-27_project-survey/design-from-theory.md) charge only the **maker** (who erases), as rustc does. [design-outside-independent](/docs/active/agents/2026-12-27_project-survey/design-outside-independent.md) and [design-runs-independent](/docs/active/agents/2026-12-27_project-survey/design-runs-independent.md) lead from the **caller** to the group. The [review](/docs/active/agents/2026-12-27_project-survey/review-call-graph.md) shows that maker alone is wrong: protected code can make `|path| fs::write(path, ..)` and hand it out.

Both are right about one half. **The graph has both links**, since both are true of the program. **The check uses them like this:**

- maker to member: always.
- caller to member: only for members that were erased by protected code, or by outside code that protected code runs. Also for each member whose maker is not known, so for all of the first list that no conversion was found for.

*Why this is enough.* Every editable piece must be clear. Take the first moment when editable code runs a bad member. It was erased earlier by some code. If that code ran under an editable piece, this piece reaches the member as its maker, and is refused itself. If it ran under protected code, the caller has the link. There is no third way, since every thread and task starts with a closure that somebody made.

*Why not both always.* Printing `{:?}` stores a pointer to `fmt` of the type, with one signature for all types (`ArgumentType::Placeholder` in `core/src/fmt/rt.rs`). So one type whose `Debug` is bad, or cannot be judged, would stop every function of ploke that prints anything. There are such types: `Debug` of an `anyhow::Error` can print a backtrace, and for that `std` opens files. Reading is not forbidden, but the list calls this "can't tell" until somebody shows that it only reads.

**A hand-out is named.** If protected code erases a bad member, every editable caller of that group is refused, until `protected.txt` has a line for it: "this protected piece may give out values of this group", with a reason. That is the entry point rule for values. ploke needs it at least for its logger, where `init_tracing` installs a writer to a file.

### G4: what outside code runs for us

1. **Each bound is a hand-over.** At a call of outside code all bounds are solved. Each `impl` of ours that is part of the proof is handed over: `sort()` with `T: Ord` gets our `cmp`; `collect()` and `parse()` get the `impl` of the *result* type. Without the body of the outside function, all items of these impls count as run. With it, only those that it asks for.
2. **Each callable value is a hand-over.** `sort_by(go)`, `thread::spawn(|| ..)`, a closure in a struct: the type of the argument has the closure or function in it, and that is run.
3. **Each value can be dropped** by who gets it, and what is `'static` can come back out of `dyn Any`. The first is a link to the drop. The second needs nothing: a `fn()` found there is still in the group `fn()`.
4. **`Debug` and `Display` in a log line** are rule 1: `new_debug::<T>` asks `T: Debug`. A derived `Debug` erases each field to `dyn Debug`; the derived code is read as any other code.

**Set once for the process needs no rule of its own.** The panic hook is a static in `std` with a `Box<dyn Fn(&PanicHookInfo) + Send + Sync>`, `log` has a `&dyn Log`, `tracing` an `Arc<dyn Subscriber + Send + Sync>`. Each is a group, and who installs is the maker. That a panic runs the hook at all is said once for the program ([list of gaps](/docs/active/agents/2026-12-30_protection-gaps.md), R10). **Our types with an outside trait, and the reverse,** are the same group, since it is made over all packages.

### What is said

| Answer | When |
|---|---|
| **One of these** (complete) | The group is one of the two lists. The size plays no role: 4,000 harmless members are clear. If one is bad, the message has the member, the place where it was erased, and the way to the door. Not the other 3,999 |
| **As the caller says** | Rules 1 and 6 |
| **Can't tell** | Something could add a member that is on neither list: an unread `impl` or an unexpanded macro that can name the trait, a pointer made by foreign code, a hand-written table. The cause is that thing, with its place, and not "a `dyn`" |

## 5. Form

```rust
enum Erased { Object(ObjectTy), Pointer(Signature) }                  // the group
enum Fact {                                                           // of one body, beside its links
    Joins   { at: Place, what: Ty, group: Erased },                   // `what` can be a parameter of the owner
    Through { at: Place, group: Erased, item: Item, from: Origin },   // Origin: own parameter, or anywhere
    Hands   { at: Place, to: Callee, what: Handed },                  // an impl, a callable, a value to drop
}
```

- **Where it runs:** names give G1. Signatures give the first list. Types give `Joins`, `Through` and `Hands`; the conversions are already recognised in `bodies/types/infer.rs` (`unsize`, `unsize_struct`, `convert_pointer`), and then forgotten. The step after calls joins the groups. Only the last step knows doors and protected code.
- **Stored:** facts with the body that has them, as one more list. **Groups are never stored with a caller.** If they were, a new `impl` would change the rows of every caller.
- **Memory:** callers *plus* members links, not callers *times* members.
- **After an edit:** the facts of the edited bodies are made again. The groups are joined in one pass when the graph is loaded. A new `impl` changes no row but its own.
- New kinds of rows need the owner's word. It is the same change as for hidden calls (F6), so it should be asked and made once.

## 6. Alternatives

| Way | For it | Why it loses |
|---|---|---|
| **Charge only the maker** (rustc's collector). The strongest one | No groups at all, about half of the work, blames the right code. Right for rustc's question, "which code must exist" | Silent when protected or outside code hands out a door. Six of the eight programs in [measure-own-steps](/docs/active/agents/2026-12-27_project-survey/measure-own-steps.md), section 4, are of this kind. And "what can this call be?" stays without an answer in the graph |
| **All implementations, for good** (*class hierarchy analysis*) | Needs no bodies, never wrong | Every closure for `dyn Fn()`, every type for `dyn Any`. Kept as the first list |
| **Follow each value** (*points-to analysis*) through fields and calls | The most exact | For wasmtime (669,000 lines) one level took half an hour and 301 GB; the whole *rapid type analysis* (last but one row) took 16 s ([Rceus](https://drops.dagstuhl.de/storage/00lipics/lipics-vol372-ecoop2026/html/LIPIcs.ECOOP.2026.1/LIPIcs.ECOOP.2026.1.html), table 2). One forgotten way of a value is a wrong "clear". Types already do most of it here, and rule 6 takes the one step that pays |
| **Only types erased in code that is reached** (*rapid type analysis*, its usual form) | Smaller groups | The list then depends on where one starts, and dead code must be clear too. Can be added later without changing the form |
| **Forbid `dyn` and stored pointers** in our code | No question left there | Packages and `std` have them. `dyn Error` and `{:?}` are everywhere. Good as a habit for the few cases at the bottom of section 7 |

## 7. What it must never do

- Take the second list while something could still add to it. Never report an unknown conversion as "nothing is erased here".
- Treat a conversion with an unknown type as the first type that fits. It waits, and then it is a gap of that group.
- Leave out a member because it is unlikely, or because the group is large.
- Have a rule for `sort_by`, `spawn` or `set_hook` by name. Bounds and types say it.

**Stays open or coarse:**
- *Tables written by hand.* `tokio` keeps a task as a struct of pointers, six of them `unsafe fn(NonNull<Header>)`. All tasks fall into one group. The maker is still charged exactly.
- *Printing in protected code.* If it prints a bad type, the group of `fmt` needs a named line, although nothing leaves.
- *Pointers given to or by C code* are "can't tell".
- *Which member runs* in a given moment. No analysis says that, and the check does not need it.

**How much there is in ploke** (text search without tests, 568,488 lines, so near and not exact): 197 places with `dyn`, for 19 traits. The largest: `GraphNode` 48 places and 15 implementations, `Error` 46 and 137, `Fn`/`FnMut` 48, `Display` 13 and 140, `Debug` 2 and about 4,300. Real `fn(..)` pointers: about 8, all parameters or locals, none in a field. Closures: some 14,800, nearly all given to a type parameter (187 bounds of our own, the rest to outside code). Handed out: `sort_by` and its kin 181, `retain` 145, `spawn` 97, log lines 1,316.

## 8. Steps

| # | Step | Test that fails first |
|---|---|---|
| 1 | G1: a test that names the rule | One function with each row of the table in section 4; the stored rows are compared as a whole. Expected to pass today, except for type arguments |
| 2 | Groups with the first list; `Reason::Dyn` and `Reason::FunctionValue` become links | The program of section 1 over two packages, `install` above `step`: today "can't tell", then refused with `File::record` named. With `Quiet` alone: clear |
| 3 | Keep the conversions that `infer.rs` finds | `match` with two functions and no written type; `H<Lamp>` to `H<dyn Shape>`; `dyn Sub` to `dyn Super`; `up<X>` |
| 4 | Own parameters as questions | `fn run(f: &dyn Fn()) { f() }` with a good and a bad caller: only the bad one is refused. The same with `run` kept as a value: the group answers |
| 5 | G4 | `outside_*` in `tests/rustc_reach/runs.txt`: sort key, `collect`, `parse`, `spawn`, hasher, `Display` |
| 6 | The second list, for each group | `quiet_dyn_never_boxed` becomes clear. With an unknown conversion planted beside it: not clear, and the cause is that place |
| 7 | Caller links only for members from protected code, and hand-out lines | A protected function gives out a closure that writes: the caller is refused; with the line it is clear. An editable function prints a type whose `Debug` writes a file: it is refused, and another that prints a number is not |

**Judges:**
- rustc's MIR (`--emit=mir -Zmir-opt-level=0`): each `PointerCoercion` to `dyn` or `fn` has a `Joins`. For G1, `compare-rustc` already compares names in code.
- The machine code (`check-reach --binary`): each table and each address of a function that is taken has its type in the right group. It sees packages and `std` as well.
- The programs in `tests/rustc_reach`, which rustc ran. They come first: a program there that turns clear and opens a door stops the merge.
- *Possible later:* build with rustc's control flow integrity. A call that leaves its group stops the program, which tests rule 2 itself.

## 9. Cost

All guesses, but for the counts above.
- Time: the conversions are found already. Joining the groups is one pass over the facts and one over groups in groups, well below a second.
- Memory: some hundred groups for ploke, some thousand with packages; 150,000 facts at 30 bytes are 5 MB.
- Work: steps 2 to 4 are small once types are there. Step 5 needs the bodies of packages (H1, H2) to be exact. Step 6 is worth little before D5 (a conversion that waits), since each unknown type keeps a group wide.
- **Not measured, and it should be before step 7:** how many bad members protected code erases. It decides how many lines the owner gets to read.

## 10. To decide by the owner

1. **May protected code hand out values that open a door, if each case has a line in `protected.txt`?** An example is the logger: protected code installs it once, and afterwards every log line of editable code writes to a file through it. This page says yes, with a line and a reason for each. The other choice is no exceptions; then the logger has to be built differently, for example with a channel to a protected thread.
2. **New rows in the database** for erased types and hand-overs, in one change with the hidden calls. This page assumes yes.

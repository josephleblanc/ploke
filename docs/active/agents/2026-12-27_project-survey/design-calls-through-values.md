# Calls through values: function names, pointers, closures, `dyn`, callbacks

2026-12-31, corrected the same day after a [review](/docs/active/agents/2026-12-27_project-survey/reviews/design-calls-through-values.md) (last section). One design for four boxes, since they are one chain: a function becomes a value, the value is kept or handed on, somebody runs it.

| Box | | State |
|---|---|---|
| **G1** | Know each function whose name is used as a value | **Built**. Type arguments are known in memory and choose the impl; the row does not have them. Its rule is in section 4 |
| **G2** | A call of a function pointer or closure leads to all that it can be | In part: a call of a closure or function of the same code leads to it (`CodeTypes::value_calls`). Of a pointer, a `dyn Fn` or an own parameter the check says "can't tell" at the call, and charges whoever wrote the closure or named the function |
| **G3** | A call through `dyn` leads to all types that it can be | In part: for a trait of ours the call leads to each impl (the first list, `Impls::runs_of_traits`), and stays open where code that is not read could have one more. For a trait of `std` or a package "can't tell" at the call |
| **G4** | What we hand to outside code counts as called, such as `cmp` for `sort()` | For `std`: known at each call, with the types of that call (`Impls::run_with`, `CodeTypes::handed`), and used by `check-reach` where the code of the function has no answer of its own ([design-std-bodies](design-std-bodies.md)). Also for a function of `std` that is itself handed over (`map(ToString::to_string)`). Closures and functions of the same body are named, pointers and own parameters stay open. Packages are missing |

Words: a **door** is a forbidden function. **Protected** code may use doors, others enter it by **entry points**. **Editable** is all other code of ours. **Outside** is packages and `std`. A type is **erased** where the compiler forgets it: `Lamp` becomes `dyn Shape`, the function `go` becomes a `fn()`. The **maker** is the function in which that happens.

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

**Without an answer** each such call is "can't tell", and so is all that stands above it. **A wrong "clear"** comes from a list of types that lacks one, from asking only who made the value when protected code made it, and from a callback that nobody counts.

## 2. How Rust defines it

- **Each function and each closure has a type of its own.** Reference, [function item types](https://doc.rust-lang.org/reference/types/function-item.html) and [closure types](https://doc.rust-lang.org/reference/types/closure.html). So `names.iter().map(go)` still knows `go`: the type parameter `F` of `map` is filled with it.
- **Erasing is a conversion at certain places.** Reference, [type coercions](https://doc.rust-lang.org/reference/type-coercions.html): "Coercion sites" (`let` with a type, arguments, fields, results), "Unsized coercions" (`T` to `dyn U`; `dyn T` to `dyn U`, also with `Send` dropped or added; the last field of a struct; `Box`, `Arc`), and "Least upper bound coercions": `match n { 0 => go, _ => stop }` makes a `fn` pointer though nobody writes `fn`.
- **`unsafe` code can do it without a conversion:** [`transmute`](https://doc.rust-lang.org/std/mem/fn.transmute.html) and casts of raw pointers.
- **What a `dyn` can run:** Reference, [trait objects](https://doc.rust-lang.org/reference/types/trait-object.html): a table with "for each method of `SomeTrait` and its supertraits that `T` implements, a pointer to `T`'s implementation". The table has the drop, too.
- **[`-> impl Trait`](https://doc.rust-lang.org/reference/types/impl-trait.html)** is not erased. It is one certain type, which the caller may not see.
- No text says which functions a given call can reach. rustc has no such answer either.

## 3. How rustc and rust-analyzer do it

**rustc finds what must exist, not what a call can reach.** `rustc_monomorphize/src/collector.rs`:
- `visit_rvalue`: a cast to `dyn` calls `create_mono_items_for_vtable_methods`: all methods and the drop count as used **by the function with the cast**. `ReifyFnPointer` and `ClosureFnPointer` do the same for one function.
- `visit_fn_use` acts only if the called type is a function item, so a call through a pointer adds **nothing**. `visit_instance_use` does the same for a call through a table.
- `collect_alloc`: functions and tables inside of the value of a static or const count, too. `collect_roots` starts at statics and exported functions, not only at `main`.
- Conversions are found while types are checked: `coerce_unsized`, `coerce_from_fn_item`, `coerce_closure_to_fn`, `try_find_coercion_lub` in `rustc_hir_typeck/src/coercion.rs`. If source or target is wholly unknown, `coerce_unsized` stops. For `Box<?>` to `Box<dyn T>` it goes ahead if `?` has a size, and settles the type later.
- `rustc_mir_transform/src/mentioned_items.rs` keeps for each body, still generic, `Fn`, `Closure`, `Drop` and `UnsizeCast { source_ty, target_ty }`. That is the closest thing to what ploke needs.
- **`impl` types** are looked through only when code is made: `TypingMode::Codegen` in `rustc_type_ir/src/infer_ctxt.rs`. Type checking sees the bounds.

**rustc does group calls by type, for another purpose.** *Control flow integrity* (CFI) stops a program at run time if a pointer call lands in the wrong place, by ["aggregating function pointers in groups identified by their return and parameter types"](https://doc.rust-lang.org/beta/unstable-book/compiler-flags/sanitizer.html#controlflowintegrity) (`rustc_sanitizers/src/cfi/typeid/itanium_cxx_abi/transform.rs`). ploke takes the idea and not the groups: CFI has one group for all drops, and leaves out `unsafe`, the ABI, and `Send` and `Sync` of the object whose method is called. And the idea alone fails in `std`: for a build with CFI, `argument_new!` in `core/src/fmt/rt.rs` has *other code*, because the normal code changes the type of a pointer by `transmute`.

**rust-analyzer has no answer.** `is_dyn_method` (`hir-ty/src/method_resolution.rs`) says only that the call goes through the table. `outgoing_calls` (`ide/src/call_hierarchy.rs`) shows the method of the trait, and drops calls of closures and pointers without a word.

## 4. The rule for ploke

### G1: when a name is used as a value (built)

> **A path that stands as an expression is a use as a value, unless it is what a call calls or means a local name.**

The place does not matter, so there is no list of places to forget. All of these are one case, `Expr::Path` in `bodies/walk.rs`:

| Written | Stored |
|---|---|
| `keep(go)`, `.map(Self::go)`, `Hook { run: go }`, `return go`, `let f = go;`, `go as fn()`, `&go`, `[go, stop]` | `Value`, to the function or method |
| `static HOOK: fn() = go;` | `Value`; the owner is the static |
| `.map(T::name)`, `.map(Shape::area)`, `.map(String::from)` | `Value`, meant as `AnyImpl`: this item of the trait or that of any impl |
| `.map(Guard)`, `.map(Some)`: a constructor | `Value`, to the struct or variant. It runs nothing, but makes a value that can be dropped |
| `LIMIT`, `SINK`, a unit struct | `Value`, to the const, static or struct. Only the target says that it is no function |
| `go()`, also `Lamp(1)` | `Call`. If `go` is a const or static, also the gap `OfValue`: what it holds runs |
| `run()` for a local `run`, `(self.run)()` | `Call` without a target, gap `OfValue` |

- **Stored** in the table `body`, one row for each owner: `links` has `(kind, how it is meant, target, places)`, `outside` the same for paths into other packages, and `body_outside` says where these lead. `body_user` is the way back: who names this function. Defined in `ploke-transform/src/schema/body_uses.rs`, read by `code_uses` in `ploke-db`.
- **A value is an item with all its type arguments, and "which code" is a second question.** `Run::run` names the declaration in the trait. With `Shell` as `Self` it is the method of `Shell`, and never the default in the trait. Until the arguments are known, it is every impl. It is also every impl where `std` has the function that runs, as for `ToString::to_string`, since that calls ours in turn. A call, `Run::run(&shell)`, and a const, `Top::TOP`, are answered by the same rule (section 7 of [design-inference](design-inference.md)).
- **The arguments** of each function as a value are in `CodeTypes::args`, in the order of its `Scheme`. **What is missing:** the row still says `print` for `print::<Lamp>`, since a new column needs the owner's word; it comes with the facts of section 5. A trait of another member has no type yet, so its functions stay those of every impl. A name in an attribute (`#[serde(with = "..")]`) counts only once the derive is expanded; until then the owner has the gap `PackageDerive`.

### G2 and G3: one meeting point for each erased type

> **Where a type is erased, it joins the group of the erased type. A call through the value leads to the group. The group is one node for the whole program.**

1. **Before erasing there is nothing to search.** `F: Fn()` is a type parameter: the call is "as the caller says", and each caller fills in one type. If that type is a closure or function, this is exact. If it is itself a `fn` pointer or a `dyn`, as `by` in section 1, it is a group.
2. **A hidden type is not erased.** `fn make() -> impl Fn() { || go() }`: the call `make()()` leads to "the type behind the result of `make`, item `call`". The body of `make` says what that is. The answer is stored with `make`, may contain its parameters, and changes with that body only. The same for `-> impl Run`, for such a result in a trait, and for the future of an `async fn`. Type checking goes on seeing only the bounds. Until the type is known, the call is a gap with this cause, and never only the declaration in the trait.
3. **The group** of a `dyn` is its trait with type arguments, associated types, `Send` and `Sync`; of a pointer its parameters, result, `unsafe` and ABI. Lifetimes are left out. It is asked for one item: `x.area()` leads to `area` of each member, a drop to the drop of each. Which values a body drops comes from `bodies/dropped.rs`.
4. **A group can have parameters.** `(self.run)(t)` with `run: fn(T)` asks `fn(T)`, and the closure joined `fn(u8)`. So the group is filled in by each caller, as a type is. If a caller is not known, it is every group that *can be made equal* to it. `X::Out` is solved first, or it is a gap.
5. **Every change of type is a join,** in one form with no list of cases:
   - a conversion, from a type or from another group: `dyn Sub` to `dyn Super + Send`, `fn()` to `unsafe fn()`, `fn()` as `dyn Fn()`;
   - a cast, `transmute` or read of a `union` with code in the type on one side or both. All of the source joins the target. If the other side says nothing (`*mut ()`, a number), it goes through one node "without a type": what goes in there joins every group that comes out of there. A `transmute` whose types are not known can feed every group.
6. **Given that, where the value was kept plays no role.** Field, static, `Vec`, channel, thread: it keeps its type, and so its group. `dyn Any` gives back only the type that went in.
7. **An own parameter is asked from the caller.** If a function calls its parameter `f`, the answer is "as the caller says", under two conditions: the binding is not `mut`, and the pointer to the code stands in the parameter itself or behind `&` only (`fn()`, `&dyn Fn()`, `&mut dyn FnMut()`, `Box<dyn Fn()>`, not `&mut fn()`, not a `Cell`). Then nobody can put another function there. In all other cases, and if the function became a value itself so that its callers are not known by name, the group answers. By a text search this fits 111 of about 132 such calls in ploke.

**Who is in the group.** Two lists:
- **All that could be:** each type for which the trait solver says that it has the trait with these `Send` and `Sync`. That is more than the written impls. It includes what the language gives by itself: closures and functions for `Fn`, `async` blocks for `Future`, tuples and arrays for `Debug`, every type for `Any`. An impl with parameters is one member, and what it asks of them is answered in the same way. For a pointer: each function used as a value and each closure without captures. If the types of a closure's parameters are not known, it fits by their number.
- **All that were:** each type for which some code of the build has a join. A generic one, `fn up<X: Shape>(x: X) -> Box<dyn Shape>`, is "X joins, as the caller says".

ploke starts with the first list, and takes the second for a group **only if nothing open could add to it**: no join with an unknown type, no unread body, no unexpanded macro that can name the trait. This is decided for each group. For `Any`, `Send`, `Fn` and `Future` only the second is of use.

**A group that is called and has no member is "can't tell".** It means that a join was missed, or that the call never runs. Both are worth a look.

**It is one loop that only adds.** A member fills `Self` in a default method, that method erases `Wrap<Self>`, and so another group grows. The loop goes over calls, parameters and groups together until nothing is new. It ends because a member is kept as an item with a *set* of types, and not as a whole type that can grow ([design-parameters-by-caller](/docs/active/agents/2026-12-27_project-survey/design-parameters-by-caller.md)).

### Who answers for it: maker and caller, always both

The existing pages disagree. [design-bodies-independent](/docs/active/agents/2026-12-27_project-survey/design-bodies-independent.md) and [design-from-theory](/docs/active/agents/2026-12-27_project-survey/design-from-theory.md) charge only the maker, as rustc does. [design-outside-independent](/docs/active/agents/2026-12-27_project-survey/design-outside-independent.md) and [design-runs-independent](/docs/active/agents/2026-12-27_project-survey/design-runs-independent.md) lead from the caller to the group. **Taken: both links, for every member, without exception.** The first version left out the caller's link where the maker is editable or dead. That was wrong: a package can fill a static before `main`, and an unexpanded macro in protected code can call a maker that nobody sees.

- *The caller's link* says what a function can do. It holds whoever made the value, and whenever.
- *The maker's link* covers values that others run: protected code, `std`, another thread. No editable caller stands above those.

**Claim.** If an editable function is clear, nothing that runs below it opens a door, except through entry points. **Proof**, by the steps of a run: each step below it starts code in one of three ways. A direct call or drop has a link. A call by a type parameter, a hidden type or an own parameter is filled by the caller or by the body that hides it. A call through an erased value leads to its group; the value was erased by some join, whoever ran it, and joined this group or one that joined it. So the code that starts is always at the end of a link, and was looked at.

It rests on five assumptions:

| | Assumption | Without it | Who keeps it |
|---|---|---|---|
| a | Every editable piece is clear, with no list of exceptions | The claim still holds for one function. It says nothing of the child, and the short message below misleads | The gate ([design-gate](design-gate.md), 4.1, step 5) |
| b | No join is missing: ours, packages, `std`, code made by macros and derives | A member is missing: wrong "clear" | Step 3, and the judge that reads rustc's MIR. An unread body is a gap of each group it could feed |
| c | A value keeps its group, or the change is a join | As b | Rule 5. `unsafe` is refused in editable code ([design-clear](design-clear.md)) |
| d | The walk uses all links and goes round until nothing is added | A member that appears late is missing | The loop; a test with `Wrap<Self>` |
| e | Each start is known: `main`, threads, the panic hook, the allocator, statics with `link_section`, exported functions | Code runs with nobody above it, so no function shows it | A list of starts for each build. Each is judged like an editable piece, or is an entry point. `std` has one itself |

**The message is short, not the graph.** One bad type whose `Debug` opens a door is reached by every function that prints, since all printing goes through one group. The child is refused with one message and not with one for each of them. It names the line that has to change, with the number of functions above it. That line is the maker if it is editable, else the caller.

**The price is dead code in packages.** A bad or unreadable maker in a package function that nobody calls stops all callers of its group. Nobody counted how many there are. If it is too much, there is one safe way: a member counts only if its maker is reached from a start or from any piece of ours, by all links, where an open step counts as reaching all that it could name. That needs assumption e in full. It is not built before the count.

**Values that protected code hands out.** A bad member that is protected code itself is an **entry point**, or its callers are refused. So `enter <LogFile as Write>::write` is the line, for exactly one function, with reason and promise as for others. A closure or `async` block that is handed out has to become a named function first. If the bad code is that of a package, protected code puts a function of its own around it. **No line ever names a group:** `tokio` keeps all tasks behind one signature, and a line for that would free every later task.

### G4: what others run for us

> **At each call whose body is not judged as editable code, whatever the caller hands in counts for the caller.** That is outside code, and protected code too: the walk stops at the *body* of an entry point, not at what it is given.

1. **Each bound is a hand-over.** All bounds of the call are solved. Each `impl` in the proof is handed over, ours or of a package: `sort()` with `T: Ord` gets our `cmp`; `collect()` and `parse()` get the `impl` of the *result*; `protected::apply(ext::Opener)` with `T: Run` gets `Opener::run`. If the body was read without gaps, only the items that it asks for count, else all items of these impls.
2. **Each callable value is a hand-over.** `sort_by(go)`, `thread::spawn(|| ..)`, a closure in a struct: the type of the argument has the closure or function in it.
3. **Each value can be dropped** by who gets it. That is a link to the drop.
4. **`Debug` and `Display` in a log line** are rule 1: `new_debug::<T>` asks `T: Debug`. Inside, `std` erases `T::fmt` and changes the pointer by `transmute`, which is rule 5 above. A derived `Debug` erases each field to `dyn Debug`, the last one as `&T`, whose `Debug` is the forwarding impl of `std` (step 5 of [design-derived-code](design-derived-code.md), which also says what the writer of a `Formatter` costs here).

**Set once for the process needs no rule of its own.** The panic hook is a static in `std` with a `Box<dyn Fn(&PanicHookInfo) + Send + Sync>`, `log` has a `&dyn Log`, `tracing` an `Arc<dyn Subscriber + Send + Sync>`. Each is a group. That a panic runs the hook at all is said once for the program ([list of gaps](/docs/active/agents/2026-12-30_protection-gaps.md), R10). **Our types with an outside trait, and the reverse,** are the same group, since it is made over all packages.

### What is said

| Answer | When |
|---|---|
| **One of these** (complete) | The group is one of the two lists. The size plays no role: 4,000 harmless members are clear. If one is bad, the message has the member, the place where it was erased, and the way to the door |
| **As the caller says** | Rules 1, 4 and 7 |
| **Can't tell** | Something could add a member that is on neither list, a hidden type is not known, or the group is empty. The cause is that thing, with its place, and not "a `dyn`" |

## 5. Form

```rust
enum Erased { Object(ObjectTy), Pointer(Signature), Lost }            // the group; its types can be parameters of the owner
enum Source { Type(Ty), Group(Erased) }
enum Fact {                                                           // of one body, beside its links
    Names   { at: Place, item: Item, args: Vec<Ty> },                 // G1, with its arguments
    Joins   { at: Place, from: Source, to: Erased },                  // conversion, cast or transmute
    Through { at: Place, group: Erased, item: Item, of: Origin },     // Origin: own parameter, or anywhere
    Hands   { at: Place, to: Callee, what: Handed },                  // an impl, a callable, a value to drop
    Hides   { result: Position, is: Ty },                             // what is behind `-> impl`
}
```

- **Where it runs:** names give G1. Signatures give the first list, but for closures. Types in bodies give the facts. The step after calls runs the loop. Only the last step knows doors and protected code.
- **Stored:** facts with the body that has them, as one more list. **Groups are never stored with a caller:** a new `impl` would change the rows of all of them.
- **Memory:** callers *plus* members links, not callers *times* members.
- **After an edit:** the facts of the edited bodies are made again, and the loop runs when the graph is loaded. A new `impl` changes no row but its own.
- New kinds of rows need the owner's word. It is the same change as for hidden calls (F6), so it should be asked and made once.

**Where ploke differs from rustc, and why:**

| rustc | ploke | Gain and cost |
|---|---|---|
| A call through a value adds nothing | It leads to a group | rustc never asks our question. Cost: the groups |
| `map(go)` counts when `map` is read with `go` filled in | Counts where `go` is written | Needs no types. Refuses a bad `go` that nobody runs |
| Asks after all types are filled in, one copy for each | Asks once, with parameters open | Far fewer functions. Cost: rule 4 |
| Starts at the roots | All code in the build | Needs no full list of starts for the caller's link. Cost: dead makers |
| `Box<?>` to `Box<dyn T>` is settled later | The same: the join is noted at once and its type filled in late | None; box D5 has to give it |

## 6. Alternatives

| Way | For it | Why it loses |
|---|---|---|
| **Charge only the maker** (rustc's collector). The strongest one | No groups at all, about half of the work, blames the right code | Silent when protected or outside code hands out a door: six of the eight programs in [measure-own-steps](/docs/active/agents/2026-12-27_project-survey/measure-own-steps.md), section 4. And "what can this call be?" stays without an answer in the graph |
| **Caller's link only where the maker is not checked** (first version of this page) | Shorter lists of bad functions | Two programs open a door unseen. It saves nothing for the verdict: a bad editable maker refuses the child anyway |
| **All types that have the trait, for good** (*class hierarchy analysis*) | Needs no bodies | Every closure for `dyn Fn()`, every type for `dyn Any`. Kept as the first list |
| **Follow each value** (*points-to analysis*) through fields and calls | The most exact | For wasmtime one level took half an hour and 301 GB; *rapid type analysis*, near our second list, took 16 s ([Rceus](https://drops.dagstuhl.de/storage/00lipics/lipics-vol372-ecoop2026/html/LIPIcs.ECOOP.2026.1/LIPIcs.ECOOP.2026.1.html), table 2). One forgotten way of a value is a wrong "clear". Since all members have to be clear anyway, more exactness changes few verdicts |
| **Forbid `dyn` and stored pointers** in our code | No question left there | Packages and `std` have them. `dyn Error` and `{:?}` are everywhere |

### To come back to: follow each value

**Kept as a possible second version** (the owner, 2027-01-01), if the rule in use does not work out or forbids too much.

**The rule in use**, settled with the owner on 2027-01-01: the maker of a value answers for all that the value can run. The caller answers only for values whose maker is not editable code: protected code, packages, and what runs before `main`. Those makers are found first (boxes G5, G6, G7), and only then may a call through `dyn` count as clear. It holds for the target of printed text too, `fmt::Write` and `io::Write` (the owner, 2027-01-02); [design-derived-code](design-derived-code.md), step 5, point 4, says what follows.

**What it costs.** It is cheap, one step for each conversion, and it is coarse:

```rust
fn setup() -> Box<dyn Sink> { Box::new(File) }   // forbidden if `File::record` opens a door, also if nobody ever calls `record`
```

For a list of forbidden functions this is the right side to err on. It becomes a problem if much harmless code is refused for it, or if much of it has to move behind entry points.

**When to look again**

- Many functions are forbidden *only* because they make a value, and no call of that method on such a value can be reached. Nobody has counted them. The time to count is before ploke's own code is rewritten until all of it is clear (box I9).
- What protected code hands out (box G6) cannot be found by looking at types alone. Program 6 of the trial, a bad value inside a harmless wrapper from a package, is such a case.

**What to try, cheapest first**

1. *A maker counts only if a call can use it:* the method is called somewhere on a `dyn` of this trait, in code that can be reached, `std` and packages included. This is rapid type analysis from the other side. No value is followed. An unread body can hold such a call, so it has to count as one.
2. *Follow the values of one trait or one place*, where the count says that it pays, and keep the rule in use for the rest.
3. *Follow all values* (points-to analysis).

**What the third costs.** The textbook algorithm takes up to cubic time. Measured on wasmtime, 669,000 lines that `main` can reach ([Rceus](https://drops.dagstuhl.de/storage/00lipics/lipics-vol372-ecoop2026/html/LIPIcs.ECOOP.2026.1/LIPIcs.ECOOP.2026.1.html), ECOOP 2026, table 2, on a machine with 512 GB):

| Analysis | Time | Memory | Call edges found at `dyn` and pointers |
|---|---|---|---|
| Rapid type analysis, as the first step of the others | 16 s | not given | not given |
| Follow values, told apart by one level of callers | 1,810 s | 301 GB | 2,733 |
| The same with two levels | out of memory | | |
| Rceus: tells callers apart only where it matters | 121 s | 102 GB | 2,563 |

So the newer method is 15 times as fast as the plain one and still needs far more memory than a developer's computer has. It finds 6% fewer edges than one level of callers. The paper does not say how many rapid type analysis finds, so it does not show what following values gains over the cheap way.

**What speaks against it, whatever it costs:** each way of a value that is forgotten (`transmute`, a pointer kept as a number, C code, a body that is not read) is a wrong "clear". With the rule in use the maker is charged before the value goes anywhere. A second version may take a charge away only if it has seen every way.

**To start from:** Rceus is built on Rupta, which reads MIR and was made for rustc 1.78 nightly. That is a use for the rustc version of the check, as a comparison. ploke's own version would need the flow of values in its graph first.

## 7. What it must never do

- Take the second list while something could still add to it. Report an unknown join as "nothing is erased here", or an empty group as clear.
- Treat a join with an unknown type as the first type that fits. It waits, and then it is a gap of that group.
- Leave out a member because it is unlikely, because the group is large, or because somebody else is charged for it.
- Have a rule for `sort_by`, `spawn` or `set_hook` by name. Bounds and types say it.

**Stays open or coarse:** a pointer given to or by C code is "can't tell". Tasks of `tokio` fall into one group of `unsafe fn(NonNull<Header>)`: right, but no help for "which task is this?"; following the field would be, later. Which member runs in a given moment, no analysis says.

**How much there is in ploke** (text search without tests, 568,488 lines, so near and not exact): 197 places with `dyn`, for 19 traits. The largest: `GraphNode` 48 places and 15 implementations, `Error` 46 and 137, `Fn`/`FnMut` 48, `Display` 13 and 140, `Debug` 2 and about 4,300. Real `fn(..)` pointers: about 8, all parameters or locals. Closures: some 14,800, nearly all given to a type parameter. `-> impl` 197, `async fn` 1,740. Handed out: `sort_by` and its kin 181, `retain` 145, `spawn` 97, log lines 1,316. The word `transmute` stands 432 times in the sources of `std`.

## 8. Steps

**What is there** in `bodies/types/infer.rs`: whether `&Lamp`, `Box<Lamp>`, `Pin<Box<Lamp>>` and the last field of a struct become a `dyn`. The answer is used for typing and then forgotten, and it does not ask whether `Lamp` has the trait. **What is not there:** a function or closure to a `fn` pointer (withheld as "not read yet"), `dyn` to `dyn`, casts and `transmute` as joins, and what is behind `-> impl`. So step 3 is not small.

| # | Step | Test that fails first |
|---|---|---|
| 1 | G1: a test that names the rule, then type arguments | One function with each row of the table in section 4, stored rows compared as a whole. `Run::run` given `Shell`: leads to the method of `Shell`, not to the default |
| 2 | Groups with the first list and both links; an empty group is a gap; an unread `transmute` opens the groups it could feed | The program of section 1 over two packages: `step` and `install` are refused, `File::record` named once. With `Quiet` alone: both clear. `format_args!("{}", Bad)` out of protected code: not clear |
| 3 | All joins as facts, and hidden types | `match` with two functions and no written type; `Hook<Lamp>` to `Hook<dyn Shape>`; `dyn Sub` to `dyn Super + Send`; `up<X>`; a pointer that changes its type in a package; `run: fn(T)`; `make()()` |
| 4 | Own parameters as questions | `fn run(f: &dyn Fn()) { f() }` with a good and a bad caller: only the bad one is refused. `mut f: fn()` with `swap(&mut f)`: the group answers |
| 5 | G4 | `outside_*` in `tests/rustc_reach/runs.txt`; and `protected::apply(ext::Opener)` is refused |
| 6 | The loop, and the second list for each group. The caller's link leads only to members whose maker is not editable code, also for `fmt::Write` and `io::Write` | The `Wrap<Self>` program is refused. `quiet_dyn_never_boxed` becomes clear; with an unknown join planted beside it, not clear. `fmt_handed_dyn` and `fmt_through_formatter` are not clear, `fmt_into_string` is |
| 7 | Starts besides `main`; handed-out values as entry points; the short message | A package that fills a static from `.init_array`: the caller is refused. A protected closure that writes: refused; as a named function with an `enter` line: clear |
| 8 | Count: bad or open makers in dead package code; bad members made by protected code | A number for each, before anything is built for them |

**Judges:**
- rustc's MIR (`--emit=mir -Zmir-opt-level=0`): each `PointerCoercion` to `dyn` or `fn`, **and each `Transmute` or pointer cast with code in a type on either side**, has a `Joins`. For G1, `compare-rustc` already compares names in code.
- The machine code (`check-reach --binary`): each table and each address of a function that is taken belongs to a member. It sees packages and `std` as well.
- The programs in `tests/rustc_reach`, which rustc ran, with those of the two reviews added. They come first: one that turns clear and opens a door stops the merge.
- *No judge:* a build with CFI. It compiles other code for `{}` and `{:?}`, so it would not show the case that matters most.

## 9. Cost

All guesses, but for the counts above.
- Time: the loop runs over functions, parameters and groups together. I expect the 1 to 3 s that [design-outside-independent](/docs/active/agents/2026-12-27_project-survey/design-outside-independent.md) expects for the whole check. The first version said "one pass"; that was wrong.
- Memory: some hundred groups for ploke, some thousand with packages; 150,000 facts at 30 bytes are 5 MB.
- Work: step 2 is small and gives little for pointers, since a `transmute` in `std` keeps their groups open until its types are known. Step 3 is the large one. Step 5 needs the bodies of packages (H1, H2) to be exact. Step 6 is worth little before D5.

## 10. To decide by the owner

1. **May a value that protected code gives out open a door?** Example: protected code opens a log file and installs a logger. Later, any code that logs a line runs that logger. *This page says yes, if the one function that uses the door is on the list of entry points,* with a reason and what it promises ("adds one line to this file"), like every other entry point. Nothing is freed in groups: a second such value needs a second line. The other choice is a plain no; then such code has to send its lines to a protected thread instead of being called.
2. **New rows in the database** for erased types and hand-overs, in one change with the hidden calls. This page assumes yes.

## Review

Programs named P0 to P8 are those of the [first review](/docs/active/agents/2026-12-27_project-survey/reviews/design-calls-through-values.md); C1 and C7 are findings 1 and 7 of the [review of closures](/docs/active/agents/2026-12-27_project-survey/reviews/design-closures.md).

| # | Finding | Answer | Where |
|---|---|---|---|
| 1 | `transmute` changes the group; empty groups count as clear | Right. I read it in `rt.rs` and in the MIR | 4, rule 5; "no member" |
| 2 | Code before `main` makes values | Right. The caller's link is now always there; the start itself is judged | 4, both links; e; step 7 |
| 3 | A gap in protected code hides a maker | Right. Same repair, no rule of its own | 4, both links |
| 4 | `&mut f` changes a parameter | Right. The condition is now about the binding and where the pointer stands, so `&mut dyn FnMut()` still fits | 4, rule 7 |
| 5 | Groups with a type parameter | Right | 4, rule 4; 5 |
| 6 | First list lacks what has no written impl; closures have no written signature | Right. The solver is asked, not the list of impls | 4, two lists |
| 7 | `dyn` to `dyn` can add `Send` | Right. The list of cases is gone | 4, rule 5 |
| 8 | Generic entry points run outside code that nobody judged | Right. `design-gate.md` 4.4, promise 5 needs the same correction | 4, G4 |
| 9 | One pass is too little | Right | 4, the loop; 9 |
| 10 | "Clear" is no statement about the function | Right for the first version. Partly now: with both links it is one again, and (a) is needed only for the child and the message | 4, claim and table |
| 11 | A line for a group frees too much | Right, and it goes further: no new kind of line, the member is an entry point | 4, handed out; 10 |
| 12 | Conversions said to be there are not | Right | 8 |
| 13 | Two judges are blind for `transmute` | Right. One is extended, CFI is dropped | 8 |
| – | `tokio` needs the rule about fields | Partly: not for the verdict, since every task must be clear or an entry point. For "which task" yes | 7 |
| C1 | A trait method as a value is not one function | Right. The table had `AnyImpl`, the rule was missing | 4, G1; step 1 |
| C7 | No rule for `-> impl` | Right | 4, rule 2; `Hides` |

## What a second tool found (2027-01-01)

Another agent built a check in which rustc does the reading ("The deny list through rustc: dependency graph", a Claude doc; its code is not on our GitHub, so this is from its text and nothing here was run). It has the same four boxes, built and measured on `ploke-eval` with all packages: 94.6% of 60,838 editable functions are clear, and none of 605 programs is missed. What follows from it for this page:

**The same as here:** who makes a value is charged for it; generic code is as the caller says; the code behind a value is judged by the same rule until nothing changes; values are compared by type over the whole program.

**To take over as rules of the groups (steps 2 and 3):**

| Rule | Why |
|---|---|
| The group of a `dyn` is compared with the associated types of its *supertraits* too. The result of `dyn FnMut() -> bool` stands in `FnOnce` | Without it, 8,370 functions could not be told because of one closure that they could never get |
| `&T` to `&dyn Trait` joins without the drop: who borrows does not drop. `Box<T>`, `&mut T` and raw pointers join with it | The table has a slot for the drop in both cases |
| A method that cannot be called for a type (`where Self: ..` that does not hold) is no member | rustc leaves it out of the table |
| `main` is given to `lang_start` as a pointer in no readable code | One more start for assumption e |
| A `static` of `std` that holds a C function which may be missing is judged by the name of that function | Else it is an empty group |
| A pointer type that is called and that nobody fills can have a line by hand: "never made". If code fills it later, the line no longer holds | Here an empty group is always "can't tell" |

**Where it differs.** Here the caller's link leads to each member whose maker is not editable code (settled, see "The rule in use"). There a function gets a link only for values that *other* code can hand it: by a parameter, a captured name, a global that can change, or the result of an entry point, each read from its type, fields included, with the direction (the result of a callback comes in, its argument goes out). `dyn Any`, `*mut ()`, and what lies behind `&mut`, `Cell` or `Mutex` count as anything from outside.
This is not the "first version" that section 6 turned down. That one left the link out by looking at the *maker*. This one looks at what the *caller* can have, and a static that a package fills before `main` is still seen.
For it: fewer "can't tell", and the measured numbers above. Against it: a way in that the list lacks is a wrong "clear", and it needs the types of all fields without a gap. So the rule in use comes first, and this only as a later step that makes it smaller, with the programs of both tools as the test.

**Known holes there, which assumption c has here as well:** function pointers read back from raw memory in packages, casts of them inside constants, `Box::from_raw` on a `&mut dyn`.

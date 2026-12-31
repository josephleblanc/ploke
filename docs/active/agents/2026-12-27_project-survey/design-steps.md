# What can this piece of code run? One form, one owner, one loop

2026-12-31. A design; nothing of it is built. It replaces parts of other pages (section 12) and decides one thing differently than before: [parameters by caller](design-parameters-by-caller.md), see section 5.

**In short**

1. Each body gets one list of **steps**. A step names an item and *all* its type arguments, written in the type parameters of the body.
2. An open question is not a second form. It is a step that still has a parameter in it.
3. The code that works out the types of a body makes the list, once. All others read it.
4. One loop fills the lists in, from every start, until nothing new comes. A function with other types is another **version**. This is how rustc does it.
5. Where a type is not known, "any type that fits" stands in its place. So an unknown makes the answer larger, never smaller.
6. The loop knows neither doors nor protected code. These are asked afterwards.

A *door* is a function on the deny list. A *body* is anything with code: function, method, closure, `async` block, const, static. The *solver* answers "which `impl` fits this type?". Programs named `like_this.rs` lie in `programs/steps/`. rustc 1.101.0 ran each. They print `DOOR` where a door would open.

## 1. The question
```rust
fn up<X: Shape + 'static>(x: X) -> Box<dyn Shape> { Box::new(x) }   // join.rs
fn show(s: Box<dyn Shape>) { s.area() }
fn main() { show(up(Calm)); show(up(Door)); }                       // prints: calm, DOOR
```

`up` calls nothing of `X`. `show` never names `Door`. Still the door opens. To see it, three facts must survive: `main` calls `up` *with `X = Door`*, `up` turns *its `X`* into a `dyn Shape`, and `show` calls through that `dyn`.

Today the first is lost, since no stored call keeps its type arguments. `fill.rs` has seven ways in which a type gets in like this: a function as a value, `dyn`, a drop, `Self` in a default method, a const of a trait, `.await`, and a call into `std`. All seven open the door. So arguments belong to *every* step, not only to calls.

## 2. How Rust and rustc define it
- A generic function is compiled once for each list of types. The [dev guide](https://rustc-dev-guide.rust-lang.org/backend/monomorph.html) calls this monomorphization.
- **`Instance`** (`rustc_middle/src/ty/instance.rs`) is one version: an item and its type arguments. For code that nobody wrote, such as the drop of a `Vec`, the item is one of a closed list, `ShimKind`.
- **`mentioned_items`** (`rustc_mir_transform/src/mentioned_items.rs`) makes a list for each body, once, with parameters left open: functions, drops, closures, and "this type becomes that `dyn`".
- **The collector** (`rustc_monomorphize/src/collector.rs`) starts at the roots (`collect_roots`), fills in the types, and goes on with what it finds. A version that was seen is not visited again.
- **`Instance::try_resolve`** says which body a trait method means. For `T::area` with an open `T` it gives `Ok(None)`: not known here. That is our open question.
- **rustc never asks** what a call through a `dyn` or `fn` pointer runs. That part cannot be copied.

## 3. The form of a step
```rust
struct Use { item: Item, args: Vec<Arg> }          // one item with all its arguments: Self, trait, impl, own
enum Item { Written(ItemId), Made(Made) }          // Made: code by the compiler, rustc's closed list
enum Arg { Type(Ty), Const(Value), Any(Fits) }     // a Ty can hold parameters of the owner, or Any inside
struct Fits { goals: Vec<Goal>, because: Gap }     // "a type that is not known, for this reason; it fits these bounds"

enum Step {
    Runs(Use),                                     // a call, written or not
    Takes(Use),                                    // named as a value: others may run it
    Reads(Use),                                    // a const or static
    Joins { from: Source, to: Group },             // becomes `dyn` or `fn`
    Through { group: Group, item: Item },          // a call through `dyn` or `fn`
    Unknown { because: Gap, at_most: Limit },
}
struct Body {
    steps: Vec<(Step, Vec<Place>)>,                // equal steps once, with all their places
    hides: Vec<(Position, Ty)>,                    // the real type behind each `impl Trait` in the result
    asked: Vec<(Question, Print)>,                 // section 8
}
```

`Group` and `Source` are those of [calls through values](design-calls-through-values.md). `Ty` and `Goal` exist (`resolve/impls/ty.rs`).

| In the code | Step |
|---|---|
| `x.area()`, `a + b`, `*x`, `?`, `for`, `.await` | `Runs(<X as Trait>::item)` |
| A value is dropped | `Runs(Made::Drop<Ty>)`, **also if nothing runs today** |
| `.map(go)`, `sym go` in `asm!` | `Takes(go)` |
| `&Door` as `&dyn Shape`, `go as fn()`, `transmute` | `Joins` |
| `s.area()` on a `dyn`, `f()` on a pointer | `Through` |
| `LIMIT`, `T::F`, `HOOK` | `Reads`. The body of a const is a body like others |
| `v.clone()` on `Vec<(Door, u8)>` | `Runs(Vec::clone)`; inside it `Made::Clone<(Door, u8)>`, whose steps follow from its type |
| `a + b` on numbers, `*r` on a reference | No step: the language says it, and no `impl` can change that |

**The last row is a rule.** The list leaves a place out only if no `impl` could ever make it run something. "`Lamp` has no `Drop`" is no reason: `later.rs` adds one in another file, and the unchanged `go` opens the door. So the drop is in the list, and the loop finds that nothing runs. Where a panic is possible (`a + b`, `v[0]`), the step is the function of `core` that panics, as in rustc.

**A hidden type** stays hidden in the list: "`area` of what `make` returns". The loop looks into `hides` of `make`. In `hidden.rs` the hidden type changes from `Calm` to `Door`, and the list of `user` need not change.

**A parameter that is a `&dyn Fn()`** counts like a type parameter, if nobody can put another value there (rule 7 of calls through values). In `own.rs`, `run(f: &dyn Fn())` has two callers, and only one is bad. The caller fills in what it gave. In all other cases the group answers.

**Three ways to write it:**

| | For | Against |
|---|---|---|
| Names only (today) | Small | Loses `join.rs`, `fill.rs`, `goal.rs` |
| The whole tree of the body, read again by the check | Nothing is lost | Each reader works out again what runs. That is today's fault: `check-reach` has about 1,550 lines that repeat what the types know |
| **Steps with arguments** (chosen) | What rustc keeps for this purpose. One form for ours, packages and `std` | A step that is forgotten is gone. So each place that can run something has to give a step, a gap or "the language says it", and a judge counts them |

## 4. An open question is a whole goal
```rust
fn a<T>(x: T) where Vec<T>: Tr { vec![x].go() }     // goal.rs: Tr is implemented for Vec<Calm> and for Vec<Door>
```

"What does `T` have to answer?" is the wrong question here: nothing is asked of `T` alone. The step is `Runs(<Vec<T> as Tr>::go)`. The caller fills in `T = Door`, and then the solver gets a whole question without parameters.

- **What the caller fills in:** all arguments, and nothing else.
- **A set of types for each parameter** (the older idea) loses which `T` goes with which `U`. In `swap.rs`, two functions call each other with swapped types; only pairs tell when the door opens.
- **"One `impl` exists, so it is that one"** is never said while a parameter is open. Another package can add one.

**What does "nobody asks it" mean?** `fn show<T: Shape>(x: T)` and no caller:

| | What it does | Price |
|---|---|---|
| Every `impl` that fits | rustc does this in `reachable.rs` for a library: "we have no idea where that call goes!". Another crate can still come | One dead `fn keep<F: Fn()>(f: F)` leads to every closure |
| An error | Finds a call that we forgot | Dead generic code is legal |
| **It is a question, and refuses nothing** (chosen) | Our program is whole: no crate comes later. Nothing of `show` is compiled (`dead.rs`; rustc's own list has no version of it) | A forgotten call hides it. The judge in section 11 looks for exactly this |

"Nobody asks" means: **no step of any kind leads there,** and no `Unknown` whose limit contains it. Such an unknown asks it with "any type that fits". Steps without a parameter are judged all the same: a `File::create` in dead editable code is refused, as [clear](design-clear.md) wants.

## 5. The loop
```text
todo = all starts, and every editable body with its own parameters left as they are
for each version in todo that was not seen:
    for each step in the list of its body:
        fill in the arguments, look through hidden types, ask the solver
        Runs, Takes, Reads:  an edge, and the target into todo
        Joins:               an edge to all items of the table and to the drop; a new member of the group
        Through:             an edge to the group's node for this item; from there to each member, also later ones
        Unknown:             an edge to everything within its limit, with Any as arguments
```

Everything is in one loop, because each part feeds the others. In the `Wrap<Self>` program of [calls through values](design-calls-through-values.md), a member of one group fills `Self`, and that adds a member to another group. A const picks a function, a hidden type picks an `impl`. Phases in a row would each finish too early.
**It only adds,** so the order plays no role, and the work can be split over cores.
An editable generic body that starts with its own parameters leaves questions, not edges. A join in it adds a member only when a caller fills the type in: until then it is not compiled.

### One version for each list of types
The earlier page chose another way: one answer for each function, with questions that travel up to the callers. Both are safe. Measured there, "functions that reach nothing and are no longer clear", for `ploke` (of 8,407 functions) / `ploke-eval` (of 19,896):

| | Ours | And packages | And `std` |
|---|---|---|---|
| **Each version on its own** (chosen, as rustc) | 0 / 0 | 0 / 0 | 0 / 0 |
| Questions travel up, with whole arguments | 4 / 16 | 5 / 17 | 157 / 396 |
| All versions as one | 28 / 43 | 505 / 640 | 2,935 / 5,777 |

- **The main reason against versions is weaker than it seemed:** "they need a limit, since types can grow". rustc has to stop as well. `grow.rs`: a function that calls itself with `Wrap<T>` is refused by rustc as soon as it is used, *even behind a branch that a const switches off*. The same for a `dyn` whose table grows (`wrap.rs --cfg table`). So in code that compiles, what is used is finite.
- **One rule instead of six.** If questions travel up, then so must drops, consts, joins, groups with parameters and hidden types. With versions, "fill in the list" covers all of them.
- **It can be compared with rustc line by line.** rustc prints its versions with their types: `store::inner::<Mine>`.
- **The price is size:** some hundred thousand versions (section 9). If that is too slow, questions that travel up come back, for `std` only, as a shortcut with the same meaning.

### Where it widens
ploke needs a limit of its own for two cases: unused generic code, and types with an unknown inside, which rustc never has. **When a type is nested deeper than the limit, the part below becomes `Any`.** Items are finite in number and depth is bounded, so the loop ends. `Any` stands for more types than before, so nothing is lost. The report counts how often this happens.

`Any` as an argument asks the solver for every `impl` that fits its bounds. If all of them are harmless, the piece is clear, and the report says "clear by a limit".

**A limit** is one of: any item with this name; anything that fits this goal; anything that this package can name. The last one (a macro that was not expanded, a file that was not read) is not listed one by one. It is "can't tell" for its callers. It also opens each group and each generic function that the package can name: it could have added a member.

So the rule of two lists for a group is no longer a rule of its own. A join with a known type adds one member. A join with an unknown type adds "all that fit", and that is the first list.

### The starts
rustc's roots: `main`, exported functions, statics, `global_asm!`. For one program they are:

- What the name `main` leads to, and `lang_start` of `std` **with the result type of `main`** as argument (rustc does the same in `push_extra_entry_roots`). So the `report` of an own result type needs no rule.
- Each static with `#[used]` or `link_section`, each function with an exported name, each `sym` in `global_asm!`, in every package of the build.
- What `std` runs at the start and end of a thread.
- **What a program has once:** the panic hook, the allocator, and what runs when memory is out.

In `start.rs`, `main` calls nothing of ours by name, and four pieces of ours run. In `made.rs` one runs from assembly.
**Every editable body is a start too,** as [clear](design-clear.md) wants. So a missing start hides no piece of ours: it has its own verdict anyway.
**A build script, a macro package and each test program** has starts of its own, and so a loop of its own.

## 6. Why the result is an upper bound
**Claim.** When the loop is finished, each body that starts in a run of the program is a version in the graph. Its types are those of the run, or `Any` that contains them. An edge leads to it from the code that started it, or it is a start.

**Proof**, over the steps of a run. The first body is a start (S1). Let a body run that is in the graph, and start another one:
- *A call, a drop, an operator:* its list has the step (S2). Filled with types that contain the real ones, the solver gives at least the `impl` that rustc takes (S3, S4). So the edge is there.
- *Through a `dyn` or pointer:* the value was made by some body that ran earlier. By the same argument that body is in the graph, and its list has the join. The value kept its group, or changed it by another join (S5). So it is a member, and the edge is there.
- *A value from a const or static:* that body is reached by `Reads`, and what it took is in its list. rustc looks at the finished value, we at all that could have made it. That is more.
- *Foreign code calls back:* it got the pointer from a `Takes`, a `Joins` or an exported name. All three are edges or starts.

| | Assumption | If it is false | Who watches it |
|---|---|---|---|
| S1 | The list of starts is whole | Code runs that no graph shows | Judge 2, section 11 |
| S2 | Each list is whole. An `if` on a const keeps both sides | An edge is missing | Judge 1 |
| S3 | A step depends on the types only by filling in | The same | Follows from S2: `size_of`, `type_id` and special `impl`s keep all ways |
| S4 | The solver's answer contains rustc's, also for `Any` | The wrong `impl` | The comparison with rustc in [trait resolution](design-trait-resolution.md) |
| S5 | A value keeps its group, or the change is a join | A member is missing | [Calls through values](design-calls-through-values.md), rule 5. `unsafe` is refused in editable code |
| S6 | "There is none" is only said of complete tables | A harmless answer that is wrong | Section 7 |
| S7 | The code that was read is the code that is built | Another program was judged | [The gate](design-gate.md), 4.2 |
| S8 | A loop that was stopped says nothing | Half a graph looks clear | The result has a type that only the end of the loop makes |

**For the check:** if no way leads from a piece to a door, nothing below it opens one, except behind an entry point (section 10).

## 7. "There is none"
A step can rest on something that is absent. Someone can add it later. There are three kinds, and each has one place:

| Absent | Where it is said | What could still add to it |
|---|---|---|
| A nearer method, name or trait, while types are worked out | In `asked`, with the answer "none" | An item of this name in this type, trait or module; a macro there that was not expanded |
| An `impl`, for a filled-in goal: "`Lamp` has no `Drop`" | In the loop, each time anew | An `impl` in the package of the trait or of a type in the goal (Rust's [orphan rule](https://doc.rust-lang.org/reference/items/implementations.html#orphan-rules)); a macro or unread file there |
| A caller, a member, an allocator | After the loop | Any `Unknown` whose limit contains it |

- **The tables come first.** Names and `impl`s of all packages are complete, or have marks where something may be missing, before the loop starts. Such a mark turns "none" into `Unknown`.
- **Inside the loop nobody asks for an absence that the loop could still fill.** If "group `dyn Shape` is empty" were an answer inside, a later member would make it wrong, and the order would count. This is the usual condition for such loops (*stratification*).
- **A group that is called and has no member** is "can't tell", as before. A join may be missing.
- *The other way:* each step lists what could add to it. That is the same fact, stored at each of its users. The table of names or `impl`s knows it once.

## 8. Edits
**Stored for each body:** steps, `hides`, `asked`. Not stored: groups, versions, edges, verdicts. An edit far away changes them, and the loop makes them again.

```rust
fn sum() -> u8 { base::make() + 1 }      // absent.rs: sum is never edited. make returns u8, later a Lamp with its own `+`
```

Before: no step for `+`, the language says it. After: `Lamp::add` runs, and opens the door. So "nothing runs" becomes old too, and a missing step cannot carry a mark. Therefore:

> **A list counts as a whole, or not at all.** It counts while its text after macros, its build settings and *all* answers in `asked` are the same. Otherwise it is made again.

- **`asked` has all that the types asked for:** the signature of `make`; the methods called `tell` on `Lamp`, answer "none" (`impls.rs`); what a `use ..::*` brings. With each goes a short print of the answer.
- **Nobody writes it by hand.** The code that works out types gets facts only through one value that notes each question, as `tcx` does in rustc. So none can be forgotten.
- **Compared in the order in which it was asked,** up to the first difference. A later question may only make sense after the earlier answer. rustc does it so ([dev guide](https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html)).
- **A hidden type is no answer that a body asks for,** with one exception that Rust itself makes: whether it is `Send`. Then this one answer is in `asked`.

| Way | For | Against |
|---|---|---|
| Print of the whole package below | Simple | One signature in the lowest package: 15 packages again, 22 s measured |
| **Questions of each body** (chosen) | Only bodies with another answer | Some MB, and the one value that notes everything |
| Questions of each step | Even less work | "No step" has no place to note anything |

An error in this part is a wrong "clear". So the gate makes our lists from the files again before it starts a child ([gate](design-gate.md), 4.8). Stored lists give early answers.

## 9. Who makes it, and what it costs
**One owner:** the end of type inference, `resolve/type_resolution_v2/bodies`. There the final types are known, and `sites()` already goes over each place that can run something. rustc too makes its list once and keeps it with the body.

| Reader | Takes | May not |
|---|---|---|
| The check, and later data flow | The lists | Work out by itself what a place runs |
| Search: "who uses this name?" | The rows `body`, as today: names as written | Be used as "what runs" |
| Search: "who runs this?" | A copy of the lists, item without types | Be an input of the check |
| Records of packages and `std` | The same lists, in the second file of a record | Hold verdicts |

Names and steps are two questions. The drop of `make()` has no name, and `use a::b;` runs nothing.
**Size and time.** Measured numbers are from the pages named in section 12. **All sums are my guesses.**

| | From | Guess |
|---|---|---|
| Our lists | 240,000 method calls, 206,000 drops, and by an older count about 150,000 other calls and 60,000 operators | 400,000 to 700,000 steps after equal ones are joined, 10 to 17 MB |
| `asked` | About 20 questions for each function | 18 MB |
| 900 packages and `std`, on disk | 657,000 steps by name for 515 packages and `std` | 1.5 to 2 million with types, 20 to 30 MB of files |
| The same, loaded | Only what is reached, about 100,000 functions | 25 MB |
| Versions | Ours in `ploke-eval`: 37,842. `std` below `ploke`: 171,006 | 300,000 to 500,000 for one program, 8 MB |
| Edges | About 10 for each version | 3 to 5 million, 25 to 40 MB |
| Types, each once | | 20 to 40 MB |
| Time to fill in | 0.3 µs for each edge | 1 to 2 s |
| Time for the solver | 300,000 to 500,000 different goals. Without optimization one takes 70 to 148 µs; I assume 10 to 20 with it | **3 to 10 s on one core. The largest risk** |

Together 100 to 180 MB while a check runs, and nothing after it. The types of single expressions are not loaded for it.

**To measure before building** (step 1): versions and different goals in ploke's own programs, from rustc's list; steps for each body; questions for each body. **Stop and think again** if the loop needs more than 10 s or 300 MB, or if more than 5% of the steps stay unknown.

## 10. Entry points of protected code
An *entry point* is a function of protected code that editable code may call. Its body is trusted. What it is given is not.

```rust
pub fn save<W: Write>(w: W) { inner(w) }                       // handed.rs: the entry point
fn inner<W: Write>(mut w: W) { File::open(..); w.write(b"x"); } // protected. File::open is trusted, W::write is the caller's
```

The graph knows nothing of this, but each edge remembers its step. The check walks from an editable piece, and at an entry point it marks the arguments that were handed in. From there:

> **A step counts for the caller only if a marked argument is in it.** If the target is the same for every such type (`inner::<W>`), the walk goes on, with the marks. If only the caller's type chose the target (`<W as Write>::write`), all of the target counts.

- "The same for every such type" is what `try_resolve` answers with the parameter still open.
- `inner` is protected and no entry point, but the caller did not choose it. So this is no violation. Any other way from editable code to protected code that is no entry point is forbidden.
- `chosen.rs`: `save<T>` with `Vec<T>: Sink`. The caller's type picks the `impl`, so it counts in full, though `T` stands inside of `Vec`.
- The panic hook, the allocator and "out of memory" are entry points of the same kind: judged once as starts, and the walk stops at their body. The `Display` of an own value in a panic message was handed in, by a `Takes` in the caller.

| Other way | Why not |
|---|---|
| Cut the edge to the entry point (today) | Loses `W::write`: `entry.rs` opens the door |
| Every `impl` behind the bounds counts for the caller | Safe, and right for a body that was not read. It refuses for methods that `save` never calls |

**Price:** `mixed.rs`. Protected code calls `io::copy(from, file)` with `from` of the caller and its own `File`. Inside, `std` picks a special `impl` by the caller's type, so all of that counts, also the write to the `File`. The caller is refused wrongly. Protected code can avoid it: with `&mut from as &mut dyn Read` no caller's type reaches `copy`.

## 11. Where it departs from rustc
| rustc | ploke | Reason | Gain | Cost |
|---|---|---|---|---|
| A call through `dyn` or `fn` adds nothing | An edge to each member | rustc needs the code, we need who runs it | The question can be answered | Groups; the only part without a model in rustc |
| Reads MIR | Reads the typed tree of the source | No rustc in the product | None is needed | A value that was moved away counts as dropped too. The judge must watch what MIR makes explicit |
| Two lists: used and mentioned | One, like "mentioned" | A branch that a const switches off is still compiled code for rustc's checks | One rule, S2 | Some edges too many |
| Works out consts | Walks their bodies | No interpreter | Less code | Too many edges; `[u8; N]` with an unknown `N` is `Any` |
| Types too deep: error | `Any` | Unknown types can grow | It ends, and says so | Less exact there |
| Has no unknowns | `Unknown` with a limit | We do not read everything | Honest answers | The largest part of the solver's work may be here |
| Starts: roots | Roots and every editable body | A forgotten edge must not hide a piece | A second net | Dead code has to be clear |
| Walks only what this crate compiles | All packages and `std` | The door is below | The whole way is visible | Records of all bodies |
| `&dyn Fn` parameter: nothing | Like a type parameter | `std` does it in 46 functions | A bad caller spoils only itself | More versions |
| Stores each answer for itself | One list for each body | No query system | Simple | More is made again after an edit |

**What ploke must never do:** leave out a step because nothing runs today; take the only `impl` for an open type; drop a type at the limit; answer before the end; let a second place decide what runs.

**Judges**, all in `xtask` only:
1. **Lists:** each call, drop, cast and const in rustc's MIR of a body has a step (`--mir` compares calls and drops today).
2. **Versions:** `RUSTC_BOOTSTRAP=1 rustc -Zprint-mono-items` prints every version that rustc compiles, with types. **Each has to be in our graph.** I ran it on ten of the programs. This finds missing starts, edges and `impl`s at once. It is blind for calls through pointers; there the table entries must be members.
3. **The programs** here and in `tests/rustc_reach`. A program that is clear and opens a door stops a merge.

## 12. Which sections it replaces
| Page | Section | What happens |
|---|---|---|
| [from-target](design-from-target.md) | 4: four answers, phases 4 and 5, cycles, "what is kept" | Replaced by 3, 5, 8. Phases 1 to 3 stay |
| | 3: "one more reading" (own steps are enough) | Goes. It is wrong for values from protected code |
| [call-graph](design-call-graph.md) | "The hard cases", "What resolves each open case" | What runs: here. The tree and names stay |
| | "Tables" | Rows are for names; what runs is a copy (9) |
| [types-in-code](design-types-in-code.md) | "Several packages in one run (A)" | When a body is old: 8. The rest stays |
| [unwritten-calls](design-unwritten-calls.md) | "What is stored", "Steps" | Replaced by 3 and 13. When each is decided stays |
| [runs-of-types](design-runs-of-types.md) | "The answers": `runs`, `drops`, `handed` | Replaced by 3, 5, 10. The type of `a + b` stays there, and which trait belongs to which operator |
| [runs-compared](design-runs-compared.md) | "Where they differ", "The limit for unknown types" | Replaced by 5 |
| [reach-tree](design-reach-tree.md) | "Who answers what", "Two steps" | Replaced by 9. Its comparison of texts goes with the text reader |
| [calls-through-values](design-calls-through-values.md) | 4: all rules | Stay. Changed: rule 4 (groups with parameters) and "two lists" follow from 5; a member keeps its whole type; makers in packages count only when reached, which needs S1 |
| | 5 and 9 | `Fact` becomes `Step`; `Hands` goes, since the filled-in list says it |
| [std-bodies](design-std-bodies.md) | "What is stored", "How an answer is made" | Replaced by 3 and 5. The ground and its judges stay |
| [outside-independent](design-outside-independent.md) | 4: "The record of a function", "What the check does", "Where types are not known" | Replaced by 3, 5, 10 |
| [outside-compared](design-outside-compared.md) | "Where they differ": growing questions, own parameters, unknown types | Replaced by 5 and 3. The row about `dyn` in the arguments stays a later refinement: until then one bad `Display` spoils each `format!` |
| [parameters-by-caller](design-parameters-by-caller.md) | "Choice", "Why C" | **Turned around** in 5. Its measurements stay |
| [clear](design-clear.md) | 5; in 4, "As the caller says" | Form: 3. "Nobody calls it": 4 |
| [check-reach](design-check-reach.md) | "What goes in", "Protected code" in "What is computed" | Replaced by 5 and 10. Groups of versions that call each other stay, for the verdict |
| [gate](design-gate.md) | 4.4 promise 5, 4.8 | Stay, and point to 10 and 8 |

## 13. Steps
| # | Step | Test that fails first |
|---|---|---|
| 1 | Measure: section 9, with rustc's list for `ploke` and `ploke-eval` | None. Three numbers and the decision to go on |
| 2 | `Step` and `Body`, made for our bodies | One function with each row of the table in 3; the list compared as a whole. `later.rs`: the drop is there before `Drop` exists |
| 3 | Judge 1 over all our bodies | A planted fault: one kind of step taken away has to be found |
| 4 | The loop inside our packages, and judge 2 | `fill.rs`, `goal.rs`, `swap.rs`, `chosen.rs`: each version that rustc prints is there |
| 5 | Groups in the loop | `join.rs`; `own.rs`: only `bad` is refused; `Wrap<Self>` |
| 6 | `Any`, limits, widening | `grow.rs --cfg poly` ends. An unknown in place of `Door` is never clear |
| 7 | Starts | `start.rs`: all four. `made.rs`: all three |
| 8 | The walk with entry points | `entry.rs` and `handed.rs` with `Mine`: refused; with `Vec<u8>`: clear |
| 9 | Edits | `absent`, `hidden`, `impls`, `later`: the check after the edit gives the same as one from nothing |
| 10 | The same lists for `std`, then packages | `made.rs`: `clone` through `Vec`. Judge 2 for each package |
| 11 | Take out the old readers: `tree.rs`, `source.rs`, the joins in `stored.rs` | The verdicts are the same or better, piece by piece |

Until step 10 a way into a package ends at `Unknown`. So nothing gets clear too early.

## 14. What I am least sure of
1. **Time for the solver.** The one number that decides about versions or questions that travel up.
2. **How much stays `Any`** in packages. The comparison in section 5 has no unknown types in it, since a binary has none.
3. **Section 10.** The rule is new and has no model in rustc. It rests on four small programs.
4. **Starts in packages.** Dead makers no longer count, so a missing start costs more than before.

**For the owner:** nothing to decide now. Two things come from other pages: a new stored value for each body is the change of rows that [calls through values](design-calls-through-values.md) asks about in its section 10. And after step 1 there may be one question: may a check take, say, 10 seconds, or should it be faster and leave about 2% more functions at "can't tell"?

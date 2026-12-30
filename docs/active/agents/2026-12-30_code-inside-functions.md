# Code inside functions: values, steps, and answers with reasons

Design proposal, 2026-12-30, branch `wren/m-free-design`. Nothing is built. Small experiments are marked as such.

## The core idea

1. The graph records what a function does, not how it is spelled: the **values** that exist while it runs, and the **steps** that use them, including the steps that nobody writes, such as the cleanup at the end of a block.
2. A variable is only a name for a value, so "where does this come from?" and "where does this go?" are links to follow, in both directions and across functions.
3. Everything ploke works out about a value or step, such as "this call runs that function", is an **answer to a question**, and is stored either as a complete list or as an incomplete one that names what is missing, always with its reason.
4. The safety check does not search for danger: it is handed a finished list of everything the program can reach, and checks with one simple pass that nothing leads out of that list, so the clever code that makes the list need not be trusted.
5. The graph is complete enough to print the function back as Rust with every choice written out, and that text is what gets compiled, so rustc refuses the program if ploke misunderstood which function or type was meant.

Ideas 4 and 5 are the heart of it. They leave a small protected part (list checker, printer, list of doors). Parsing, type inference and search can stay open to the loop, which may improve them.
A *door* here is a low-level function such as `Command::new`.

## The types

They add three kinds of things to today's items and types: values, steps and rooms. A room is a stretch of code that runs as a whole: a body, a closure, a `match` arm, a loop.
Sketches 1 and 2 pass rustc with stand-in IDs; sketch 3 is shortened.

### 1. What happens

```rust
pub enum CodeOwnerId { Function(FunctionNodeId), Method(MethodNodeId), Const(ConstNodeId), Static(StaticNodeId),
                       AssocConst(AssocConstNodeId), Discriminant(VariantNodeId), ArrayLength(ArrayTypeId) }

/// Every way a value can come into being. There is no "other".
pub enum ValueId {
    Literal(LiteralId), Item(ValueItemId),    // "git"; a const, a static, or a function used as a value
    Input(InputId),                           // parameter, captured variable, what a pattern binds, what a loop carries
    Built(BuiltId), Part(PartId),             // `Spec { .. }`; `spec.command`
    Closure(ClosureId),
    Lent(LoanId), Returned(LoanId),           // `&mut x`, and what is in `x` once that borrow is over
    Result(StepId), Merged(MergeId),          // what a step gives back; one of several, after an `if`
}
pub enum Step {
    Call { callee: Callee, args: Vec<ValueId>, spelling: Spelling },
    Load { from: CellId }, Store { into: CellId, value: ValueId },   // shared memory only: Cell, Mutex, static
    Unsafe(UnsafeId), NotExpanded(CallGapId),                        // visible, never skipped
}
pub enum Callee { Named { name: Name, on: Option<ValueId> }, Held(ValueId) }   // `x.run()`; `f()` with `f` a value
pub enum Spelling { Path, Method, Operator, Index, Deref, QuestionMark, For, Await, Format, EndOfScope }

pub enum Room { Body { of: CodeOwnerId }, Closure { of: ClosureId }, Arm { tests: ValueId, nth: u16 },
                Loop { nth: u16 }, Async { nth: u16 } }
pub enum Exit { End, Next(RoomId), Break(RoomId), Return, Panic, Dropped }

pub enum BodyRelation {                       // same style as SyntacticRelation
    Runs   { room: RoomId, step: StepId, nth: u32 },
    Leaves { room: RoomId, by: Exit },
    Feeds  { value: ValueId, step: StepId, slot: u16 },
    Named  { value: ValueId, name: Name },
}
```

- **Every call is one kind of step.** Operators, `?`, `for`, `.await` and drops differ only in `spelling`. A rule written for calls cannot forget them.
- **An ID is made from content**, as for types today: the owner, the kind, the parts, and a number among equals. Names, order and position are relations and not part of it. So renaming a variable or reformatting changes no value or step in the history, while a changed argument does.
- **Borrowing is simple, because rustc has the last word.** ploke may assume the borrow rules: code that breaks them never becomes a program. So nobody can read `x` while it is lent with `&mut`, and afterwards it holds `Returned(loan)`, whatever the borrower left there. Where the borrow ends need not be computed. This holds for safe code only. `build.rs` and procedural macros run during compilation, so they are checked first, as programs of their own.
- **Links between bodies do not compile while a body is built.** The builder gives each body its own lifetime (`Value<'body>`). Bodies meet only through parameters, captures and fields.

### 2. What is known, and why

```rust
pub trait Question { type About: Copy + Ord; type Answer: Clone + Ord; type Gap: Clone + Ord; }

pub enum Finding<Q: Question> {
    All(BTreeSet<Q::Answer>),                                          // complete; one entry means "exactly this"
    AtLeast { seen: BTreeSet<Q::Answer>, gaps: NonEmpty<Q::Gap> },     // cannot be made without saying what is missing
}
pub struct Claim<Q: Question> { about: Q::About, finding: Finding<Q>, because: Because }

pub enum Because {
    Rule { rule: RuleId, from: Vec<Premise> },
    Compiled(WitnessId),                      // rustc accepted the printed form
    Vouched(PersonId),                        // a description somebody signed, for `std` or unsafe code
    Proved(ProofId),                          // Verus
}
pub enum Premise { Step(StepId), Value(ValueId), Claim(ClaimId), Lookup { place: Place, name: Name } }

impl Question for TypeOf      { type About = ValueId; type Answer = Type;     type Gap = TypeGap; }
impl Question for FunctionsAt { type About = StepId;  type Answer = Instance; type Gap = CallGap; }     // function + its type arguments
impl Question for ContentOf   { type About = ValueId; type Answer = Content;  type Gap = ContentGap; }

pub enum CallGap { Type(TypeGap), NotRead(PackageId), Unsafe(UnsafeId) }
pub enum Content { Text(String), Input { nth: u16, part: Vec<FieldNodeId> }, Joined(Vec<Content>), FromOutside(Outside) }
```

- **Reasons do three jobs.** They explain an answer. They say what to redo after an edit. Read backwards, they say what breaks if something changes. `Lookup` covers the subtle case: a *new* method elsewhere can change what `x.run()` means, so the name that was looked up is a premise too.
- **Function values and texts are followed in the same way.** "Which function can be in `f`?" and "which text can be in `program`?" are one search along the links between values. Closures, function pointers and `dyn Trait` need no separate machinery.
- **Shared memory is followed by type.** What is read from a `Mutex<Spec>` was put into some `Mutex<Spec>`, and a field holds only what some step put into it. That is coarse, but complete for safe code.
- **Verus has its place already:** a proof is one more reason for a claim, and closes a gap without changing anything around it.

### 3. The check

```rust
pub struct Offer { reached: BTreeSet<Instance>, claims: Vec<AnyClaim> }      // made by code that is NOT trusted
pub struct Shown<R> { /* private: only `check` makes one */ }

pub fn check(program: &Program, doors: &DoorList, offer: &Offer) -> Result<Shown<DoorsHeld>, NonEmpty<NotShown>>;
pub fn build(program: Program, shown: Shown<DoorsHeld>) -> Result<Binary, BuildError>;   // prints, then runs rustc
```

`check` looks at each entry once: the start is on the list; whatever a listed function calls is on the list; whatever flows into a value is in its answer; no gap is on the list; a door is opened only by an approved function, with approved contents.
As long as the steps are right, which the printed form secures, a list that passes can be too long but never too short. Leaving something out fails at the function that calls it. I tried this with a toy checker of about 15 lines, for calls only: it accepted a good program, refused one with a hidden `spawn`, and refused an offer that left the guilty function out.
Without `Shown` there is no `build`, so nobody can forget the check.

The solver works in Rust. Cozo stores its facts, answers and history, and serves the searches. The check does not depend on Cozo, whose queries on tables with history have panicked or given wrong rows here.

## Three examples, all from `ploke-ty-mcp`

**A method on a value from a `let`** (`config.rs:72`). `let mut servers = Vec::new(); for .. { .. servers.push(spec); }`

```text
v1 = Result(Call Vec::new)                TypeOf v1 = All { Vec<ServerSpec> }
v2 = Input(loop: v1 at first, then v5)      because: v4 goes into `push`, and the signature of Vec::push
v4 = Built(ServerSpec { command: v3, .. })
s7 = Call push on Lent(L, of v2), v4      FunctionsAt s7 = All { Vec::<ServerSpec>::push }
v5 = Returned(L)                            because: TypeOf v2, and Lookup { Vec, "push" }
```

The type is known only from a later line, and the claim says from which. Renaming `spec` changes one `Named` row. Printed, the line reads `::std::vec::Vec::<crate::config::ServerSpec>::push(&mut servers, spec)`.

**A closure handed to another crate** (`manager.rs:450`). `Command::new(&spec.command).configure(|cmd| { .. cmd.args(&spec.args) .. })`

The closure is a value with a room of its own; its captured variable is an `Input` that leads to `spec`. It is an argument of `configure` in `rmcp` 0.3.0. If that package has been read, its body is `f(&mut self); self`, so `FunctionsAt` for `f` in this instance is `All { this closure }`, and the command that comes back is `Returned` from it: the arguments set inside are not lost.
If it has not been read, the finding is `AtLeast { seen: { this closure }, gaps: [NotRead(rmcp 0.3.0)] }`. Whatever we hand over counts as possibly run, and the caller is not shown.

**A process whose program name comes from a setting** (the same call). Followed backwards:

```text
Command::new(arg 0)  <- Input 0 . command of spawn_service       (the callers have to answer)
  <- spawn_with_backoff <- 3 callers <- McpManager.cfg.servers
  <- ServerSpec { command: raw_srv.command }  config.rs:77, the only place outside tests that builds one
  <- toml::from_str(text) <- fs::read_to_string(path) <- variable XDG_CONFIG_HOME, or the home folder
ContentOf = All { FromOutside(File(..mcp.toml)) }      -> refused: the door allows only listed texts
```

This is a full answer and not a gap: whoever can write that file chooses the program. The repair is visible too. With `enum Program { Uvx, Npx }` and a function that returns a fixed text for each, the answer becomes `All { "uvx", "npx" }`.
With what ploke reads today the honest result has more gaps: `spawn_service` is under `#[tracing::instrument]`, an attribute macro that ploke records but does not run, and what a derived `Deserialize` does would have to be read or vouched for.

## What a simpler graph cannot answer

A graph that links each call to its function answers "who calls this". This one also answers:

- With which programs can we start a process, and which line decides that?
- Which functions could reach a door only through something not shown, and what single gap, once closed, frees the most of them?
- If I change this signature, or add this method, which answers no longer hold, also in places that do not name it?
- Where does this setting end up? Which steps can change this field?
- What changed in what this function does last month, leaving out renames and layout? When could it first write a file?
- Which `if` or `match` stands between the start and this step?

## Two other designs I took seriously

**A. The written tree, with links.** Store expressions as written, with typed IDs, and link names and calls to their targets, much as rust-analyzer and CodeQL do. It is the most natural for reading and editing, and the smallest step from today. But every question about meaning has to deal again with shadowing, `?`, drops and reassignment, and what one query forgets is lost silently. I keep its best part: each value and step leads to its place in the text. The tree itself can be parsed again from the text at any time.

**B. rustc's own form (MIR): blocks, jumps, and facts for Datalog**, as in Polonius and Charon. It is proven, exact about order, and easy to compare with rustc. But it is made for a compiler: a jump graph with numbered temporaries. A small edit renumbers much of it, which spoils the history, and people cannot read it. Its exact order of points pays off in the borrow checker, which rustc runs for us anyway. I keep its completeness, and rustc's MIR as a reference in tests.

The proposal wins because it serves both uses with one structure: readable and stable like A, complete like B. Neither A nor B alone removes trust from the analysis; the offered list and the printed form do.

| From | Taken | Refused |
|---|---|---|
| rustc HIR, THIR | everything implicit made explicit | IDs that hold for one compilation only |
| Polonius | facts first, answers by rules that only add | facts for every point of the program |
| rust-analyzer | meaning kept apart from positions; an edit in a body stays local | "unknown" types that let work go on |
| Charon, Aeneas | nested blocks instead of jumps; safe `&mut` as "value out, value back" | depending on rustc's internals |
| Creusot, RustHorn | the final value of a borrow as a thing with a name | a proof for every function |
| Prusti, Verus | signed descriptions of outside code; proofs per function | proofs as the first tool |
| RVSDG (compiler research) | values as links, code as nested regions | forcing `break` and `return` into its shape |
| CodeQL, Doop, Ascent | following values and calls together; descriptions of libraries | a missing model that means "nothing happens" |
| Glean, code property graphs | who owns a derived fact; one graph for many questions | links without typed ends |
| Cargo Scan | an effect that depends on the caller moves to the caller | a person who judges each argument |
| Abstraction-carrying code | the maker computes, the receiver only checks | - |

## Costs

Counted with a small `syn` program. `crates/`, with tests: 20,092 functions, 747,791 written expressions, 30,091 macro calls not expanded, 85 `unsafe` blocks. Half of the functions have at most 18 expressions; the largest has 1,547. All packages on this machine's disk, more than a build uses: 335,894 functions, 6.6 million expressions, 35,261 `unsafe` blocks. My guess is one to two million rows for ploke and about ten times that with dependencies; this is not measured.
Building the values and steps needs one file at a time and stays parallel. Types need all signatures first, then each body can be done alone. Only following values across functions concerns the whole program.
Of 113 calls of `Command::new` with one argument in `crates/`, 97 name the program as a literal, 2 use `env!`, and **14 compute it**. Those 14 are what `ContentOf` is for.

## What is hard

1. **Type inference with traits.** By far the largest part, close to a second type checker. Mistakes are loud thanks to the printed form, but the work remains.
2. **Printing every choice.** I wrote example code by hand in this form, with a closure, `for`, `?` and a trait method. It compiled on stable Rust and gave the same result. When I planted a method that takes over `x.run()`, the written form ran the planted one and the printed form the intended one; a wrong type was refused. Known trouble: `v.push(v.len())` has to be split in two; closures and `impl Trait` have types without a name; error positions must stay on their lines. Where the printer cannot write a choice out, that is a gap.
3. **Drops nobody writes** cannot be printed as calls. They follow from the types and from what was moved, so here ploke's own reading has to be right, tested against rustc's MIR.
4. **`unsafe` in dependencies.** One wrong block can break every statement here. It stays trusted, by package name and version. This is the largest honest hole. `tokio` hides its calls to tasks behind such code, and needs a signed description.
5. **`std`.** Its source is not installed here. Its functions need descriptions, or the source has to be fetched and read.
6. **Macros that ploke does not run** hide whole functions.

## What I am unsure of

- Whether too many functions end up "not shown". Coarse following through common types, such as `Box<dyn Fn()>`, could connect nearly everything. **Try first:** `FunctionsAt` on one crate, then count.
- Whether the printed form works for a whole real crate. **Try second**, on `ploke-ty-mcp`: if it fails there, ideas 1 to 4 still stand, but trust in ploke's reading then rests on tests only.
- Whether dependencies should be printed as well. If not, a misread dependency stays possible.
- Whether IDs from content please in practice. A changed value gives new IDs to all that is made from it. That shows the reach of a change, but "the same call, changed" then needs a link of its own, set by the edit tool or by comparing. Item IDs stay as they are.
- Whether Cozo can carry this many rows with history.

## Sources and independence

Read, in part through summaries: [two-phase borrows](https://rustc-dev-guide.rust-lang.org/borrow-check/two-phase-borrows.html), [Polonius facts](https://rust-lang.github.io/polonius/rules/relations.html), [rust-analyzer](https://rust-analyzer.github.io/book/contributing/architecture.html), [Charon](https://arxiv.org/html/2410.18042v3), [Creusot on borrows](https://creusot-rs.github.io/creusot/guide/representation_of_types/mutable_borrows.html), [RVSDG](https://ar5iv.labs.arxiv.org/html/1912.05036), [CodeQL for Rust](https://codeql.github.com/docs/codeql-language-guides/analyzing-data-flow-in-rust/), [Glean](https://glean.software/docs/derived/), [Cargo Scan](https://arxiv.org/html/2602.06466v1), [Verus](https://verus-lang.github.io/verus/guide/reference-assume-specification.html), [abstraction-carrying code](https://arxiv.org/pdf/1010.4533). From memory only: Aeneas, Prusti, Doop, Ascent, code property graphs, HIR and THIR.

I opened none of the excluded branches or files. Two things reached me anyway: a one-line project note that an earlier design had separate worlds of typed IDs for items, types and expressions with typed ends for links, and `2026-12-30_protection-gaps.md`, which I read and which names the steps planned for calls.

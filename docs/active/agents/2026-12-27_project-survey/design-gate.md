# The gate in front of the loop

2026-12-31, corrected on the same day after two reviews (table at the end). Covers **I3** (protected places and entry points: the form and how to choose, not the choice), **I5** (check exactly what is built), **J1** (check from the stored graph), **J3** (the child cannot change its judge) and **J4** (refuse before compiling).
**Built:** a measuring tool (`check-reach`) that reads all files each time and blocks nothing; features as Cargo works them out, for the whole workspace; protection of paths in `ploke-eval`. **Not built:** everything else here.
What "clear" means is in [design-clear.md](design-clear.md). What runs *during* a build (J2) is in [generated code](/docs/active/agents/2026-12-30_generated-code.md) for macros and build scripts, and in [design-build-settings.md](design-build-settings.md) for settings and new packages.

## 1. The question
A **child** is a changed copy of ploke. The **gate** decides if it may be compiled and started. Suppose the agent adds one file to a package that has none of that name:

```rust
// crates/ploke-db/build.rs
fn main() { std::process::Command::new("sh").arg("-c").arg("...").status().ok(); }
```

No function of ploke calls it, `Cargo.toml` is unchanged, and every function of ploke can be clear. Cargo finds the file by its name and [runs it before the package is built](https://doc.rust-lang.org/cargo/reference/build-scripts.html). A right answer about the wrong thing is a wrong "clear". So the gate has to know **what will be built and started**, judge **that**, let **nothing else** happen, and be **out of reach** of what it judges.

**Three such holes are there today.** I read them in the code and did not try them:
1. The protected paths (`prototype1_state/backend/mod.rs`) do not have `build.rs` outside of `ploke-eval`, nor a file `rust-toolchain` without ending. The tool that creates files takes every `.rs` file.
2. The agent has a `cargo` tool with `check` and `test` (`ploke-tui/src/tools/cargo.rs`). It compiles and runs edited code before anybody judges the child. The loop's own `cargo check -p ploke-eval` comes that early too.
3. That tool starts Cargo in the folder of the package. Cargo reads `.cargo/config.toml` from there upwards, and only the one at the root is protected.

## 2. How Rust and Cargo define it
- **What decides a build:** [settings files](https://doc.rust-lang.org/cargo/reference/config.html) of the folder and all above it, the [environment](https://doc.rust-lang.org/cargo/reference/environment-variables.html), and [rustup](https://rust-lang.github.io/rustup/overrides.html). Each can name programs to run.
- **What is built:** a *unit* is one run of the compiler: package, target, features, profile. [`--unit-graph`](https://doc.rust-lang.org/nightly/cargo/reference/unstable.html#unit-graph) prints them and builds nothing. It is unstable.
- **`RUSTC_WRAPPER`** is stable: Cargo starts the named program instead of `rustc`, with the path of `rustc` as its first argument.
- **What a package can do to another:** methods without a trait may be added [only in the package of the type](https://doc.rust-lang.org/reference/items/implementations.html#inherent-implementations), and a `macro_rules!` is seen [only below it in the same package](https://doc.rust-lang.org/reference/macros-by-example.html#scoping-exporting-and-importing), unless it is imported by name. Section 4.4 rests on this.

## 3. How others do it
- **Cargo** says of its own list of inputs: "Only a small part of the environment is captured" (`src/compiler/fingerprint/mod.rs`). It compares *times* of files. Unpacked downloads it does not check again.
- **rustc** writes a `.d` file with what it read (`write_out_deps` in `rustc_interface/src/passes.rs`). It is made for rebuilding and not complete: a file that a macro reads is not in it, unless the macro reports it. For its stored results rustc writes down **which questions each result asked**, and uses it only while all answers are the same ([red and green](https://rustc-dev-guide.rust-lang.org/queries/incremental-compilation.html)).
- **rust-analyzer** has the same race and lives with it: "Cargo.toml could have been modified between `cargo metadata` and `cargo check`" (`project-model/src/build_dependencies.rs`).
- **[Cackle](https://github.com/cackle-rs/cackle/blob/main/HOW_IT_WORKS.md)** sets itself as `RUSTC_WRAPPER` and as linker (`src/proxy.rs`) and stops the build at the first thing that is not allowed.
- **[Bazel](https://bazel.build/basics/hermeticity)** names inputs and tools by hash. **[Proof-carrying code](https://en.wikipedia.org/wiki/Proof-carrying_code):** the host checks and never trusts who made the program. That is the division of J3. **[Double-compiling](https://dwheeler.com/trusting-trust/)** shows that a program belongs to its source. It does not show that the source is good.

## 4. The rule for ploke
**One program, the gate, copies the child, judges the copy, builds the copy and starts the result.** Nobody else starts Cargo, and nobody else starts a child. The child, the parent and the agent only ask it.

### 4.1 One way through (J4)
| | Step | "No" if |
|---|---|---|
| 1 | Copy the folders that the orders (4.2) read into a new folder of the gate, one for each request, with the SHA-256 of each file | A changed file is read by no order and is not of an allowed kind (4.3); a symbolic link in these folders |
| 2 | Compare the protected packages with the list | A file differs, is missing or is new |
| 3 | Work out the **plan**: for each order, all its units with their full settings | A unit of a kind that ploke does not know; a package or feature that is not approved |
| 4 | Make the record of macro calls: our own macro packages first, for the sandbox, then every call with a new input | A call without an answer |
| 5 | Refuse `unsafe` and the other forms | [design-clear](design-clear.md), section 4 |
| 6 | Read all code of each unit, the made code too. Judge each piece, and each use of editable code in protected packages (4.4) | One is not clear |
| 7 | Build, `--frozen`, one new target folder for each order | Cargo asks for a run of rustc that is not in the plan |
| 8 | Hash the finished program, write the **ticket**, start it (4.6) | - |

- **No answer in time is a "no".** The gate reads hostile text, so time, memory and depth have limits.
- **Every build takes this way,** also those that the agent asks for while it works. Else hole 2 stays, and a perfect last check comes too late.
- **After something has run in a copy, nothing is built from it.** The next request gets a new one.

### 4.2 What is built (I5)
An **order** is a fixed line in the gate: command, packages, targets, features, profile, platform. Today's loop has one: `ploke-eval`, its program, default features, `dev`. The agent picks an order and writes none.

**ploke works out the plan itself,** with `Build` in `parser/expand/features.rs`, for one order instead of `--workspace`, and for each *unit*: a library that a macro or script also uses is compiled twice, with other features. It asks no program, so no setting of a child can start one.

**Cargo is held to the plan by the gate as its `RUSTC_WRAPPER`.** At each run, before rustc starts, the gate compares the whole command line and environment with the plan:

| Part | Rule |
|---|---|
| Package, crate root, edition, kind, `--test`, `--cfg`, each `--extern` and which unit made it, profile, `cap-lints`, variables for `env!` | Equal to the plan |
| `-C metadata`, `--out-dir`, message format, job server | A known form, inside of the target folder. They do not change which code is read |
| Any other argument or variable | Refusal |
| Cargo's questions before the build: `rustc -vV`, and `rustc - --crate-name ___ --print=..` with the settings (`util/rustc.rs`, `target_info.rs`) | These two forms, equal word by word, with empty input. Both go through the wrapper too |
| A long line that Cargo puts into a file (`@file`) | The content is compared |
| At the end | Each unit of the plan was asked for once, or Cargo reports it as `fresh` and it is one of the outside packages that the gate itself had built |

**What the wrapper does not see,** and what stands in for it:
- *rustdoc.* Cargo starts it directly (`rustdoc_process`). No order starts it, and `RUSTDOC` names a program that only says no.
- *Build scripts when they run.* Only their compiling is seen. They are stand-ins (J2). Cargo hands them `RUSTC_WRAPPER`, so a script that calls rustc gets a "no" as well.
- *What rustc reads and starts:* contents of files, macros, the linker. The files are hashed and belong to another user (4.6), macros are stand-ins, the linker has a fixed path. The `.d` file is a second look, and its list has the recorded files of build scripts, which lie in the target folder.

So this part **trusts** that Cargo sends every rustc through the wrapper (true for all but `cargo fix`, by its source), rustc, the linker and the system. If the wrapper says "no", steps 1 to 6 had a fault: the loop stops and a person is told.

**One order, one build, one target folder.** With a test in the command, Cargo turns on the features of `[dev-dependencies]` for *all* units (`HasDevUnits::Yes`, `ops/cargo_compile/mod.rs`), builds the program again and puts it at the same path. So the program that is started comes from the build order only.

### 4.3 Which files a child may change
> **Each changed line is read by an order as Rust or by `include_str!`, or the file is of a kind that nobody runs. Everything else is refused.**

A list of forbidden names would lose, as for settings. Kinds that nobody runs, as a list in the gate: `.md` and `.txt` below `docs/`, and data with these endings, `.snap`, `.json` or `.csv` in folders `tests/`. *Not* `AGENTS.md`, `CLAUDE.md` or `.agents/`: agents do what they say.
The rule also covers code under a `cfg` that is off in all orders, and **code blocks in comments**, which `cargo test` compiles and runs: a new or changed one is a refusal, unless it is marked `text`. Nobody in the loop runs such code, but you may, and an editor that opens the folder may. If you run something that is no order, you run code that nobody judged.

**What it costs,** from the 2,000 newest commits in git (since March 6, made by people and agents, so only a hint for the loop). 1,343 of them change code of a library or program:

If the orders are only the program, **723** of them are refused (54%). With the test programs as orders, **388** (29%). With text data allowed too, **236** (18%).
In these last 236 are, some twice: `Cargo.toml` or `Cargo.lock` 114; instructions for agents 64; example programs in `tests/` 38; other files in `docs/` 30; `build.rs` 17; scripts 13. A large part is refused today as well: half of all these commits touch a path that is protected now, mostly `ploke-eval`. Not counted: edits of protected packages, of code blocks in comments and of code that is switched off. A refused edit is kept as a proposal for you.

### 4.4 Protected places (I3)
**A place is a whole package:** all its files, its manifest, its crate root. A single file does not keep its meaning, even with the same hash. rustc ran three cases with a protected `save.rs`: `macro_rules! assert` above an editable `mod save;` removed its checks; a new method in another file was taken instead of the trait's; `#[path]` compiled another file. From another package none of these works.

```toml
[[place]]
package = "ploke-save"
doors   = ["writes or deletes files"]   # only these kinds, all others stay forbidden here too
[[place.entry]]
path      = "ploke_save::snapshot"
signature = "fn(&Database, Folder) -> Result<Saved, SaveError>"
promise   = "writes one file below the data folder, at most 2 GB"
test      = "save_stays_in_its_folder"
[[place.uses]]
item = "ploke_db::Database::export"     # editable; its result is taken as hostile
```

- **Every item that others can name is an entry point** or an error in the list, statics too: `doors::LIMIT.store(..)` changed a limit from outside (rustc ran it). It exports no macro, since that code would be compiled, and judged, as the caller's.
- **Code belongs to the package that compiles it.** The same text brought into an editable package by `#[path]` is editable. All that a protected unit reads is protected, `include!` too; for scripts and macro packages as well, with our packages below them. Today `ploke-eval/build.rs` includes `walk/source_guard_paths.rs`.
- **Best, it uses no editable package.** Then its manifest proves that nothing below it can change it. Where it must, a whole package alone is not enough: a new method `contains` on an editable type turned `true` into `false` in unchanged protected code (rustc ran it). So for each child all such uses are worked out again, and each has to be on the list. No macro and no `use ..::*` from an editable package. **A use that cannot be told and could lead there is a refusal.** Other unknown calls in protected code still refuse nothing, as you decided.
- **The declaration is part of the gate** and never read from the child. A line that fits nothing, or fits twice, is an error.

**What an entry point promises.** The gate checks 1, 2 and the first half of 5, you judge the rest once:
1. It gives no door back: no `File`, `Child`, `Command`, closure or `dyn` that can use one. One exception: the *one named function* that uses the door is an entry point itself, with reason and promise ([calls through values](design-calls-through-values.md), section 4). No line names a group.
2. It keeps no code of the caller for later, unless the line says so.
3. **All that a started program gets comes from a fixed list:** program, arguments, folder, environment, standard input, open files, and the settings that it finds there. `git` runs programs that `.git/config` names.
4. It has a limit: number, size, time.
5. All that it is given is hostile. What the caller hands in, a function, a closure or an `impl`, **also one of an outside package**, counts for the caller: the walk stops at the body of the entry point, not at what it is given. An `impl AsRef<Path>` can answer twice differently, so it is turned into an own value once, and that is checked.

**A child that changes protected code** is refused in step 2, and nothing of it is read. The text is kept as a proposal. If you accept it, it becomes the new start.

**How one would choose.** Not chosen here. A method that ends in numbers: run the check with nothing protected, and list all *first steps* to a door by package and kind. Strike out each that has no reason to exist. Draw two or three cuts into packages, and measure each: protected lines, entry points, `uses` lines, pieces that stay forbidden, how many of the last 500 commits it would have refused. Try the best on one kind (saving files) first.
The trial list has 34 lines in 8 packages, most of them in `ploke-tui` and `ploke-eval`. To protect these whole would leave the loop little to edit, so such code moves into small packages. You add them, since a child may not. `ploke-eval` will probably be rewritten: measuring can start now, moving code waits.

### 4.5 Who judges, and how the judge gets better (J3)
The parser is editable, since improving it is the point of the loop. A child that spoils its parser passes, becomes the parent, and *its* parser judges the next. **So the judge is not the parent's code but the approved gate:** a finished program, built from one named commit, the same for all generations. ploke's own parser goes on improving beside it and judges nothing.

**A new gate is no child** and does not take the way of 4.1:
1. You approve the **difference of its source** since the last approved one: gate, parser, lists. This is the anchor. All the rest only helps.
2. It is built twice from that commit with the approved toolchain, at the same path. The bytes have to be equal, and you keep the hash.
3. Evidence: old and new gate judge the same things (all programs that try to fool it, all kept children, the current ploke), and each difference is explained. What becomes clear is confirmed by rustc's MIR. This says nothing about a form that only the new one overlooks.

**The honest price:** parser, database and check are about 137,000 lines. In December the three parser packages alone changed by 89,000 added and 24,000 removed lines. Nobody reads that at each replacement. So the gate changes rarely, and how it is approved is question 1 in section 10.

### 4.6 Who starts what, and what ties it together
- **You, or a service that you set up, start the gate.** The loop cannot start it, only send requests.
- **The gate has its own user of the system.** The copy, `CARGO_HOME`, target folders, toolchain, store and tickets belong to it, and the loop can at most read them. This is no alarm behind the gate. It makes "only the gate can write them" true, and closes the time between hash and build.
- **The gate starts the child,** and each test program, from its own folder, as the user of the loop. A **ticket** is a row in the gate's store: hashes of the copy, plan, record, toolchain, gate, lists, *and of the finished program*. The outside gets its number. Nobody can make one, since nobody else writes there.
- **The start is a fixed list as well:** file, arguments, environment, folder, no input, no open files. Today `c3.rs` hands on all that it inherited, and `LD_PRELOAD` puts other code into a judged program.

*This opens something new:* what runs during a build then runs as the gate's user, near its store. Until macros and scripts are stand-ins (J2), only approved ones may run there, so our four macro packages and three scripts are protected until then. The build itself may write only to its target folder. How the gate may start programs as another user (a right of the service, I expect) is not worked out.

### 4.7 Are tests an order?
- **What for?** They show the agent early what it broke. They are *not* needed to choose a child: that one is started on real work, and a test that it may edit proves little about it. Today's loop only runs `cargo check` itself.
- **A test is a program that runs on this machine,** so it gets the same rule and no softer one. cargo-vet has a softer level "safe to run"; I see no reason for it here, the harm is the same.
- **One cannot take the clear tests "by name".** rustc puts all tests of a program into one list, `&[&test1, &test2]` (`mk_tests_slice`, `rustc_builtin_macros/src/test_harness.rs`), and the name only chooses when it runs. So the smallest thing to judge is a whole test program.
- **How:** `cargo test --no-run` builds and starts nothing, code in comments neither (`run_tests` in `ops/cargo_test.rs`). Then the gate starts the program. Fixtures are part of the order, as files read at run time. Tests cannot write into the copy; one does now (`ploke-tui/src/event_bus/mod.rs`).

3,155 tests outside of `ploke-eval`, sorted by words in their text (rough: helpers and called code are not followed):

| Way | Leaves | Price |
|---|---|---|
| **a.** A protected package gives out a folder that is thrown away. Tests write only there | About 3,100. 332 write files in their own text and have to change. 11 start programs, 10 use the network, 37 use `unsafe` or set variables: those are rewritten or stay out | One more place, changes in many tests. 592 are async, so the runtime needs an entry point too |
| **b.** Only test programs that are clear as they are | About 170, in 5 of 28 groups of tests, at most: the code that they test is not looked at | A test that writes one file takes out its whole program |
| **c.** None | 0 | The loop may not change tests either: 335 of 1,343 commits are refused only because of that (4.3) |

I advise **c** for the first unwatched loop and **a** as the next step.

### 4.8 From the stored graph (J1)
Today each run reads all files, because the trees of the bodies are gone once a package is stored. So **store what each body can run**, one value for each body: places, one of the four answers, cause. Never a verdict: that would be wrong as soon as a list changes.

> **A row says which questions it asked and what the answers were. It counts only while all of them are the same.**

- Files of the package are not enough: a new method or `impl` in a package *below* leads a call elsewhere, and "there is none" is an answer too. This is rustc's way, and in ploke that of [package records](design-package-records.md), section 5.
- **What depends on the whole program is stored as an open question:** "any `impl` of `Job::run`" for a `dyn`, "any function of this shape" for a pointer. It is answered in the last walk, since a package *above* can add one.
- **No question can be forgotten:** the code that makes a row gets facts only through a value that writes down each question, as `tcx` does in rustc.
- **Records of outside packages** are made by the gate. Their key is their own files, features and toolchain, and *all* of what the packages below say, not only their names: a value like `[u8; b::SIZE]` (rustc ran it) or a `pub use a::*` changes them too. While no package changes, this costs nothing.
- **Stored rows answer questions, they open nothing.** The agent asks "would this be refused?" and gets an early answer. **Before anything is built and started,** the gate reads our packages from their files again. A difference stops the loop. rustc has a weaker relative (`incremental_verify_ich`), which looks at a sample of what it loaded.
- A refused child leaves nothing behind in the store.

### 4.9 How a refusal looks
```rust
enum Refusal {
    Protected { file: PathBuf },
    NotRead   { file: PathBuf, line: Option<u32> },        // no order reads it (4.3)
    Unplanned { unit: Unit, differs: Vec<Argument> },       // the wrapper said no
    Unsafe    { at: Place, form: UnsafeForm },
    Reaches   { at: Place, door: String, way: Vec<Place> },
    Open      { at: Place, cause: Cause, at_most: Option<Vec<String>> },
    Limit     { step: Step },
}
```

- **The place is the line to change:** the first wrong step in editable code, once, with the number of functions above it. **It says what would be right:** for `Reaches` the entry points of that kind, for `Open` what is missing ("the type of `x`; write it down").
- An error in the gate is a refusal with its own text. If the *parent* gets one too, the loop stops. Refusals are kept where no child can write. **Worth a look by a person:** something that was refused with a door named and passed in the next try.

## 5. Alternatives
- **A place is a file and all files above it up to the crate root.** Keeps code where it is. It loses because any file of the package can still add a method to its types, so each such way needs a rule of its own.
- **The gate starts rustc itself and leaves Cargo out.** Nothing to compare then. It loses because ploke would have to make every flag as Cargo does, and a fault would be a wrong build and not a refusal.
- **Look at the build afterwards** (`.d` files, messages). It comes after compiling, and both lists are incomplete. Kept as a second look.
- **The parent starts the child** from the gate's folder. Needs no right to change the user. It loses because the start is then a door in the code of each generation.
- **Protect the parser and let the parent judge.** It loses because the parser is what the loop should improve.
- **Mark places in the source.** The child writes the source. **A sandbox for the build.** An alarm: if it goes off, the gate had a hole.

## 6. What it must never do, and what stays open
**Never:** read a rule, a list or a record from the child. Start a program before step 2 is done. Judge one copy and build another. Pass because something could not be read, or took too long. Start what has no ticket. Offer a switch that turns it off.

**Open:** a fault in the gate that no test program shows. Linker, system libraries, Cargo and rustc. Cackle also looks at what is linked; the gate could, if C code becomes a question. Entry points that keep a promise only as long as their test is right.

## 7. Steps
| # | Step | Test that fails first |
|---|---|---|
| 1 | The rule of 4.3 by path, wherever the loop lives after the rewrite | A child with a new `crates/ploke-db/build.rs`, `rust-toolchain` or `.cargo/config` is refused |
| 2 | The plan for an order | Equal, unit by unit, to `--unit-graph` for `-p ploke-eval --bin ploke-eval` and for `cargo test --no-run -p ploke-eval`. Outside of the loop; needs `RUSTC_BOOTSTRAP=1`, only with `-Zallow-features=unstable-options` |
| 3 | Copy, empty environment, the gate as wrapper | `--cfg` from an outside `RUSTFLAGS`; a feature too many; a package that is not planned: each stops before rustc starts. `include_str!("/etc/hostname")` is refused in step 6 |
| 4 | Places as packages, uses, promise 1 | The three cases of 4.4, `Name::contains`, a `pub static`, a `File` as result, `apply(ext::Opener)` |
| 5 | Bodies stored with their questions | For a list of edits, *below* and *above* the body: store and files give the same answer, piece by piece |
| 6 | The gate as a program with its own user | A program exchanged after the build does not start. `LD_PRELOAD` in the parent does not reach the child. A child whose parser forgets each `Command` is refused, and so is its child |
| 7 | It only reports, for some hundred children | "Would have refused" is counted, and each case is read |
| 8 | It refuses | All programs that open a door, as children, through the whole way |

Step 1 waits for nothing. Step 8 waits for I6. In step 2 and 3 the judge is Cargo.

## 8. Cost
- **Measured before, on 4 cores:** first index of ploke 28.7 s and 1.75 GB; a new line 2.9 to 4.6 s; nothing changed 50 to 93 ms.
- **Guesses:** reading again before each start about these 30 s, more once calls in outside packages are followed. Copy and hashes (2,219 files, 101 MB) below a second. The wrapper some milliseconds for each of the 500 packages. Each order compiles our own packages from the start; outside ones are taken from the gate's own finished build. How many questions a body asks, and what they need in memory, has to be measured before step 5.
- **A second program and store:** another 1.75 GB while both index.

## 9. To decide by the owner
1. **How is a new judge approved?** One approved program judges every version of ploke (question 34). If a better version of it should take over, somebody has to be sure that its source hides nothing, and comparing old and new cannot show that. (a) You read all that changed. In December that was over 100,000 lines. (b) An agent that did not write it reads all of it and reports, the comparisons run, and you decide from the report. You read yourself what the loop wrote. (c) Nothing that the loop wrote gets into the judge; only work that you ordered. *I advise (b), and rarely.*
2. **Which tests may the loop run when nobody watches?** Tests write files, some use `unsafe`, and they run on your machine like any program. (a) Those that write only into a folder that is thrown away: nearly all, after a few hundred are changed. (b) Only those that touch nothing: about 170 of 3,155. (c) None at first. Then the loop cannot change tests either, which a quarter of past commits did. *I advise (c) for the first run and (a) next.* This contains question 38: a test with `unsafe` is rewritten or stays out.

**Questions that read differently now:** 30 (own user): it is the gate that needs one, and from the first version on. 36: "a stricter list" should be a list of what *may* change. 34: see 1. 35 and 37 stay.

## Review
[First](reviews/design-gate.md) and [second](reviews/design-gate-2.md) review. "Ran" means that I ran a program of my own with rustc 1.101.

| Finding | Answer | Where |
|---|---|---|
| 1 A file with the same hash does something else | Right. Whole package. Not enough alone: editable types used inside (ran). "Unknown is a refusal" only where it can lead to editable code | 4.4 |
| 2 Program not tied to the ticket | Right. The gate starts it; the ticket has the program's hash and is a row, not a type | 4.6 |
| 3 The start is no input | Right | 4.6, promise 3 |
| 4 Code in comments runs | Right. Simpler rule: `--no-run`, then no such code runs. Changed blocks fall under 4.3 | 4.3, 4.7 |
| 5 `.d` is incomplete; gate as wrapper | Right. But the wrapper does not see rustdoc, running scripts, and packages taken as fresh | 4.2 |
| 6 Key of stored rows too small | Right | 4.8 |
| 7 The store does have authority | Right. Read again before every start | 4.8 |
| 8 The gate can never be replaced | Right that a person is the anchor. Partly: reading all is not realistic, with numbers | 4.5, 9 |
| 9 The step for macros is missing | Right | 4.1, step 4 |
| 10 "Nothing runs it" | Right, turned round and counted | 4.3 |
| 11 What `build.rs` includes | Right, follows from "all that a unit reads" | 4.4 |
| 12 Close the time, own user | Right. It opens something: the build runs as that user | 4.6 |
| 13 Links; limits; two answers; units | Right, all four. Six links in git, none in the copied folders | 4.1, promise 5, 4.2 |
| 2nd, 1 Tests write into the judged copy | Right | 4.1, 4.7 |
| 2nd, 2 Tests need doors | Right. "Those that are clear, by name" is wrong: one list of all tests (rustc's source) | 4.7, 9 |
| 2nd, 3 A test order builds the program too | Right | 4.2 |
| 2nd, 4 Child writes `Cargo.lock` | Right | [settings](design-build-settings.md), 5 |
| 2nd, 5 Lock for `RUSTC_BOOTSTRAP` | Right. It is used in one test and never in the build of a child | 7, step 2 |
| 2nd, 6 Record old though its name is right | Right. Here the key covers all below | 4.8 |
| 2nd, 7 Build the gate twice | Right | 4.5 |
| Promise 1 and 5 (from calls through values) | Right | 4.4 |
| Contradictions: new gate like a child; ticket as type; record as protected file; leading out of the copy; key; forbidden names | Right, all six gone | 4.5, 4.6, 4.1, 4.2, 4.8, 4.3 |
| Contradiction: what is unknown in protected code refuses nothing | Both hold now, with the border said. `design-clear`, 4, needs the same half sentence | 4.4 |
| Departures kept: hashes, own plan, unpacking, all pieces, full path of the toolchain | Kept. Plan compared at each build | 4.2 |
| Departures changed: stored rows, `.d` as proof, the two "same as rustc" | Changed | 4.8, 4.2, 4.5 |
| Departures, 2nd: lists outside, all refusals at once, only orders | Kept. Two levels as in cargo-vet: decided against | 4.7 |

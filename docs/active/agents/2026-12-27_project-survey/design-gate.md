# The gate in front of the loop

2026-12-31. Covers **I3** (protected places and entry points: the form and how to choose, not the choice), **I5** (check exactly what is built), **J1** (check from the stored graph), **J3** (the child cannot change its judge) and **J4** (refuse before compiling).
**Built:** a measuring tool (`check-reach`) that reads all files each time and blocks nothing; features as Cargo works them out, for the whole workspace; protection of paths in `ploke-eval`. **Not built:** everything else here.
What "clear" means is in [design-clear.md](design-clear.md). What runs *during* a build (J2) is in [generated code](/docs/active/agents/2026-12-30_generated-code.md) for macros and build scripts, and in [design-build-settings.md](design-build-settings.md) for settings files and new packages. Section 4.6 says what this page needs from them.

## 1. The question

A **child** is a changed copy of ploke. The **gate** decides if it may be compiled. Suppose the agent adds one file to a package that has none of that name:

```rust
// crates/ploke-db/build.rs
fn main() { std::process::Command::new("sh").arg("-c").arg("...").status().ok(); }
```

No function of ploke calls it, `Cargo.toml` is unchanged, and every function of ploke can be clear. Cargo finds the file by its name, compiles it and [runs it before the package is built](https://doc.rust-lang.org/cargo/reference/build-scripts.html). So a right answer about the wrong thing is a wrong "clear". The gate has to know **what will be built**, judge **that**, let **nothing else** be built, and be **out of reach** of what it judges.

**Three such holes are there today.** I read them in the code and did not try them:
1. The protected paths are `crates/ploke-eval`, `.cargo` at the root, `Cargo.toml`, `Cargo.lock` and `rust-toolchain.toml` (`prototype1_state/backend/mod.rs`). A new or changed `build.rs` elsewhere passes, and so does a file `rust-toolchain` without ending. The tool that creates files takes every `.rs` file.
2. The agent itself has a `cargo` tool with `check` and `test` (`ploke-tui/src/tools/cargo.rs`). It compiles and runs edited code long before anybody judges the child. The loop's own validation, `cargo check -p ploke-eval`, comes that early too.
3. That tool starts Cargo in the folder of the package. Cargo reads `.cargo/config.toml` from there upwards, and only the one at the root is protected.

## 2. How Rust and Cargo define it

- **What decides a build:** [configuration](https://doc.rust-lang.org/cargo/reference/config.html) from the current folder, all folders above and `$CARGO_HOME`. It can name programs to run: `rustc`, `rustc-wrapper`, `linker`, `runner`. The [environment](https://doc.rust-lang.org/cargo/reference/environment-variables.html) can say the same. [rustup](https://rust-lang.github.io/rustup/overrides.html) takes the toolchain from the command, `RUSTUP_TOOLCHAIN`, a setting for the folder, or a file, which can name a path.
- **What is built:** [`--unit-graph`](https://doc.rust-lang.org/nightly/cargo/reference/unstable.html#unit-graph) prints every run of the compiler with package, target, features and profile, and builds nothing. A *unit* is one such run. It is unstable. The Cargo book says there that `cargo metadata` "fundamentally cannot represent" these features. The older "build plan" is no longer in the list of unstable features.
- **Fixed versions:** [`--frozen`](https://doc.rust-lang.org/cargo/commands/cargo-build.html) is `--locked` and `--offline` together.

## 3. How others do it

- **Cargo** knows that its own answer is not enough for this purpose. `src/compiler/fingerprint/mod.rs` lists what counts for a rebuild and says: "Only a small part of the environment is captured." It compares *times* of files, not contents. For downloaded packages it checks nothing: they are "static, so there is no need to check anything". A vendored folder has checksums (`verify` in `src/sources/directory.rs`), but the [book](https://doc.rust-lang.org/cargo/reference/source-replacement.html) says: "It is not a security mechanism".
- **rustc** writes down what it really read: `write_out_deps` in `rustc_interface/src/passes.rs` lists each source file, each file of `include_str!`, and each variable that `env!` asked for.
- **rust-analyzer** has the same race and lives with it: "Cargo.toml could have been modified between `cargo metadata` and `cargo check`" (`project-model/src/build_dependencies.rs`).
- **[Bazel](https://bazel.build/basics/hermeticity)** calls a build *hermetic* if nothing outside of its declared inputs can change the result. Inputs are named by hash, tools too.
- **[Proof-carrying code](https://en.wikipedia.org/wiki/Proof-carrying_code):** the host publishes the policy and checks the proof itself. It never needs to trust who made the program. That is the division of J3.
- **[rustc builds itself](https://rustc-dev-guide.rust-lang.org/building/bootstrapping/what-bootstrapping-does.html)** in stages. An older, finished compiler builds the new one, and the new one has to give the same result again. **[Double-compiling](https://dwheeler.com/trusting-trust/)** finds a compiler that hides something, with a second, trusted compiler. Section 4.5 takes both ideas.

## 4. The rule for ploke

**One program, the gate, copies the child, judges the copy, builds the copy, and is the only one that starts Cargo.** The child, the parent's editable code and the agent have no part in it.

### 4.1 One way through (J4)

| | Step | "No" if |
|---|---|---|
| 1 | Copy all files of the child into a folder of the gate, with the SHA-256 of each | A symbolic link, a submodule, a path that leaves the folder |
| 2 | Compare the protected files with the list | One differs, is missing or is new |
| 3 | Work out the units of each order (4.2) from the copy | A unit that the list of units does not have |
| 4 | Refuse `unsafe` and the other forms | [design-clear](design-clear.md), section 4 |
| 5 | Read the code of these units and judge each piece | One is not clear |
| 6 | Hash the copy again, build it, `--frozen`, in a new target folder | rustc read a file or variable, or Cargo built a unit, that is not in the list |
| 7 | Hand out the program with its **ticket** | - |

A ticket holds the hashes of all inputs, of the gate and of the lists. The place that starts a child takes a ticket and no path. Only the gate can make one (a type with private fields, as `SurfaceRoots` is today).

**Every build takes this way:** the final one, that of the successor, and those that the agent asks for while it works. The agent's tool becomes a request to the gate. Otherwise hole 2 stays, and a perfect final check comes too late.

Step 6 looks at the `.d` files of rustc and the `compiler-artifact` messages of Cargo, which are stable. It comes after compiling and before the program starts. If it finds something, steps 1 to 5 had a fault: the loop stops and the owner is told.

### 4.2 What is built (I5)

An **order** is a fixed line in the gate: command, packages, targets, features, profile, platform. Today's loop has one: `ploke-eval`, its program, default features, `dev`. If the agent may run tests, each such command is one more order. The agent picks an order and writes none.

- **ploke works out the units itself**, with `Build` in `parser/expand/features.rs`. It has to take an order in place of `--workspace`. It asks no program, so the settings of a child can start none.
- **Cargo is the judge of that**, in tests and when a protected file changes, with `--unit-graph` (`RUSTC_BOOTSTRAP=1` for this one call). That test exists for the whole workspace. The gate does not ask Cargo about a child before step 2: Cargo starts `rustc` to ask for its `cfg`, and with it the wrapper that the settings name.
- **One graph for each order.** Features differ, so code differs. A child is clear if it is clear in each order that is run. This does not touch the parked question of several targets in one graph for search.
- **Which files and packages count inside of one build** is in [design-what-counts.md](design-what-counts.md).
- **Code in no order** (another package, a `cfg` that is off) gets the answer *not built*, never "clear". It may change freely, since nothing runs it. If an order is added later, it is judged then, from its first line. The report names such files, so that nobody takes them for checked.

### 4.3 Inputs that are not Rust code

| Input | Rule |
|---|---|
| `Cargo.toml`, `Cargo.lock` | Protected. Whether a child may add a package is open: [both answers](design-build-settings.md) |
| `.cargo/` in *any* folder, `rust-toolchain` with and without `.toml` | A file of that name outside the protected list is a refusal |
| `build.rs`, or another file that a manifest names as script | Protected; a new one is a refusal |
| Settings in folders above, in `$CARGO_HOME` | The copy lies where no folder above has any. `CARGO_HOME` is the gate's own, without a settings file |
| Environment | Emptied, then set from a short list in the gate. So no `RUSTFLAGS`, wrapper or `RUSTC_BOOTSTRAP` |
| Toolchain | Called by full path, not through rustup. Its hash is in the ticket |
| Downloaded packages | Unpacked by the gate from the `.crate` files, after comparing with the `checksum` in `Cargo.lock` (1,047 have one). The one package from git is fixed by its commit |
| `include!`, `include_str!`, `#[path]` | Part of the hashes. Leading out of the copy is a refusal. `include!` is code and is read as such |
| Target folder | New for each child. With an old one Cargo compares times and can keep code that is not the checked one. Compiled packages may be shared if only the gate can write them |
| Linker and system libraries | Trusted, by name |

### 4.4 Protected places (I3)

A **place** is a set of whole files, with the reason why it exists:

```toml
[[place]]
files  = ["crates/doors/src/save.rs"]
doors  = ["writes or deletes files"]     # only these kinds, all others stay forbidden here too
why    = "saves the database"
[[place.entry]]
path      = "doors::save::snapshot"
signature = "fn(&Database, Folder) -> Result<Saved, SaveError>"
promise   = "writes one file below the data folder, at most 2 GB"
test      = "save_stays_in_its_folder"
```

- **Files, not functions.** Whether a file changed is a question of hashes and needs no parser. Whether a *function* changed depends on every name that it uses. Today's trial list protects single functions in mixed files. These have to move into files of their own.
- **The declaration is protected** because it is part of the gate and not of the child. The gate never reads the copy in the child. A line that fits nothing, or fits twice, is an error, as today.
- **Protected code may use editable code only where the list says so.** Else a child changes what protected code *decides* without changing it: a harmless `fn is_allowed(..) -> bool { true }` reaches no door at all. Each such use is a line: "takes this result as hostile".

**What an entry point promises.** The gate checks the first two, and the owner judges the others once:
1. It gives no door back. Its result holds no `File`, `Child` or `Command`, no closure and no `dyn` that can use a door. All fields of the type are looked at.
2. It does not store code of the caller for later (a hook, a callback in a static), unless the line says so.
3. The caller cannot choose the program, the folder or free arguments. Types carry the choice: `Folder`, not `&str`.
4. It has a limit: number, size, time.
5. It takes all that it is given as hostile. A closure or `T: Trait` from the caller is allowed: that code is editable and was judged itself. It may still panic or never end.

**What happens to a child that changes protected code:** refused in step 2, always, and nothing of it is read. If the agent thinks that a change is needed, the refusal is kept as a proposal with its text. The owner looks at it outside of the loop. If it is accepted, it becomes the new start and not a child.

**How one would choose.** Not chosen here. A method that ends in numbers:
1. Run the check with nothing protected. List all *first steps* to a door, grouped by file and by kind.
2. Strike out each that fails the owner's question "could this stop the loop?" by having no reason to exist.
3. Make two or three cuts: many small places where the code is today; one package with all doors; one package for each kind.
4. Measure each cut: protected lines; number of entry points; pieces that stay forbidden; and **how many of the last 500 commits it would have refused**, which says how much freedom the loop loses.
5. Try the best on one kind (saving files) before all others are moved.

I expect one package for each kind to win, as private fields then keep doors in. That is a guess. Since `ploke-eval` will probably be rewritten, 1 to 4 can run now, and moving code has to wait.

### 4.5 Who judges, and how the judge gets better (J3)

"The parent judges the child" is not enough. The parser is editable, since improving it is the point of the loop. A child that spoils its parser passes, since a parser that sees less reaches no door. Then it becomes the parent, and *its* parser judges the next child. **So the judge is not the parent's code, but the approved gate:** a finished program, built from one named commit, outside of all folders of the loop. All generations use the same one. ploke's own parser goes on improving beside it and judges nothing.

This also answers "a stored graph made by another version": the gate has its own store, and only the gate reads it.

**To replace the gate**, outside of the loop:
1. The new one passes the old one like any child.
2. Both judge the same things: all programs that try to fool it, all children kept from earlier runs, the current ploke, and the new gate's own source. As in stage 3 of rustc, both answers have to be the same, or explained.
3. Each piece that becomes clear is confirmed by rustc's MIR or by the machine code. A door that is lost ends it.
4. A person says yes. The rest of the evidence is in [design-parser-as-checker](/docs/active/agents/2026-12-27_project-survey/design-parser-as-checker.md).

### 4.6 What this page needs from J2

That **compiling runs nothing of the child**: macros answer from the record, build scripts too, and a macro call without a record ends the build. The stand-ins and the record are protected files here. Their hashes are in the ticket, and the made code is read in step 5 like written code. Until J2 is built, compiling a child can run code of a changed macro package. So until then our four macro packages have to be protected as files.

### 4.7 From the stored graph (J1)

Today each run reads all files, because the trees of the bodies are gone once a package is stored. So **store what each body can run**, as one list for each body: place, one of the four answers, cause. No tree, and no verdict: a stored "clear" would be wrong as soon as a list changes. Cozo needs about 150 bytes for a row, so one value for each body and not one for each step.

- **Which stored rows count:** those made from the same file contents, by the same gate, with the same order, toolchain and record of packages. `is_crate_current` compares most of that already, and by content. One difference, and the package is read again. There is no third way, such as "old, but probably fine".
- **The stored graph is for speed and has no authority of its own.** While the agent works, its requests are answered from it. A child that is to become the next parent is read from its files again, and both answers have to be equal. rustc has the same test for its stored results (`incremental_verify_ich`). A difference stops the loop, since the store had a fault.
- **A refused child leaves nothing behind.** The gate works on a copy of its store, or takes the change back.

### 4.8 How a refusal looks

```rust
enum Refusal {
    Protected { file: PathBuf },
    BuildInput { file: PathBuf, why: InputRule },
    Unsafe { at: Place, form: UnsafeForm },
    Reaches { at: Place, door: String, way: Vec<Place> },
    Open { at: Place, cause: Cause, at_most: Option<Vec<String>> },
}
```

- **The place is the line to change:** the first wrong step in editable code, once, with the number of functions above it. Not 200 lines for one cause.
- **It says what would be right:** for `Reaches` the entry points of that kind, for `Open` what is missing ("the type of `x`; write it down"). `forbidden` and `can't tell` read differently, since the way out differs.
- An error in the gate is a refusal with its own text, and never a pass. If the *parent* gets one too, the loop stops.
- Refusals are kept where no child can write. **Worth a look by a person:** something that was refused with a door named, and passed in the next try. That is an honest repair or a new hole.

## 5. Where the existing pages disagree

| Question | Pages | Taken here |
|---|---|---|
| Whose check? | "The parent's" (gaps C1, box J3). `design-parser-as-checker` sees that a child's parser becomes the judge later | The approved gate, the same for all generations |
| Protected by file or by node of the graph? | `design-parser-as-checker`: files first. Trial list and vision: nodes | Files. The graph can only refuse |
| Does protected code need all that it uses protected? | Yes in `design-parser-as-checker`, rule 3. `design-check-reach` asks only about doors | Yes, or a line for each exception |
| Which settings? | Gaps R6: exactly those that are built. `builds.rs` in the tool: all that some build could have | Exactly, for each order |
| Steps stored? | `design-reach-tree`: no, about a million rows for one reader. `design-from-target`: keep by body, in one value | By body, in one value |
| How many `build.rs` of ours? | `design-parser-as-checker`, gaps B1: two | Three: `syn_parser` has one since then |
| Is `Cargo.toml` looked at? | Gaps B3, B4: "not looked at". `ploke-eval` compares it by hash | It is protected today, with the holes in section 1 |

## 6. Alternatives

- **Let Cargo or rustc decide what was built, and judge afterwards.** Exact and simple. It loses because macros and scripts have run by then. It stays as the judge in step 6.
- **Protect all of the parser and the database, and let the parent judge.** No second program. It loses because these packages are what the loop should improve, and the protected part would be the largest part of ploke.
- **Lock the folder instead of copying it** (another user, read-only). Needs the system, and says nothing about folders above, the environment or downloaded packages. Useful as an alarm behind the gate.
- **Mark places in the source**, `#[protected]`. Easy to read. It loses because the child writes the source.
- **A sandbox for the build** (Bazel, containers). It stops what we did not see. By the owner's rule it is an alarm: if it goes off, the gate had a hole.

## 7. What it must never do, and what stays open

**Never:** read a rule, a list or a record from the child. Start a program before step 2 is done. Judge one copy and build another. Pass because something could not be read. Offer a switch that turns it off.

**Open:** a fault in the gate itself that no test program shows. The linker and the system libraries. A process of an earlier child that still lives, runs as the same user and writes into the copy: hashing again in step 6 makes the time for that short, not zero. It can only exist if a door was open before.

## 8. Steps

| # | Step | Test that fails first |
|---|---|---|
| 1 | Close the holes in `build.rs`, `rust-toolchain` and `.cargo` in any folder, wherever the loop lives after the rewrite | A child with a new `crates/ploke-db/build.rs` is refused |
| 2 | Units for an order | The features and targets of `-p ploke-eval --bin ploke-eval` equal Cargo's `--unit-graph` |
| 3 | Copy, hashes, empty environment, build, comparison with `.d` files | A `RUSTC_WRAPPER` outside is not started. A file that changes after step 1 is not in the program. `include_str!("/etc/hostname")` is refused |
| 4 | Places as files with entries, promise 1 checked | An entry that returns a `File` is an error in the list |
| 5 | Steps of bodies stored | For a list of edits: the answer from the store equals the answer from the files, piece by piece |
| 6 | The gate as a program of its own, refusals as in 4.8 | A child whose parser forgets each `Command` is still refused, and so is its child |
| 7 | It only reports, for some hundred children | "Would have refused" is counted, and each case is read |
| 8 | It refuses | All programs that open a door, as children, through the whole way |

Step 1 waits for nothing. Step 8 waits for I6.

## 9. Cost

- **Measured before, on 4 cores:** first index of ploke 28.7 s and 1.75 GB; a new line 2.9 to 4.6 s; a new public function about 59 s, and work on that is under way; nothing changed 50 to 93 ms.
- **Guesses:** copy and hashes (2,219 files in the folders of code, 101 MB) below a second. Unpacking packages once for each `Cargo.lock`, some ten seconds. The second reading of a child that becomes parent costs about the 30 s of a first index, much less than its build.
- **A second program and a second store** beside ploke's own: another 1.75 GB while both index. On small machines one after the other.

## 10. To decide by the owner

1. **Is the judge one approved program that only you replace?** This page says yes. It means that improvements of the parser help the protection only when you say so. The other choice is that each parent judges with its own parser, which lets a spoiled parser judge its grandchildren.
2. **May the agent compile before its code is clear?** The page says no, as you did. The price: while code does not compile yet, the agent sees the gate's messages and not those of rustc. Once compiling runs nothing of the child (J2), `cargo check` alone could be allowed earlier, and programs and tests still not. That would be a looser rule than yours, so it is not built without your word.
3. **The places and entry points themselves**, after the numbers of section 4.4.
4. **Hole 2 today:** the agent's `cargo test` runs unjudged code. Should the tool be switched off in the loop until the gate exists?

# Code made by macros and build scripts: how the check can know it

Research, 2026-12-30, branch `wren/m-generated`. Nothing of ploke was changed. The tools are throwaway code in `2026-12-27_project-survey/tools/generated/`.
How rustc, Cargo and rust-analyzer do it was added on 2026-12-31.
"I measured" means: seen in a run on a build machine with rustc 1.101. "I expect" means: not tried.

## The answer

**It is not a limit.** It is one only for a design that never runs a macro and never reads what a macro made.

When a child is checked, both the macro and its input are fixed. So the check does not need to know everything a macro *could* make. It needs what the macro makes *here*, and a guarantee that nothing else gets into the build. That gives three steps:

1. **Ask once, in a sandbox.** Each macro is called with its input and the answer is written down. The sandbox is WebAssembly without imports: such a module can compute and nothing else. Whether it has imports is read from the file, before it runs, without judgement.
2. **Check the record.** The answer is Rust text. From here on it is read like code that somebody wrote.
3. **Build from the record only.** In the build, each macro is replaced by a small stand-in of ours. It computes nothing: it looks the input up and gives back the recorded answer. An input without a record ends the build. Build scripts get the same treatment.

Step 3 carries the safety. A macro may be hostile, may answer differently each time, and ploke may work out an input wrongly: code that was not checked still cannot get into this build. The worst result is a refused child. This holds as long as the stand-ins and the record are protected, and no code of ours starts another build beside it.

**Steps 1 and 2 are not finished.** For step 1 I compiled the six most used foreign macros for the sandbox and looked at their imports (none), but ran none of them there. In the trial the record came from a normal build. For step 2 the checker is missing.

**Tried on ploke itself**, with stable Rust:

| | |
|---|---|
| Built (`cargo check`, tests included) | all packages except `ploke-eval` and `ploke-walk-ui`, with all dependencies |
| Replaced by stand-ins | all 63 packages with procedural macros, and 92 of the 94 packages whose build script ran. The other two ran as usual: our own `ploke-transform`, and `graph_builder`, which comes from git |
| Macro calls answered from the record | 18,205, of them 7,481 in ploke's own packages |
| Calls or replaced scripts without an answer | **0** |
| Tests of `ploke-db` built this way | the same result for every test as with the real macros |
| Code that differs from a build with the real macros, in ploke's own packages | **0**, in 4.7 million lines of expanded code. What differs: line numbers inside log messages, layout, comments, and a hash of the source that our build script computes |

**"Modelling what the code does"** also works to a degree (way 2 below), and is the only way to say something about *every* input. For the check it is not needed, because the input is known.

**What this does not do:** it turns unknown code into known text. Whether the calls in that text can then be followed is the same open question as for written code (R1 to R3, R9 in `2026-12-30_protection-gaps.md`). That checker does not exist yet, so I could not run it on the recorded text.

## The ways compared

| | 1. Names: which words can the macro write? | 2. Templates: model the macro | **3. Record: ask, check, build from the record** | 4. Rules by hand, or no macros |
|---|---|---|---|---|
| How | Read the macro's source; collect every word it can write | Read the source; work out all shapes of its output, with holes for the input | As above | ploke knows what `Serialize` makes |
| Can it miss something? | Yes, unless every way to turn text into a name is followed, also through function values. My tool missed a planted one | The same, and shapes built piece by piece | No. A call without a record does not build | Yes, silently, with each new version, unless compared with way 3 |
| Harmless code refused | Nearly all: each of the 11 macro packages that ploke's own code calls "could" write a forbidden word | Less: 397 of 421 paths are visible in a template | None because of the macro | None |
| Works for macros the loop writes | Only for plain ones | Only for plain ones | Yes, any | No |
| Nightly, rustc, rust-analyzer | None | None | No nightly. rustc compiles each macro once for the sandbox, as it compiles the child anyway | None |
| Runs foreign code | No | No | Yes, where it can only compute | No |
| Needs | Following text through a whole program | The same, and a value analysis of `syn` and `quote` | A WebAssembly interpreter, about 100 lines of stand-ins, tables | Work for each macro and version |
| Says something about all inputs | Yes | Yes | No, only about the inputs that occur | Yes |

A fifth way, reading what rustc made after the build, is what I used as a judge. It is no candidate: it comes after the macros have run on the machine, and needs unstable output.

**I recommend way 3 for everything**, not a mix of exact rules for a few macros and a bound for the rest. The long tail costs it nothing extra: the same stand-in was put into all 63 packages, and answered for the 51 that are called. Way 4 is then only useful for speed or display, and can be compared with the record.

## What the macros are

`Cargo.lock`, for this platform: 903 packages, 822 without those for tests. **63 have procedural macros** (4 are ours), **104 have a build script** (2 are ours). 51 of the 63 are really called.

**ploke's own packages** (without `ploke-eval`, `ploke-walk-ui`) call 11 of them:

| Package | Calls | Makes its output by | Turns text into names |
|---|---|---|---|
| `serde_derive` 1.0.228 | 5,968 | about 270 templates | `__field{number}`, `__v{number}`, and paths that the user wrote in strings |
| `tokio-macros` 2.7.0 | 649 | templates around the function | `_{number}` |
| `clap_derive` 4.5.49 | 312 | templates | words from the user's attributes |
| `tracing-attributes` 0.1.31 | 232 | templates around the function | no |
| `thiserror-impl` 2.0.18 and 1.0.69 | 198 | templates | `__display_{field}` |
| `derive_test_helpers` (ours) | 80 | templates | `Expected{word}` |
| `async-trait` 0.1.88 | 34 | rewrites the function | `life{number}`, `__arg{number}` |
| `syn_parser_macros`, `ploke-db-derive` (ours), `proc-macro-error-attr` | 8 | templates | `{Type}Info` |

The calls count a file again when it is compiled again, for the tests of a library for example. That is why they are higher than your counts in the source (`tracing::instrument` 119). For `tokio::test` I have 544 built and 794 written, 213 of these in `ploke-eval`. In `ploke-eval` the source shows no procedural attribute or derive from another package. For these eleven I read the entry points and each place that makes a name from text, not every line.

**How all 63 work**, sorted by a search of the source for templates and for reading files:

| Kind | Packages |
|---|---|
| Mainly templates (`quote!`), four of them through a helper package | 51 |
| Templates, from a file that they read: `wayland-scanner`, `pest_derive`, `zbus-lockstep-macros` | 3 |
| Move or glue the caller's words: `paste`, `seq-macro`, `casey`, `indoc`, `rustversion`, `macro_rules_attribute`, `time-macros` | 7 |
| Text from the package's `Cargo.toml`: `document-features` | 1 |
| A random number: `const-random-macro` (not called here) | 1 |

**What the made code of ploke's own packages says:** in 7,481 calls it names only 402 different paths and 55 different methods, and mostly full paths, which need no types to follow. Of the 36 words for low-level functions that I looked for, two occur: `Command`, which is `clap::Command`, and `write`, which is the macro `write!`. That does not make it all harmless: `#[tokio::main]` and `#[tokio::test]` start a runtime, and a runtime with several threads starts threads. The record shows that openly, and the check has to refuse or allow it there.

**Build scripts**, the 92 foreign packages whose script ran, by what they left behind:

| Left behind | Packages | For the check |
|---|---|---|
| Nothing on this platform, or settings (`cfg`) only | 67 | Settings are an input for reading the code (R6) |
| Rust code | 16 | Read like written code. **`pulp` writes 117 KB with `global_asm!`**: assembly that nobody sees who reads only the package's sources |
| Data | 2 | Contents of `include_bytes!` and the like |
| A C library | 6: `aws-lc-sys`, `blake3`, `esaxx-rs`, `onig_sys`, `ring`, `sqlite3-src` | Stays trusted by name and hash (U2) |
| A link to a library of the system | 1: `openssl-sys` | The same |

Nine more of the 101 foreign scripts were not part of this build. Two of them, `blake2b-rs` (C code) and `sparse-merkle-tree`, belong to `ploke-eval`.

By a search for words in the 101 sources, about 55 start other programs or use a helper that does (`rustc`, a C compiler, `pkg-config`). Those cannot run in WebAssembly.

## How rustc, Cargo and rust-analyzer do it

Read on 2026-12-31 in rust-lang/rust (30 December), rust-analyzer in the same tree, and Cargo. **None of the three protects the machine.** All of them take compiled code as trusted.

| | Where it runs | What is restricted | What is kept | When it is asked again |
|---|---|---|---|---|
| **rustc**, macros | A library loaded into the compiler itself (`rustc_metadata/src/host_dylib.rs`, `libloading::Library::new`), in the same thread | Nothing: macros have "the same resources that the compiler has" ([Reference](https://doc.rust-lang.org/reference/procedural-macros.html)) | Nothing. With the unstable `-Zcache-proc-macros`, answers of derives; its help says "potentially unsound!" | At every compilation. With that flag: if the call, the input or the macro's own crate changed (`rustc_expand/src/proc_macro.rs`) |
| **rust-analyzer**, macros | Separate server processes, two by default | Nothing: it "assumes that all code is trusted" (`docs/book/src/security.md`) | All answers, in memory, never dropped, since "non-determinism breaks salsa in a very, very, very bad way" (`hir-expand/src/lib.rs`, `expand_proc_macro`) | If the input or the macro's library changed |
| **Cargo**, build scripts | An ordinary program (`compiler/custom_build.rs`) | Nothing. To write only into `OUT_DIR` is a request ([Cargo book](https://doc.rust-lang.org/cargo/reference/build-scripts.html)) | What it printed, and `OUT_DIR` | If the script, rustc or a file named by `rerun-if-changed` changed; if it names none, any file of the package |

- **A macro without end** hangs rustc, and blocks one server of rust-analyzer. Neither has a time limit.
- **Files and clock:** rustc's cache does not check whether a macro reads them; the source says it "can result in stale expansions".
- **WebAssembly:** the compiler team accepted macros as WebAssembly in August 2026 ([proposal 1017](https://github.com/rust-lang/compiler-team/issues/1017)), for better caching and equal answers. "Make any security guarantees" is listed as not a goal. The flag `-Zwasm-proc-macros` exists; the interpreter is still two open drafts ([wasmtime](https://github.com/rust-lang/rust/pull/157590), [wasmi](https://github.com/rust-lang/rust/pull/157709)).
- **Why they do not shut macros in:** some macros ask databases, and many build scripts start a C compiler, so a sandbox has to be a choice of the user ([rust-analyzer 14375](https://github.com/rust-lang/rust-analyzer/issues/14375), [project goal 108](https://github.com/rust-lang/rust-project-goals/issues/108)).

**What this changes in the design here**

1. **The key gets the hash of the compiled macro.** Name and folder are not enough: after an update of the macro, an old answer would still be found. It would have been checked, but it would be wrong. rustc has the same key (`crate_hash`).
2. **No interpreter of our own.** `wasmi` or `wasmtime`, as in rustc's drafts. The rule "no imports" stays ours: theirs gives the macro an interface to the system.
3. **Tokens go over as a flat tree with a table for the origin of each token,** as rust-analyzer sends them. That also carries the three marks of hygiene.
4. **Never ask twice** for the same input, as rust-analyzer. What a macro may ask back (text, line, path of a token) belongs to the recorded input.
5. **Build scripts do not fit into WebAssembly**, since they start other programs. They need a sandbox of the system or a machine of their own. `rerun-if-changed` is only a hint for us.
6. **`.cargo/config.toml` and `rust-toolchain.toml` can replace rustc itself**, so they are protected files.

"No record, no build" (step 3) exists in none of them. It is our own idea and has to be tested most.

## Way 1: names

Every word in a macro's output comes from its input, from a template, or was made from text. So: all words in templates and strings of the source, plus the places that turn text into names.

- **Measured:** 51 packages, 4.7 million words written. 27 packages wrote words that stand neither in the input nor in the source. For each of these 27 the tool had found at least one place that makes names from text. I did not match each word with its place, so this is no proof.
- **Too much:** read for its words alone, the source of 8 of the 11 packages in use has words such as `spawn`, `extern` or `env`. With its libraries all 11 do, since `syn` knows all of Rust's keywords. `syn_parser_macros` is worst: I count 115,714 words for it, nearly all of the forbidden ones among them.
- **How it breaks:** `let make = [Ident::new]; make[0](..)` is not a call of `Ident::new`, and my tool did not see it. Closing that needs the same following of function values as R3. A name from `format!("{:?}", Word::spawn)` is in no template and no string.

A name alone also says little: `write` is harmless in one path and a door in another.

## Way 2: templates

This is what the owner's words suggest, and there is published work on it: string analysis gives a grammar that contains every text a program can produce ([Christensen and others](https://cs.au.dk/~amoeller/papers/strings/)), abstract parsing checks such texts against a grammar ([Doh and others](https://link.springer.com/chapter/10.1007/978-3-642-03237-0_18)), and programs that make programs can be translated so that ordinary analysis applies ([Choi and others](https://wtchoi.github.io/paper/popl11.pdf)). I know these three from their summaries only.

- **Measured, first step only:** which paths and methods in the made code of ploke's own packages are visible in one template of the macro?

| | Visible, complete | Visible, with a hole | Template is only a hole | Not seen |
|---|---|---|---|---|
| 421 paths | 191 | 206 | 24 | 0 |
| 62 methods | 53 | - | - | 9 |

These are sums over the packages, so a path that two of them make counts twice (402 and 55 without that).

- Most of the 24 are paths that the user wrote into a string (`with = "serde_url"`). The rest is built piece by piece, such as `_serde::__private228::de::borrow_cow_str`: there each word is pushed alone.
- **How it breaks:** reversed text, a name glued from two halves in two macros, `if` on a file or the clock. Each has to end in "may be anything", so a macro of that kind is refused although it may be harmless.
- To be safe, it has to follow every value through the macro, `syn`, `quote` and the allocator. That is the same machinery as `ContentOf` in `2026-12-30_code-inside-functions.md`, and as large. If that is built for other reasons, this way comes nearly for free and can say: "this macro never makes a path to a door, whatever you give it".

An exact answer for every input is impossible in general: it would decide what any program does. A safe upper bound is possible, and is as coarse as described.

## Way 3: the record

### Why nothing slips through

- Whatever a macro makes reaches rustc through the function that rustc calls. In the build, that function is the stand-in. It can return a recorded answer or an error, and nothing else.
- So the made code in the build is a part of the record, and all of the record is checked. It does not matter how the record came about.
- The key is the whole input, compared in full and not only by hash, with the name of the macro and the folder of the calling package.

This is stronger than "run it in a sandbox and look", because a macro can behave in the sandbox and misbehave in the build. A real candidate is in our tree: `zbus-lockstep-macros` searches its files in the order of a `HashMap`, which is random. (I saw no different answers: 8,517 inputs in two builds.)

### Hygiene has to be written down

A made name carries a mark that says whose name it is. `run` can mean the macro's own variable or the caller's function, with the same letters. A record of text alone would be read wrongly.
Stable Rust offers exactly three marks: call site, mixed site, and "like this token of the input". **Measured:** in 13.5 million made tokens each one was one of these. `design-macros.md` plans a table with an origin for each token (`Written` or `Made`). It needs this mark as well.

### The attacks

Seven macros written to defeat the ways, `planted/evil`:

| Attack | Names | Templates (expected) | Record, measured |
|---|---|---|---|
| Name written backwards | Seen as "computed" | "May be anything" | The real words are in the record |
| `Ident::new` handed over as a value | **Missed** | Needs function values | In the record |
| Name from the name of a variant | Seen as "computed" | "May be anything" | In the record |
| Harmless when asked first, starts a program when asked again | Word seen | Both answers seen | The normal build **was fooled**. With the stand-in the first answer stayed |
| Two `run` with different hygiene | Not visible | Possible | Marks differ in the record |
| Half of the name from the caller, joined by a `macro_rules!` | Words seen | Needs both macros | In the record; ploke has to expand the `macro_rules!` |
| Starts a program while it runs | Not its question | Not its question | In the build it did not run. In the sandbox it could not |
| (Same macro, input that is not recorded) | - | - | Build refused |

### The sandbox

- **Measured:** `serde_derive`, `thiserror-impl` 2, `clap_derive`, `tokio-macros`, `tracing-attributes` and `async-trait` compile to WebAssembly on stable Rust, 1.1 to 1.7 MB each, with **0 imports**. They make 7,389 of ploke's own 7,481 calls. The planted macros also have 0 imports, although one calls `std::process::Command`: on this target `std` only returns an error. With a C function declared as an import, the import shows up, and the module is refused.
- This is a static check and not an outer limit: it covers `unsafe` code too, and is decided before anything runs. That fits "if a hypervisor could catch it, we should be catching it first". What has to be trusted is the interpreter. Endless loops and memory end at a limit in it.
- **Not run.** I only compiled them, since foreign macros were to run in normal builds only. As a substitute, I had each macro answer a second time during a normal build, with `proc-macro2`'s own tokens in place of rustc's: 12,378 of 12,499 answers were the same. 105 differ in a backslash before a quote in a text. 16 failed (`serde_derive`), most likely because in that test the input went over as text and lost its invisible brackets. So tokens have to be handed over as a tree.
- `watt` has done this for years: macros as WebAssembly, an interpreter "with zero dependencies", and "a macro's only possible interaction with the world is limited to consuming tokens and producing tokens" ([README](https://docs.rs/crate/watt/latest)). What it lacks is the record. rust-analyzer runs macros in a process of its own, to survive crashes and not as protection, and needs unstable parts of rustc ([its README](https://fuchsia.googlesource.com/third_party/github.com/rust-lang/rust-analyzer/+show/HEAD/crates/proc-macro-srv-cli/README.md)).
- The four packages that read a file get it handed in by ploke, as a part of the input.

### Where the input comes from

ploke has to know each input before the build. It expands `macro_rules!` already, so it can. **Measured with a quick tool:** of 3,269 different inputs in ploke's own packages, 2,943 (90%) come out word for word from the source file alone. The rest were made by other macros or have a `#[cfg]` inside. Here ploke's own expansion is needed. A wrong input costs a refusal.
Two forms have to count as equal, or harmless calls are refused (I ran into both): the text of a doc comment as `".."` or `r".."`, and invisible brackets, which rustc sometimes drops.

A macro may call others, so ask, expand and ask again until nothing is new. The same loop is needed for `macro_rules!`.

### Build scripts

The same stand-in idea. It worked for all 92 foreign ones that ran: each was replaced by a few lines that print the recorded lines and copy the recorded files.
They change only when `Cargo.lock`, the features, the target or rustc change. All of these are protected (B3, B4). So they are recorded **once for each of these, outside the loop**, and children never run one. A closed list says which lines are allowed: `rustc-cfg`, `rustc-check-cfg`, `rustc-env`, `rustc-link-lib`, `rustc-link-search` are all that occurred. `rustc-link-arg` did not occur and should be refused.
Cargo has a way to skip a script without tricks, but only for packages with a `links` entry ([Cargo book](https://doc.rust-lang.org/cargo/reference/build-scripts.html)).
Our own two scripts (`ploke-transform`, `ploke-eval`) hash source files, so they do have to run for each child. Better without a script: ploke computes the hash and hands it to the build.

**Another set of features is another build.** With the record of the whole workspace, `cargo test -p ploke-records` was refused, because the script of `serde_json` was called with other settings (I take it: other features, the key contains them). That is right, and it means: record exactly the build that is made (R6).

### Does it really run?

| | Real macros and scripts | Stand-ins only |
|---|---|---|
| `cargo check` of the workspace, tests included | builds | builds, nothing refused |
| `cargo test -p ploke-db` | 308 passed, 40 failed, 22 ignored | 308 passed, the same 40 failed, 22 ignored |
| `cargo test -p ploke-core` | not run for comparison | 18 passed |

The 40 failures have nothing to do with macros: most report that the backup databases are not on that machine. They still mean that this code was compared less than it could be.

**A build inside a test goes around all this.** A test of `ploke-db` writes a small crate `lamp` with a build script and calls `cargo` on it. That script ran, and no stand-in was asked. Such a build has to be stopped at the place that starts `cargo` (E1).

### Cost

| | |
|---|---|
| Time in all 18,205 calls, unoptimised native code | 8.6 to 8.9 s |
| Build with the real macros / with stand-ins | 2 min 45 to 2 min 53 / 2 min 47 to 3 min 01, on a machine with 4 cores. No gain, since the libraries that macros need were still compiled |
| Record of all calls, as plain text | 9,152 entries, 105 MB |
| Record of the build scripts | 41 MB, about two thirds of it compiled C |
| After an edit | Only calls whose input changed, or all calls of a macro that changed. I expect milliseconds |
| In the interpreter | Not measured. Slower than native code by a factor I do not know |
| To build | An interpreter (a new dependency or our own, **for the owner to decide**), a way to compile macros for it, the stand-ins (64 and 27 lines in the trial), the record in ploke's store, hygiene in the token table |

## What stays open

| | How large | What closes it |
|---|---|---|
| C code from build scripts | 6 packages, `blake2b-rs` with `ploke-eval`, and 1 link to the system | Not this. Fewer of them, or a process of their own (U2) |
| About 55 build scripts that start programs | Once for each change of `Cargo.lock` | Record them on a separate machine, look at the result once, pin it by hash |
| `ploke-eval`, `ploke-walk-ui` | 2 packages, not built here. By their source they use the same macros | The same trial with them |
| Following the calls in made code | All of it, as for written code | R1 to R3, R9 |
| The interpreter and the stand-ins | New trusted code | Small. Tests against rustc, and perhaps a proof for the stand-in |
| Macros that ask for their place in the file | None found by comparing answers. `tracing` uses it for line numbers only | The place becomes a part of the input |
| `cargo` started by our own code, as in the test above | By a text search at least 10 places outside `ploke-eval`, nearly all in tests | E1 |
| Line numbers in log messages of `#[instrument]` | Seen in 18 of 124 outputs, together with layout | The stand-in has to join two places; stable Rust cannot, so it takes the first |
| Stand-ins, tables, and the setting that puts them in | - | Protected code (C1, B3) |

## Not tried

- A foreign macro inside WebAssembly, and so its speed there. **This is the first thing to try**, with permission, because the design depends on it.
- Putting the stand-ins in by an official way (`[patch]` or a vendored folder). I changed files in a private copy of Cargo's registry.
- ploke's own expander as the source of the inputs.
- Any check of reach on the recorded code.
- The build and the tests of `ploke-eval` and `ploke-walk-ui`; the tests of the other packages with stand-ins, apart from `ploke-core` and `ploke-db`.
- The other platforms in `Cargo.lock`, and release builds.
- Way 2 beyond its first step.

## Tools

In `tools/generated/`, a workspace of its own:

- `inventory`: macro packages and build scripts in `cargo metadata`.
- `instrument`: wraps each entry function of a macro package so that a normal `cargo build` writes down inputs and outputs (`record.rs`), or replaces it by the stand-in (`standin.rs`). The same for build scripts (`script.rs`). The real macros ran only inside of `cargo` builds of the locked packages.
- `expansions`: `counts`, `names` (way 1), `shapes` (way 2), `inputs`, `tables` and `scripts` (way 3).
- `wasm.sh`, `imports`: macros as WebAssembly, and what they ask for.
- `planted`: the attacks.

Compared with `-Zunpretty=expanded,hygiene` (`RUSTC_BOOTSTRAP=1`, as a judge only): 124 outputs. 98 are the same, 18 differ in line numbers, layout, comments or the hash that our build script makes, and 8 are the macro packages themselves, whose code was taken out. Numbers that rustc gives to names in order of appearance were left out of the comparison, hygiene marks were not.

## Changes I suggest to the list of gaps

- **R5, B2:** closed by the record, once the sandbox runs. "Their output is read from the build" is not enough: a macro can answer differently next time.
- **B1:** the same, recorded outside the loop. "It gets one folder to write to" needs a limit from the system, for the scripts that start programs.
- **C2:** the stand-ins are this gap's answer for made code.

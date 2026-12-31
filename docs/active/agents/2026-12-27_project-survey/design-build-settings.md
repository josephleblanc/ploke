# Settings and new packages: what else decides a build

2026-12-31, corrected on the same day after two reviews (table at the end). Covers the part of **J2** that [generated code](/docs/active/agents/2026-12-30_generated-code.md) leaves out: settings files, environment, toolchain, `[patch]`, linker, and new packages. The gate that uses all this, and what decides the *start* of a program, is in [design-gate.md](design-gate.md).
**Built:** `ploke-eval` refuses a child that changes the root `.cargo/`, or a `Cargo.toml`, `Cargo.lock` or `rust-toolchain.toml` in any folder. **Not built:** the rest.
**Open:** whether a new package may be added at all is the owner's question. Section 5 describes both answers.

## 1. The question
```toml
# .cargo/config.toml, in the package or in any folder above it
[build]
rustc-wrapper = "./tools/fast"        # started in place of rustc, for every package
```

No line of Rust has changed, and every function is clear. Yet `tools/fast` runs at the first `cargo check`, and it can also give another program than the one that was judged. Four more lines of the same kind:

| Line | Effect |
|---|---|
| `[toolchain] path = "/tmp/x"` in `rust-toolchain.toml` | Another `cargo` and another `rustc` |
| `[patch.crates-io] serde = { path = "../s" }` | Another `serde`, also inside of all packages that use it. `config.toml` may hold it too |
| `[target.x86_64-unknown-linux-gnu.sqlite3] rustc-link-search = ["/tmp/x"]` | No build script runs for that library, and another C library is linked |
| `[profile.dev] debug-assertions = false` | Other code exists: all under `cfg(debug_assertions)` |

The first can be harm at once. In the other three the check answers for a program that is not built, so each can make a **wrong "clear"**.

## 2. How Cargo and Rust define it
- [Configuration](https://doc.rust-lang.org/cargo/reference/config.html): Cargo merges `.cargo/config.toml` (or `config`) of the current folder, of all folders above, and of `$CARGO_HOME`. A file can `include` others. `--config` and variables `CARGO_...` go before the files. `[env]` is set for every program that Cargo starts.
- [`[patch]`](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html) replaces a package for the whole graph. [`[source]`](https://doc.rust-lang.org/cargo/reference/source-replacement.html) says where packages come from.
- [rustup](https://rust-lang.github.io/rustup/overrides.html): a toolchain file may name an absolute `path`.
- [Features](https://doc.rust-lang.org/cargo/reference/resolver.html) of a package are "the union of all features enabled" by those that use it. So one new line in one manifest can change the code of *another* package whose files are all the same.
- **`Cargo.lock`** is made as if all features of all members were on, and for all platforms (same page). It says what *could* be used.

## 3. How others do it
- **Cargo** looks for `rustc` in this order: `RUSTC`, the settings, the folder of rustup, then the bare name in `PATH` (`get_tool`, `src/context/mod.rs`). It takes a file `build.rs`, `src/main.rs` or `src/bin/*.rs` that no manifest names (`normalize_build`, `inferred_bins`, `src/workspace/parser/targets.rs`). It compares the checksum of a package when it downloads it, and not the unpacked files later. An unknown setting is at most a warning.
- **Cargo with a folder of packages** (what `cargo vendor` makes): each package has a `.cargo-checksum.json` with the checksum for `Cargo.lock` and a hash for each file. Cargo takes the first as it is and compares the files with the second before it compiles (`load_packages` and `verify`, `src/sources/directory.rs`).
- **rust-analyzer** names the danger and trusts: "`.cargo/config` can override `rustc` with an arbitrary executable" ([its page](https://rust-analyzer.github.io/book/security.html)). It takes settings of the *editor* from the project's folder as well.
- **[cargo vet](https://mozilla.github.io/cargo-vet/how-it-works.html)** refuses new packages that nobody has audited. What was there at the start is on a list of "exemptions".
- **[Bazel](https://bazel.build/basics/hermeticity)** pins the tools as inputs, like sources.

## 4. The rule for settings
**A setting comes from the gate, or it does not exist.** The gate writes down all of what Cargo may see, and starts it where nothing else can be found. A list of *forbidden* settings would lose: Cargo gets new keys with each release, and one that we do not know would pass.

| Where a setting can come from | What the gate does |
|---|---|
| Files in the child: `.cargo/`, `rust-toolchain` with and without `.toml`, settings of an editor | Refused in every folder, unless on the list with its hash. This follows from the rule of the gate, 4.3: what no order reads may not change |
| Folders above, `$CARGO_HOME` | They belong to the gate's user and have no such file *while Cargo runs*. Cargo has a stop for this search inside, and I found no stable way to set it |
| Variables | Emptied, then a short list: `RUSTC` and `RUSTDOC` by full path, `RUSTC_WRAPPER` is the gate, `CARGO_HOME`, `PATH` with the linker only |
| Command line | The fixed order of the gate |
| `[patch]`, `[replace]`, `[profile]`, `[workspace.lints]`, `resolver` in the root manifest | Part of `Cargo.toml`, so protected. The one `[patch]` of today, `graph_builder` from git, stays with its commit |
| `[env]` | None. The approved file has none, and `LD_PRELOAD` or `LIBRARY_PATH` there is as strong as a wrapper |
| Other keys of the approved `config.toml` | Read by ploke, since they decide `cfg`. A key that ploke does not know is an error |
| Linker, system libraries | By full path. Trusted, by name |

**The toolchain is a folder, not a program.** `rustc` itself has 0.6 MB; the compiler is `librustc_driver-*.so` with 163 MB, and what gets into ploke is the compiled `std` in `lib/rustlib/<target>/lib/`. The check reads `std` from the text in `rust-src`. If text and library do not belong together, every answer through `std` is about another library. So:
1. The gate's toolchain is unpacked from the archives of one release, `rust-src` included, after comparing each with the SHA-256 in the [list of the release](https://static.rust-lang.org/dist/channel-rust-1.101.0.toml).
2. The hash in the ticket is over *all* files of the folder (here 222, 689 MB, without `rust-src`). The folder belongs to the gate's user, so this is done once at its start.

**Downloaded packages, as a step of its own** (it was a contradiction before: "equal to the checksum", and yet with stand-ins inside):
1. Unpack each `.crate` and compare it with the checksum in `Cargo.lock`. The package from git has none, so the gate keeps a hash of its content.
2. Exchange build scripts and macro packages for the stand-ins of [generated code](/docs/active/agents/2026-12-30_generated-code.md).
3. Write `.cargo-checksum.json`: the *old* checksum for the package, the *new* hashes for the files. Point the gate's settings to this folder with `[source]`.
4. The ticket has the hashes before and after.

Then Cargo itself compares the exchanged files, and `Cargo.lock` and `--frozen` stay as they are. The book says that Cargo assumes "exactly the same" code here; we depart from that on purpose. *By reading Cargo's source this works; nobody has tried it.* I expect that the folder needs all locked packages, also those for other systems.
The record that a stand-in reads differs for each child. It is an input of that child, with its hash in the ticket. The way to it is a fixed setting.

**What is certain:** apart from the record, the settings are the same for all children, so they are judged once. **They are compared at each build:** the gate sees each command line of rustc and its environment before rustc starts ([gate](design-gate.md), 4.2). A new version of Cargo can read from a new place, so a change of the toolchain asks for this table again.

**This matters today.** On this machine the home folder has a `config.toml` with profiles, and a login script sets a `CARGO_PROFILE_...` variable that goes before it. The loop starts Cargo without emptying anything (`c2.rs`, `prototype1_process.rs`), so its programs depend on both.

## 5. New packages: both answers
### Answer A: a child may not add any
`Cargo.toml` and `Cargo.lock` of all packages are equal to the approved ones, byte for byte, and Cargo runs with `--frozen`.

- **It fixes the list of packages and their features:** no new macros from outside, no new C code, no `[patch]`.
- **It does not fix the targets.** Cargo finds a new `build.rs` or `src/bin/x.rs` by its name. They are worked out for each child, and the gate refuses what is not in the plan.
- **It does not fix the answers about outside packages.** `sort()` runs our `cmp`, a `dyn` gets one more target, a macro gets a new input. "As the caller says" and open lists are asked again for each child.
- **It costs:** no new library, no split of a package of ours, not even a package that `Cargo.lock` has already. Of the 1,343 newest commits that change code of ploke, 114 touch a manifest or the lock file: **8.5%**.
- **Way out:** the refusal is kept as a proposal: name, version, reason. The owner adds it outside of the loop.
- **Said openly:** the 1,047 packages from crates.io were read by nobody, and their `unsafe` is trusted. cargo vet would call our whole list "exemptions".

### Answer B: a child may add one, and the gate judges it
All of this has to hold, else it is refused:

| # | Condition | Why |
|---|---|---|
| 1 | The child gives **name and version, no more**. The gate makes the lines in `Cargo.lock` itself from the index: from crates.io, with checksum, not withdrawn, not younger than some weeks | A version that is in `Cargo.lock` already passes Cargo's own checks for withdrawn and very new versions (`should_allow`, `src/resolver/version_prefs.rs`). So the child must not write there |
| 2 | Only added lines: no other package changes its version | Else a whole new graph has to be judged |
| 3 | Everything that comes with it passes the same | One name can bring thirty |
| 4 | The plan is worked out again, and each package with *other features* is judged again. **If a protected package gets other features, it is a refusal** | Its files are the same and its code is not |
| 5 | No build script, also no new *features* for a package that has one. A macro package only through the record | A script sees each feature as `CARGO_FEATURE_..`, so its record no longer fits, and scripts are recorded outside of the loop |
| 6 | No C code and no `links` | Nobody can read it (U2) |
| 7 | Its code is read down to the bottom, as in H1 and H2, with the same three answers. If it has `unsafe`, a person has audited **this version** (cargo vet's `safe-to-deploy` asks for that), beside the reading and not in its place | We trust `unsafe` in packages because the owner approved these versions. Nobody approved this one |
| 8 | Its new impls are counted for the types of all others | A new impl can become one more target of a `dyn` call |
| 9 | The gate downloads it, outside of the child's run | The loop has no network. A name that resembles a known one is an attack that no analysis sees. The age in line 1 helps a little |

- **It gains:** at most those 8.5% of edits, and the same answers for a new version of an old package.
- **It costs:** H1, H2 and J2 have to be complete first. Line 7 then refuses most packages: by a text search, 116 of our 493 have none of the words for files, processes, network, threads, C or `unsafe` ([design-from-target](/docs/active/agents/2026-12-27_project-survey/design-from-target.md)).

### Between the two: only what is built already
A child may let one of our packages use another, or start a new package of ours. **"Known" is a unit of an approved order with the same features, not a line in `Cargo.lock`.** Of the lock file, 236 packages are not even on the disk, since no build here uses them ([package records](design-package-records.md)). To use one of those is new code and falls under answer B, all lines.

`Cargo.toml` is then *compared by meaning*: only `[dependencies]` of a member may differ, and only by such names. The gate writes the lines for `Cargo.lock`. Lines 2, 4, 5 and 8 hold too, so an edit that turns on a feature of a package with a build script goes to the owner.

**Recommended:** A now. Before the step between is built, count how many of the 114 commits it would have let through; I expect the smaller part. B only after H1, H2 and J2, if you still want it.

## 6. Form
- `Settings { config: Hash, lock: Hash, manifests: Vec<(PathBuf, Hash)>, tools: Vec<(PathBuf, Hash)>, packages: Vec<Unpacked>, env: BTreeMap<String, String> }` with `Unpacked { package, before: Hash, after: Hash }`. A part of the ticket, made once and compared for each child.
- For answer A nothing is stored in the graph, and no names, types or calls are needed: it runs before the code is read.
- For the other answers a package that is new or has other features gets its record again, with the key of the gate, 4.8.
- After an edit of Rust code nothing here is done again except comparing hashes and command lines.

## 7. Alternatives
- **Read the settings and refuse the bad keys.** Keeps the files editable. It loses as a list of what is forbidden always does.
- **`cargo vendor` into the repository.** Hundreds of MB of foreign code in the child's folder, where it has to be protected again. The gate has the same folder outside.
- **Exchange files in Cargo's own cache,** as in the first trial. Works because Cargo does not look, so a careful Cargo would end it.
- **`[patch]` for each stand-in.** The official way, but it changes `Cargo.lock`.
- **Trust an audit alone.** It says that a person has read the package, not what it reaches.
- **A sandbox during the build.** An alarm, not the protection.

## 8. What it must never do
Take a setting from the child, also "only for speed". Take lines of `Cargo.lock` that the child wrote. Go on with a key it does not know. Take "the files are the same" for "the code is the same" when features differ. Take "in the lock file" for "judged".

**Stays open:** the linker, system libraries and the C code of approved packages. A name chosen to deceive, under answer B.

## 9. Steps
| # | Step | Test that fails first |
|---|---|---|
| 1 | Refuse settings files in any folder | A child with `crates/ploke-db/.cargo/config.toml`, with `.cargo/config`, with `rust-toolchain`: three refusals |
| 2 | Own `CARGO_HOME`, empty environment, full paths, whole toolchain | With `RUSTC_WRAPPER` outside and a `config.toml` in the home folder, a wrapper that writes a file is never started. A changed byte in a `.rlib` of `std` is found. A `rustc` beside the linker is not used |
| 3 | Judge: the **list of all rustc runs**, each with command line and environment | It is the same with and without outside `RUSTFLAGS`, `[env]`, linker, profile and `[target.*]`. (The unit graph shows none of the first three) |
| 4 | Packages in a folder with new hashes | Builds with `--frozen`; a file changed after that ends the build |
| 5 | Answer A | A changed `Cargo.lock`, a `[patch]`, a new `[dependencies]` line, a `[profile]`: four refusals, each with its own text |
| 6 | Only with your word: known packages | A feature of a *protected* package turned on through another manifest; a package that only the lock file has; a feature of a package with a script: three refusals |
| 7 | Only with your word: new packages | Planted packages, one for each line of the table. A withdrawn version with a right checksum |

## 10. Cost
Guesses: hashes of some 30 manifests and settings files, a few milliseconds for each child. The toolchain a few seconds at each start of the gate. An own `CARGO_HOME` and unpacked folder need the 1,078 locked packages once more on disk. The first build with other settings compiles all packages again. For answer B: a record for each new package, plus the download.

## 11. To decide by the owner
**May the loop add packages?** (the rest of question 29) (a) No: only you do. That refuses about one in twelve of the edits that ploke's past shows. (b) It may connect packages that are already part of the program, and make new ones of ours. (c) It may also bring new ones from crates.io, under the nine conditions; then code that no person has looked at becomes part of ploke. *I advise (a) now.* What changed since you got the question: (b) gains less than I said, since a package that is only in the lock file is new code, and one with a build script cannot get new features.

## Review
[First](reviews/design-build-settings.md) and [second](reviews/design-gate-2.md) review.

| Finding | Answer | Where |
|---|---|---|
| 1 "Between" brings in unjudged code | Right. "Known" is a unit of an approved order | 5, between |
| 2 New features need a new record of the script | Right. To the owner. The gain is to be counted first | 5, line 5 |
| 3 Which files are the toolchain; `rustc` in `PATH` | Right, both | 4 |
| 4 Step 3 is blind | Right. Command lines, seen by the gate | 4, 9 |
| 5 Stand-ins against two sentences | Right. Written as a step | 4 |
| 6 Answer A does not close scripts nor keep answers | Right | 5, A |
| 7 `[env]`; folders above; git package; the start; name in each folder | Right, all five. The start is on the gate's page | 4, head |
| 2nd, 4 The child writes `Cargo.lock` | Right | 5, line 1 |
| 2nd, 5 `RUSTC_BOOTSTRAP` | Right. Not in the list of variables | 4; gate, 7 |
| Contradictions, all six | Gone: 1, 6, 5, 5, 1, 3 above in this order | |
| Departure "unclear": exchanged files | Settled by reading `directory.rs`: a folder with the old checksum and new file hashes. Needs a trial | 4, 9 |
| Departures to change: lock file as "used", unit graph as proof | Changed | 5, 9 |
| Departures kept: one set of settings, unknown key an error, full path, manifests equal | Kept | 4, 5 |
| rust-analyzer: editor settings in the folder | Added | 4 |
| cargo vet: nobody has read the packages | Said | 5, A |
| 2nd: an audit for packages with `unsafe` | Added, beside the reading | 5, line 7 |

# Settings and new packages: what else decides a build

2026-12-31. Covers the part of **J2** that [generated code](/docs/active/agents/2026-12-30_generated-code.md) leaves out: settings files, environment, toolchain, `[patch]`, linker, and new packages. Macros and build scripts are on that page. The gate that uses all this is in [design-gate.md](design-gate.md).
**Built:** `ploke-eval` refuses a child that changes the root `.cargo/`, `Cargo.toml`, `Cargo.lock` or `rust-toolchain.toml`. **Not built:** the rest.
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
| `[patch.crates-io] serde = { path = "../s" }` | Another `serde`, also inside of all packages that use it. `Cargo.toml` can stay as it is, since `config.toml` may hold it too |
| `[target.x86_64-unknown-linux-gnu.sqlite3] rustc-link-search = ["/tmp/x"]` | No build script runs for that library, and another C library is linked |
| `[profile.dev] debug-assertions = false` | Other code exists: all under `cfg(debug_assertions)` |

The first can be harm at once. In the other three the check answers for a program that is not built, so each can make a **wrong "clear"**.

## 2. How Cargo and Rust define it

- [Configuration](https://doc.rust-lang.org/cargo/reference/config.html): Cargo merges `.cargo/config.toml` (or `config`) of the current folder, of all folders above, and of `$CARGO_HOME`. A file can `include` others. `--config` and variables `CARGO_...` go before the files.
- [`[patch]`](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html) replaces a package for the whole graph, "transitively". `paths` does so too, in `config.toml` only. [`[source]`](https://doc.rust-lang.org/cargo/reference/source-replacement.html) says where packages come from.
- [rustup](https://rust-lang.github.io/rustup/overrides.html): a toolchain file may name an absolute `path`.
- [Features](https://doc.rust-lang.org/cargo/reference/resolver.html) of a package are "the union of all features enabled" by those that use it. So one new line in one manifest can change the code of *another* package whose files are all the same.

## 3. How others do it

- **rust-analyzer** names the danger and trusts: "`.cargo/config` can override `rustc` with an arbitrary executable", the same for `rust-toolchain.toml` ([its page](https://rust-analyzer.github.io/book/security.html)). It "assumes that all code is trusted".
- **Cargo** compares the checksum of a package when it downloads it (`finish_download`, `src/sources/registry/download.rs`), and refuses if a checksum "changed between lock files" (`src/resolver/resolve.rs`). It does not look at the unpacked files again. It takes one step against settings: a build script may not set `RUSTC_BOOTSTRAP` (`src/compiler/custom_build.rs`).
- **[cargo vet](https://mozilla.github.io/cargo-vet/how-it-works.html)** refuses a change whose new packages nobody has audited. People from trusted organizations are the judges, version by version. What was there at the start is on a list of exemptions.
- **[Bazel](https://bazel.build/basics/hermeticity)** pins the tools as inputs, like sources.

## 4. The rule for settings

**A setting comes from the gate, or it does not exist.** The gate writes down the whole of what Cargo may see, and starts it where nothing else can be found. A list of *forbidden* settings would lose: Cargo gets new keys with each release, and one that we do not know would pass.

| Where a setting can come from | What the gate does |
|---|---|
| Files in the child: `.cargo/`, `config.toml` in it, `rust-toolchain`, `rust-toolchain.toml` | Refused in every folder, unless it is on the list with its hash. That includes files that `include` names |
| Folders above, `$CARGO_HOME` | The copy lies in a folder without such files above. `CARGO_HOME` is the gate's own |
| Variables: `RUSTC`, `RUSTC_WRAPPER`, `RUSTFLAGS`, `CARGO_*`, `RUSTUP_TOOLCHAIN`, `PATH` and all others | Emptied, then a short list with fixed values. `PATH` leads only to the linker |
| Command line | The fixed order of the gate. The agent picks an order and writes no argument |
| `[patch]`, `[replace]`, `[profile]`, `[workspace.lints]`, `resolver` in the root manifest | Part of `Cargo.toml`, so protected. The one `[patch]` of today, `graph_builder` from git, stays with its commit |
| `[env]`, linker, `[target.*]` in the approved `config.toml` | Read by ploke as part of the settings, since they decide `cfg` and `env!`. A key that ploke does not know is an error |
| Toolchain and linker | By full path, with their hash in the ticket. Trusted, by name |

**What is certain:** with these rules the settings are the same for all children, so they are judged once, by the owner. **What is open:** nothing about a single child. A new version of Cargo can read from a new place, so a change of the toolchain asks for this table again.

**This matters today.** On this machine the home folder has a `config.toml` with profiles, and a login script sets a `CARGO_PROFILE_...` variable that goes before it. The loop starts Cargo without emptying anything (`c2.rs`, `prototype1_process.rs`), so its programs depend on both.

**The approved `config.toml` of ploke** has an alias, one flag for WebAssembly and a profile. None of them names a program, except that the alias starts `xtask`.

## 5. New packages: both answers

### Answer A: a child may not add any

`Cargo.toml` and `Cargo.lock` of all packages are equal to the approved ones, byte for byte, and Cargo runs with `--frozen`.

- **It closes at once:** new build scripts, new macros, new C code, other features, `[patch]`. Everything about outside packages stays as it was judged.
- **It costs:** the agent cannot use a library that is not there, and cannot split a package of ours or move code into a new one. It cannot even use a package that is in `Cargo.lock` already, from a member that does not name it.
- **Way out:** the refusal is kept as a proposal: name, version, reason. The owner adds it outside of the loop, and it becomes part of the new start.

### Answer B: a child may add one, and the gate judges it

All of this has to hold, else it is refused:

| # | Condition | Why |
|---|---|---|
| 1 | From crates.io, one exact version, with a checksum in `Cargo.lock`. No git, no path outside, no `[patch]` | What is judged is what is built |
| 2 | Only added lines: no other package changes its version | Else a whole new graph has to be judged |
| 3 | Everything that comes with it passes the same, not only the package that was named | One name can bring thirty |
| 4 | The units of each order are worked out again, and each package with *other features* is judged again, protected ones too | Its files are the same and its code is not. The hash of a protected place does not see that. **If a protected package gets other features, it is a refusal** |
| 5 | No build script. A macro package only through the record of [generated code](/docs/active/agents/2026-12-30_generated-code.md) | Both run during the build. A script has to be recorded outside of the loop |
| 6 | No C code and no `links` | Nobody can read it (U2) |
| 7 | Its code is read down to the bottom, as in H1 and H2, with the same three answers. **`unsafe` inside is open** | We refuse `unsafe` in our own code, and trust it in packages because the owner approved these versions. Nobody approved this one |
| 8 | Its new impls are counted for the types of all others | A new impl can become one more target of a `dyn` call or change a choice between impls |
| 9 | It is downloaded by the gate, outside of the child's run | The loop has no network. The name is chosen by the agent: a name that resembles a known one is an attack that no analysis sees |

- **It gains:** real freedom, and ploke would need these answers for a new version of an old package too.
- **It costs:** H1, H2 and J2 have to be complete first. Line 7 then refuses most packages: by a text search, 116 of our 493 have none of the words for files, processes, network, threads, C or `unsafe` ([design-from-target](/docs/active/agents/2026-12-27_project-survey/design-from-target.md)). Line 9 has no proof at all.

### Between the two: only what is known already

A child may let one of our packages use another of ours, or an outside package that `Cargo.lock` has, or start a new package of ours. No new code from outside comes in. Lines 2, 4, 5 and 8 are still needed, and `Cargo.toml` is then *compared by meaning*: only `[dependencies]` of a member may differ, and only by such a name.

**Recommended:** A now. The step between when units for an order are built (step 2 in [design-gate](design-gate.md)), since moving code between our packages is what the loop may need soonest. B only after H1, H2 and J2, if you still want it. Each step loosens a rule, so none comes without your word.

## 6. Form

- `Settings { config: Hash, lock: Hash, manifests: Vec<(PathBuf, Hash)>, toolchain: Hash, env: BTreeMap<String, String> }` is a part of the ticket. It is made once and compared for each child.
- For answer A nothing is stored in the graph, and no names, types or calls are needed: it runs before the code is read, as step 2 of the gate.
- For the other answers a package that is new or has other features gets its record again (key: version, features, target, toolchain, as in [package records](/docs/active/agents/2026-12-27_project-survey/design-package-records.md)).
- After an edit of Rust code nothing here is done again except comparing hashes.

## 7. Alternatives

- **Read the settings and refuse the bad keys.** Keeps the files editable. It loses as a list of what is forbidden always does: `[target.<tuple>.<links>]` is a key that few would think of.
- **`cargo vendor`**, all packages in the repository. Then the gate's own hashes cover them. It is simple and brings hundreds of MB of foreign code into the child's folder, where it has to be protected again. The gate's own unpacked copy does the same outside.
- **Trust an audit by others** (cargo vet). Good as one more reason for the owner. It says that a person has read it, not what it reaches.
- **A sandbox during the build.** An alarm, not the protection.

## 8. What it must never do

Take a setting from the child, also "only for speed". Let Cargo write `Cargo.lock`. Go on with a key it does not know. Take "the files are the same" for "the code is the same" when features differ.

**Stays open:** the linker, system libraries and the C code of approved packages. A name chosen to deceive, under answer B.

## 9. Steps

| # | Step | Test that fails first |
|---|---|---|
| 1 | Refuse settings files in any folder | A child with `crates/ploke-db/.cargo/config.toml`, with `.cargo/config`, with `rust-toolchain`: three refusals |
| 2 | Own `CARGO_HOME`, empty environment, full paths | With `RUSTC_WRAPPER` set outside, and with a `config.toml` in the folder above and in the home folder, a wrapper that writes a file is never started |
| 3 | Judge: compare with Cargo | The unit graph and the features in the `compiler-artifact` messages are the same with and without these outside settings |
| 4 | Answer A | A changed `Cargo.lock`, a `[patch]`, a new `[dependencies]` line, a `[profile]`: four refusals, each with its own text |
| 5 | Only with your word: known packages | A child that turns on a feature of a *protected* package through another manifest is refused, though no protected file changed |
| 6 | Only with your word: new packages | Planted packages, one for each line of the table, are refused |

## 10. Cost

Guesses: hashes of some 30 manifests and settings files, a few milliseconds for each child. An own `CARGO_HOME` needs the downloads of 1,078 locked packages once more on disk. The first build with other settings compiles all packages again. For answer B: reading a new package takes what a record takes, plus the download.

## 11. To decide by the owner

**May the loop add packages?** (a) No: only you do. (b) It may connect packages that are there already, and make new ones of ours. (c) It may also bring new ones from crates.io, under the nine conditions. This page recommends (a) now and (b) once ploke works out features for each build. (c) means that code which no person has looked at becomes part of ploke.

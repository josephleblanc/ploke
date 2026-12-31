# Review of design-build-settings.md

## 1. In short
The main rule is right and stronger than anything in Cargo, rustup or rust-analyzer: a setting comes from the gate or does not exist. Answer A is the right start.
Four things have to change before it is built further. "Between the two" says that no new code from outside comes in, and that is wrong. "The toolchain" has to be a list of files, and Cargo has to be told where `rustc` is. The comparison with Cargo in step 3 cannot see most of the settings that the page is about. And the stand-ins for macros do not fit to "settings are the same for all children" and "packages equal their checksum".

## 2. Findings

**1. "Between the two" brings in code that nobody judged. Wrong "clear". Read in our own numbers and the Cargo book.**
The page allows "an outside package that `Cargo.lock` has" and says: "No new code from outside comes in". But `Cargo.lock` is made "as-if all features of all workspace members are enabled" (Cargo book, resolver), for all platforms. `design-package-records` counts 236 packages of our lock file whose source is not even on the disk, "since this build does not use them", such as `block2` and `clipboard-win`. More are used by another member or by tests only.
*Case:* `ploke-db` gets a line for a package that only `ploke-egui` used. It is in the lock file with its checksum. For the order `-p ploke-eval` it is new code, perhaps with a build script, C code and `unsafe`. The page asks for conditions 2, 4, 5 and 8 only. Missing are **3** (all that comes with it), **6** (C code) and **7** (read to the bottom).
*Rule:* "known" does not mean "in the lock file", but **"a unit of an approved order, with the same features"**. Everything else is a new package and falls under answer B.

**2. New features need a new record of the build script, and that is only made outside of the loop. Order. Read in the pages.**
A build script sees each feature as `CARGO_FEATURE_..` (Cargo book, features). `2026-12-30_generated-code.md` has the features in the key and records scripts "outside the loop". So in the step between, a line that turns on a feature of `serde_json` leaves its script without a record, and the build ends. Condition 4 speaks only of reading the package again.
*Rule:* an edit that changes the features of a package with a script goes to the owner, as a proposal. Then the step between works only for packages whose features stay the same or that have no script. That is a smaller gain than the page promises; count it before building it.

**3. "Toolchain by full path, with its hash" does not say what is hashed, and `cargo` by full path does not find `rustc`. Another compiler or another library: wrong "clear". Read in the code.**
- `get_tool` in Cargo's `context/mod.rs` takes `RUSTC`, then the settings, then, if rustup is in play, its folder, and else the bare name `rustc` from `PATH`. The page's `PATH` "leads only to the linker". So the build fails, or it takes a `rustc` that lies beside `cc`. The same for `rustdoc`.
- A hash of the two programs says little: `rustc` is a small program, and the compiler is `librustc_driver-*.so`. What is linked into ploke is `lib/rustlib/<target>/lib/*.rlib`, already compiled.
- ploke judges `std` by the text in `rust-src`, and the program contains the compiled `std`. If the two do not belong together, every answer that goes through `std` is about another library. Nothing on the page ties them.

*Rule:* `RUSTC` and `RUSTDOC` are set by full path. The hash is over **all files of the toolchain's folder**, compared once with the release from outside, `rust-src` included. The folder is one that the loop cannot write.

**4. Step 3 cannot see what it is a test for. Wrong "clear" that the test lets pass. Read in the code.**
It compares "the unit graph and the features in the `compiler-artifact` messages". `SerializedUnit` in `compiler/unit_graph.rs` has package, target, profile, platform, mode, features and dependencies. `Artifact` in `util/machine_message.rs` has less. Neither has `RUSTFLAGS`, `--cfg` from settings, linker, `[env]`, wrapper, or the override of a script by `[target.<tuple>.<links>]`. The wrapper and the other toolchain, the first two examples of the page, change none of these fields.
*Rule:* compare the **whole command line and environment of each rustc run**. The gate can see them if it is itself the `RUSTC_WRAPPER`, as Cackle does it. The test is then: the list of runs is the same with and without the outside settings. The page has only the one test, that a wrapper outside is not started.

**5. The stand-ins break two sentences of this page and of the gate. Contradiction. Read in the pages.**
"The settings are the same for all children, so they are judged once", and a package is unpacked "after comparing with the checksum". But J2 needs our own stand-in in the place of 63 macro packages and 92 build scripts.
- With `[patch]`, `Cargo.lock` changes, and `--frozen` refuses.
- With a replaced source, the book says Cargo assumes that the code is "exactly the same".
- With changed files in the unpacked copy it works, since Cargo does not look again. That was the trial, and it is what the page counts as a weakness of Cargo.
- The record that a stand-in reads differs for each child. So it is one more input, and the way to it (a path, a variable) is a setting.

*Rule:* write it down as a step: unpack, compare with the checksum, exchange, hash again. The ticket has both hashes and that of the record. A new version of Cargo that does check would stop the build, so nothing is lost then.

**6. Answer A does not close "new build scripts", and it does not keep outside packages "as judged". Claim without proof. Read in Cargo.**
- `normalize_build` in `workspace/parser/targets.rs` takes a file `build.rs` though no manifest names it; `inferred_bins` does so for `src/main.rs` and `src/bin/*.rs`. Manifests that are equal byte for byte do not stop that. The first example of `design-gate` is just this case, so "it closes at once: new build scripts" contradicts it.
- "Everything about outside packages stays as it was judged" holds for their text. Their answers depend on our code: `sort()` runs our `cmp`, a `dyn` gets one more target, a macro of theirs gets a new input.

*Rule:* what A fixes is the list of **packages and features**. Targets are worked out for each child, and answers with "as the caller says" or a list of targets are asked again.

**7. Smaller.**
- `[env]` is "read since it decides `env!`". It also reaches the linker and every program that Cargo starts (book: "for any process run by Cargo"). `COMPILER_PATH`, `LIBRARY_PATH` or `LD_PRELOAD` there are as strong as a wrapper. The approved file has no `[env]`, so the simplest rule is: none.
- "Folders above have no such files" is a fact at one moment. Those folders must be unwritable for the loop as long as Cargo runs. Cargo has an inner stop for this search (`set_search_stop_path`), but I saw no stable way to set it from outside.
- The package from git has no checksum. Its commit names the content, and I saw no check of an unpacked copy. The gate should keep a hash of the content, as for the others.
- The page's title asks what else decides a build. What decides the **start** is on no page: environment, folder and open files of the finished child. `c3.rs` starts it today with all that it inherited. See finding 3 of the other review.
- "Refuses a child that changes the *root* `Cargo.toml`, ..": the code compares the file *name*, so it does so in every folder (`is_workspace_except_forbidden_path`). Only `.cargo` is held at the root. Better than the page says.

**Sound:** the refusal of unknown keys. It is needed at once: the book lists `resolver.lockfile-path`, `build.build-dir` and `include`, which older lists do not have. The same for refusing other features in protected packages.

## 3. Contradictions
| Here | There |
|---|---|
| 5: no new code from outside with a package of the lock file | `design-package-records`, 1: 236 packages of it are not in this build, their source is not on the disk |
| 5, answer A: closes new build scripts | `design-gate`, 1: a new `build.rs` with `Cargo.toml` unchanged |
| 4: settings are the same for all children | `2026-12-30_generated-code.md`: a record for each set of inputs |
| 4: packages equal their checksum (gate, 4.3) | The same page: files in the unpacked copy were exchanged |
| 5, the step between: conditions 2, 4, 5, 8 | The same table: 3, 6 and 7 are needed for the same reason |
| 4: `PATH` leads only to the linker, `cargo` by full path | Cargo's `get_tool`: `rustc` from `PATH` if `RUSTC` is not set |

## 4. Departures from Cargo, rustup and rust-analyzer
| What they do | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Cargo merges settings from all folders above, `$CARGO_HOME`, variables, command line (`walk_tree` in `cargo-util-config/loader.rs`) | One set, written by the gate | Chosen | No unknown key can pass | Own `CARGO_HOME`, packages twice on the disk | **Keep** |
| Unknown keys are at most a warning ("unused config key", `cargo-util-config/de.rs`) | An error | Chosen | A new key is seen | Work at each new Cargo | **Keep** |
| rustup takes the nearest file or variable | Full path | Chosen | The folder decides nothing | `RUSTC`, `RUSTDOC` and the library have to be named too | **Keep**, completed by finding 3 |
| `--locked` stops if `Cargo.lock` would change; manifests may change | Manifests equal byte for byte | Chosen | No new package or feature | No new packages of our own | **Keep** for now |
| `[patch]` and source replacement are the official ways to exchange a package | Files exchanged in the unpacked copy | Happened, in a trial | Works with `--frozen` | Rests on Cargo not looking | **Unclear**: a trial with a directory source and the old checksum in its `.cargo-checksum.json` would settle it |
| The lock file holds what *could* be used | Taken as what *is* used | Happened | - | Finding 1 | **Change** |
| `--unit-graph` and messages are for tools that show a build | Used as proof of equal settings | Happened | Stable, except the graph | Blind for flags, linker, `[env]` | **Change**: command lines |
| rust-analyzer trusts the project, editor settings included | Trusts nothing in it | Chosen | The aim | - | **Keep**. Its list has one thing more than ours: settings of the editor in the project's folder |
| cargo vet: people approve versions | The owner approves the start, no list says who read what | Chosen | Simple | Nobody has read 1,047 packages, and their `unsafe` is trusted | **Keep**, and say it as it is: cargo vet calls this list "exemptions" |

## 5. Sources
- *In full:* the page, `design-gate`, `design-clear`, `2026-12-30_generated-code.md`; Cargo book: build scripts, features, overriding, source replacement; rustup: overrides, environment variables; rust-analyzer `security.md`; cargo-vet how-it-works, first-party-code; Cackle README, HOW_IT_WORKS.
- *Only these parts:* Cargo book: configuration (all but the last keys), environment variables (all but the end), resolver (features), profiles (overrides, incremental to trim-paths), unstable (list, checksum-freshness, unit-graph), external tools (artifact messages); `design-package-records`.
- *Code, the named functions:* Cargo `context/mod.rs` (`get_tool`, `env_config`, `load_global_rustc`), `cargo-util-config/loader.rs`, `custom_build.rs` (output lines, `RUSTC_BOOTSTRAP`), `sources/registry/download.rs`, `sources/directory.rs`, `resolver/resolve.rs` (checksums), `unit_graph.rs`, `machine_message.rs`, `parser/targets.rs`. ploke (`wren/m-all`): `backend/mod.rs`, `c2.rs`, `c3.rs` (start), `Cargo.toml`, `.cargo/config.toml`, `Cargo.lock` (1,078 packages, 1,047 with checksum: both numbers of the pages are right).
- *Only a summary by the fetching tool:* Bazel.
- *Not run:* no `cargo` command was allowed, so findings 3 to 6 are read in Cargo's source and not tried. No test of ploke was run.

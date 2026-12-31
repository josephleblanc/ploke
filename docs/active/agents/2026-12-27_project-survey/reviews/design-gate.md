# Review of design-gate.md

## 1. In short
The frame is right: one approved program copies, judges and builds, the lists are not read from the child, and "not read" is never a pass. Judging every child against the approved lists, and not against its parent, also stops slow drift over generations.
It is not ready to build beyond step 1. Six things have to change first: a protected *file* does not keep its meaning if the file around it is editable (rustc ran it); the ticket does not name the finished program and cannot be a private type; documentation tests are code that no list has (rustdoc ran it); the key for stored rows is too small; the check after the build relies on a list from rustc that is not complete (rustc ran it); and the way to replace the gate contradicts step 2.
A simpler design for step 6 is missing from the page: the gate as `RUSTC_WRAPPER` of its own build (finding 5).

## 2. Findings

**1. A protected file with the same hash can do something else. Wrong "clear". rustc ran it, three ways.**
`save.rs` is protected and has `assert!(!name.contains(".."))`. The file that says `mod save;` is editable. The SHA-256 of `save.rs` stays the same in each case:

| Edit outside of the protected file | Result |
|---|---|
| `macro_rules! assert { ($($t:tt)*) => {} }` above `mod save;` | The check is gone, `../../etc/x` is accepted |
| `impl save::Folder { pub fn is_inside(&self) -> bool { true } }` in another file. The protected code meant the method of its trait | The new method goes first, the path is accepted |
| `#[path = "other.rs"] mod save;` | Another file is compiled, the protected one is not |

Section 4.4 wants a line for each use of editable code, but no step of 4.1 checks it: step 2 only compares hashes, step 5 judges editable pieces. In the first case the call vanishes, so no use is left to see. And `design-clear` says that what cannot be told in protected code "refuses nothing". The example on the page has this fault: `crates/doors/src/save.rs` is listed, `crates/doors/src/lib.rs` is not.
*Rule:* a place is a **whole package**: all files, manifest, crate root. From another package the macro trick does nothing (rustc ran it), and nobody else can add inherent methods or `mod` lines. This is the argument for "one package for each kind", which the page calls a guess. Uses of our editable packages, macros included, are resolved in protected code too, and an unknown one is a refusal there. Rule 3 of `design-parser-as-checker` says the same, and the page drops it.

**2. The program that is started is not tied to the ticket. Wrong "clear". Read in the page and the code.**
- The ticket "holds the hashes of all inputs, of the gate and of the lists". The hash of the **output** is not there. Between step 7 and the start the file can be exchanged. Today `c2.rs` copies the program to a path and `c3.rs` starts what lies there.
- "Only the gate can make one (a type with private fields)" holds inside of one process. Section 4.5 makes the gate a program of its own, so the ticket crosses a border as bytes, and whoever writes the same bytes has made one.
- Nobody says who starts the gate, and who checks that it is the approved one.

*Rule:* what was judged, built and started is one thing by content. Either the gate starts the child itself, from its own copy, or the starter is protected code that asks the gate's store, compares the hash of the program and starts the opened file and not the path.

**3. What the program gets at its start is not an input anywhere. Wrong "clear". Argument.**
The page empties the environment of the *build*. For the *start* it says nothing, and `c3.rs` hands on all that it inherited. `LD_PRELOAD` and `LD_LIBRARY_PATH` put other code into a judged program; the current folder decides what a relative path means. Promise 3 of an entry point has the same gap: it names program, folder and arguments, but not **environment, standard input, open files**, nor the settings that the started program finds in its folder (`git` runs programs that `.git/config` names).
*Rule:* for every start, of the child and of any program: all that it gets comes from a fixed list.

**4. `cargo test` compiles and runs code in comments. Wrong "clear" as soon as an order is a test. rustdoc ran it.**
A ` ``` ` block above `pub fn add` that calls `std::fs::write` wrote the file under `rustdoc --test`. For rustc it is a comment. Cargo starts rustdoc for it (`run_doc_tests` in `src/ops/cargo_test.rs`), rustdoc writes no `.d` file by default (`fingerprint/mod.rs`), and in the build itself the unit is "just a no-op for now" (`compiler/mod.rs`), so there is no run of rustc to compare. So steps 1 to 6 all miss it. No design page mentions it; `test-baseline-wren.md` counts such tests in ploke.
*Rule:* an order names its targets (`--lib`, `--test x`), never a bare `cargo test`; or documentation tests are units and are read. More generally: a unit whose kind ploke does not know is a refusal.

**5. The `.d` file is not "what it really read", and step 6 is weaker than the page says. Wrong "clear" until J2 is built. rustc ran it.**
A macro read `hidden.txt` and made a function of it. The `.d` file lists `main.rs` only. `write_out_deps` has files of the source map and those that a macro reports itself; the call for that is unstable. Linked libraries are listed only with `-Zbinary-dep-depinfo`. `compiler-artifact` messages and `--unit-graph` have features and profile, but not `--cfg` or `RUSTFLAGS`.
There is also a false alarm: `include!(concat!(env!("OUT_DIR"), ..))` puts a file of the *target folder* into the `.d` file (rustc ran it). By 4.3 ("leading out of the copy is a refusal") and step 6, ploke itself is refused: 16 of its packages have Rust code from build scripts.
*Rule, simpler and stronger:* the gate sets **itself** as `RUSTC_WRAPPER`, as Cackle does. It then sees each command line in full (crate root, `--cfg`, `--extern`, environment) **before** rustc starts, compares it with the list of units, and refuses the first that is not there. That is stable, and "refuse before compiling" then holds for Cargo's own surprises too. The `.d` file stays as a second look, with the recorded files of build scripts as part of the list.

**6. The key for stored rows is too small. Wrong "clear". Argument, from our own pages.**
4.7 counts a row if it has "the same file contents, gate, order, toolchain and record of packages", and reads a package again if one differs. But what a body runs also depends on other packages of ours:
- *Below:* package `a` gets a new trait method or impl. The files of `b` are the same, and a call in `b` leads elsewhere. `design-package-records`, section 5: "There is none is an answer as well".
- *Above:* `fn go(x: &dyn Job) { x.run() }` in `a` is stored as "one of these". A new `impl Job` in `b`, which depends on `a`, makes the list longer. No file of `a` or below it changed.

`is_crate_current` has the first half in part ("the signatures that other packages have"); the page does not demand it.
*Rule:* a row says which answers it used and is valid only while they are the same. What depends on the whole program (`dyn`, function pointers, impls for a caller's type) is stored as a **question**, "any impl of `Job::run`", and answered in the last walk.

**7. "No authority of its own" is not so. Wrong "clear". Read in the page and in `c3.rs`.**
Only a child that becomes a parent is read from its files again. But each child is *started* before one is chosen, and so are the tests that the agent asks for. For these the stored rows are the only judge. If the store had a fault, the loop stops after the harm.
*Rule:* read again before anything is **started**, not before it is promoted; about 30 s by the page's own number. Or say openly that the store is trusted, and test it by step 5.

**8. The gate can never be replaced by the way in 4.5. Contradiction, and a circle.**
Step 1 says "the new one passes the old one like any child". The gate starts Cargo and writes files, so its code is protected, and 4.4 says of a change there: "refused in step 2, always, and nothing of it is read". So either no gate passes, or there is an exception that the page does not name.
The two comparisons prove less than it sounds. Stage 3 of rustc is, in the guide's words, optional and a "sanity check" that the *output* is the same. Wheeler's method shows that a program corresponds to its source; his page says that by itself it "does not guarantee that the compiler isn't malicious". Here the *source* is what the loop wrote. Two gates that agree on all known programs say nothing about a form that only the new one overlooks. MIR covers what *becomes* clear, but only on the programs that were compared.
*Rule:* the anchor is a person who sees the **full difference of the gate's source** since the last approved one, its packages and lists included, built from that commit by the approved toolchain. The rest is evidence that shortens this reading. Then there is no circle: the old gate is one more witness and not the judge.

**9. A step is missing: the macros. Order. Read in the pages.**
4.6 wants the record of macro calls, and step 5 reads the made code. But an edit of a `#[derive]` input needs a new entry, so the record is made for *each child*, between steps 3 and 5. The page calls it a "protected file", which it cannot be. If one of our four macro packages may be edited one day, it has to be compiled for the sandbox before it is judged. That is allowed only if compiling runs nothing, so the order is: macro packages first, then the rest.

**10. "Nothing runs it" is true for the loop only. Wrong "clear" outside of the gate. Argument.**
4.2 lets code in no order "change freely". Others run it: you with `cargo test` or `cargo xtask` (which has the checker), and an editor that opens the folder. rust-analyzer's own security page, cited by our settings page, says that build scripts and macros run by default and that the VS Code plugin takes paths of programs from the project's folder.
The table 4.3 is a list of *forbidden names* with everything else allowed. The settings page explains why such a list loses.
*Rule:* turn it round. A child may change files that some order reads as Rust code, and kinds on a short list (documentation). Every other changed file is a refusal.

**11. `build.rs` is protected, what it includes is not. Wrong "clear" until J2 is built. Read in the code.**
`crates/ploke-eval/build.rs` has `include!("src/cli/prototype1_state/walk/source_guard_paths.rs")`. That code runs during the build. Today the whole package is protected; the rewrite may end that.
*Rule:* protected is everything that the unit reads, for scripts and macro packages: modules, `include!`, and packages of ours below them. From the list of units and not by file name.

**12. Between hash and build: time can be closed, not only shortened.**
"Hashing again makes the time short, not zero" and "only if a door was open before". But the agent and the parent live on during the judgement, run as the same user, and *have* entry points that write files. rustc can write the hash of the bytes that it compiled into the `.d` file (`-Zchecksum-hash-algorithm=sha256`, tried, equal to `sha256sum`). It needs `RUSTC_BOOTSTRAP`, which also allows `#![feature]` and can change what build scripts detect.
*Rule:* the copy, `CARGO_HOME`, target folder, store and tickets belong to another user. The page puts that behind the gate as an "alarm"; it is what makes "only the gate can write them" true at all.

**13. Smaller.**
- Step 1 refuses every symbolic link. ploke has six in git (`.symlinks/`, `squashfs-root/`, `.antigravitycli/`), so it refuses ploke. Better: copy only the folders that the orders read, and leave the rest out. A read outside then fails by itself.
- The gate reads hostile text and has no limit for time, memory or depth. No answer in time has to be a refusal.
- An entry point that takes `impl AsRef<Path>` or a closure can get two different answers, one for its check and one for its use. Promise 5 should say: turn it into an own value once, then check that.
- Units are judged by package today (`compiled_with` gives one set of features and says that a library built for the host can have others). Step 5 needs each **unit**, as a library used by a script or macro is compiled twice.

## 3. Contradictions
| Here | There |
|---|---|
| 4.5 step 1: the new gate passes "like any child" | 4.4: a change of protected code is refused "always" |
| 4.1: a ticket is a type with private fields | 4.5, step 6 of section 8: the gate is another program |
| 4.4: each use of editable code by protected code is a line | `design-clear`, 4: what cannot be told there refuses nothing |
| 4.6: the record is a protected file | `2026-12-30_generated-code.md`: after an edit, calls with a new input are asked again |
| 4.3: leading out of the copy is a refusal | The same page: 16 packages have Rust code in the folder of the build script |
| 4.7: key without other packages of ours | `design-package-records`, 4 and 5: two fingerprints, and "none" is an answer |
| 4.3: a list of forbidden file names | `design-build-settings`, 4: "a list of *forbidden* settings would lose" |

## 4. Departures from Cargo, rustup and rustc
| What they do | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Cargo compares times of files (`find_stale_file`); content only with an unstable setting | SHA-256 of all | Chosen | An old time cannot hide an edit | Below a second (guess) | **Keep** |
| Cargo works out units and features (`unit_graph.rs`, resolver) | ploke does it again, Cargo compares in tests | Chosen: Cargo would start `rustc` and wrappers | No program of the child runs | A second resolver to keep equal; per package and not per unit | **Keep**, but compare at *each* build, by the wrapper |
| Cargo trusts unpacked packages and a cached `.crate` without a new checksum (`download`) | The gate unpacks and compares | Chosen | A changed cache is seen | Ten seconds for each lock file (guess) | **Keep**. The git package needs a hash of its content too |
| rustc validates a stored result by the questions it used (dep graph, red and green) | By the files of the package | Happened | Simple | Finding 6 | **Change** |
| `incremental_verify_ich` hashes again what was *loaded*, 1 of 32 in each session, and what was computed again | Reads everything again and compares all | Chosen; "the same test" is not quite right, ours is stronger | Finds wrong keys too | 30 s | **Keep**, earlier (finding 7) |
| The collector starts at the roots | All pieces of all units | Chosen | One lost edge hides nothing | Dead code has to be clear | **Keep** |
| `.d` files are for rebuilding, and incomplete for macros | Proof of what was read | Happened | - | Finding 5 | **Change**: wrapper first |
| rustup chooses the toolchain | Full path | Chosen | No setting of the folder counts | See the other review: Cargo then looks for `rustc` in `PATH` | **Keep**, with `RUSTC` and `RUSTDOC` set |
| Stage 3 compares outputs of one source | Compares answers of two sources | Chosen | Good evidence | Named as if it were proof | **Unclear**: settled by finding 8 |

## 5. Sources
- *In full:* the four pages of the order, `design-parser-as-checker`, `design-what-counts`; Cargo book: build scripts, features, overriding, source replacement; rustup: overrides, environment variables; rust-analyzer `security.md`; Cackle README, HOW_IT_WORKS, SECURITY; Capslock README, caveats; cargo-vet how-it-works, first-party-code; the guide's page on bootstrapping, but for its last part.
- *Only these parts:* Cargo book: configuration (all but the last keys), environment variables (all but the end), resolver (features), profiles (overrides, incremental to trim-paths), cargo-targets (to tests), unstable (list, checksum-freshness, unit-graph), `cargo build` (`--frozen`); Cackle FAQ; cap-std README; cargo-vet's other chapters not. `design-package-records`, `design-check-reach`, `design-reach-tree`, `design-from-target`, the list of gaps.
- *Code, the named functions:* Cargo `context/mod.rs`, `cargo-util-config/loader.rs`, `fingerprint/mod.rs` (documentation, `find_stale_item`), `custom_build.rs` (output lines), `cargo_test.rs`, `download.rs`, `directory.rs`, `parser/targets.rs`; rustc `write_out_deps`, `verify_ich.rs`, `incremental.rs`. ploke (`wren/m-all`): `backend/mod.rs`, `harness_ingestion.rs`, `c2.rs`, `tools/cargo.rs`, `features.rs` (first half), the three `build.rs`.
- *Only a summary by the fetching tool:* Wheeler, Bazel, Wikipedia on proof-carrying code and on time of check to time of use.
- *Run:* rustc and rustdoc 1.101.0, programs in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/work-gate/`. ploke itself was only read.

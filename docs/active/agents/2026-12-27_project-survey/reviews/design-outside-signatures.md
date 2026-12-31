# Review: design-outside-signatures.md (boxes B3 and B5)

"rustc ran it" means rustc 1.101.0 ran the program; the programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/records/run/` (built files removed). What ploke does was only read (`wren/m-all` at 926048849; for B3 the branch `wren/m-std-app`). No ploke test and no measurement was repeated.

## 1. In short

**B3 is sound.** I found no fault in how the process is started, locked, named and checked.
**B5 has the right rule** ("only if it was made from exactly what the build uses"), but its steps do not keep it. "What the build uses" is taken from the build of the *tests* (finding 1). The check compares version and features, not content (finding 2). The source can be the wrong one (finding 4).
Step 3 also needs the key of the review of design-package-records.md, finding 1, and paths instead of numbers before the first file is written (finding 3).

## 2. Findings, worst first

**1. Normal code is judged with the packages that only `cargo test` builds.** Kind 1. rustc ran both builds; ploke's side read. It is so today in the measuring tool, and B5 takes it over.
```rust
// store:  #[cfg(feature = "more")] impl Buffer { pub fn clear(&self) {} }       // harmless
// ours:   impl Wipe for store::Buffer { fn clear(&self) { /* deletes */ } }     buffer.clear()
// Cargo.toml:  [dependencies] store = "1"    [dev-dependencies] store = { version = "1", features = ["more"] }
```
- In the normal build the trait's method runs and deletes. In the test build it is the method of the type.
- With resolver 2 and 3 the feature is only on when tests are built (Cargo book, resolver: dev-dependencies "will not be unified ... unless those dev-dependencies are currently being built").
- `Packages::below` asks for a member with `self.part(None, .., true)`, that is, for the build of the tests: "The code of a member is read with its tests, and in their build each package is there once". So the call is "clear".
- The page lists this under "what stays open". It is wrong and not open, and it hits the normal code, not the tests.
- The list of protection gaps has the same fault for our own `#[cfg(test)]` items ("Code for tests answers for normal code"). This is the form with outside packages.
- *A second form:* "the build" is always `cargo build --workspace`. ploke's default member is one package, and `cargo build -p` joins the features of fewer members. That is an argument, not tried.
- **Rule:** a record belongs to an order (which command, which packages, tests or not). Normal code asks the records of the normal build. `Build` in `features.rs` already works out both, and says where they are the same (`same`). Where they differ: two sets, or "open" until there are two. How many of the 900 packages differ for ploke should be counted first.

**2. The key cannot be worked out in step 1, and the row does not have it.** Kind 1. Argument from the two pages.
- *Order:* step 1 says that the keys follow "out of `Cargo.lock` and the features of the build". In design-package-records.md the key is a hash of *every source file read*. Which files those are is known only after reading (`mod`, `include!`, macros that make modules). Either all files are read at each start, and then "20 ms" is not the cost of a start, or the key has less in it.
- *Row:* `read_with` has version, features and fingerprint. The check before "clear" compares it with the plan, and the plan knows version and features. A package with other content and the same version gives equal rows.
- When that happens: a `path` package or a `[patch]` outside of the workspace is edited; a build script writes another file; a folder of `cargo vendor` or a git checkout is changed by hand. "That their keys are the same follows from `Cargo.lock`, the manifests and the last build" is false for the first two.
- The code is stricter today: only finished downloads (`is_final`) are kept, everything else is read again, and script output is compared (`has_same_script`). B5 as written would be a step back.
- **Rule, as in Cargo:** two kinds of source. A *finished download* is named by its identity: name, version, source, checksum of the lock file. No file is opened. *Everything else* is named by content. The record keeps the list of files, variables and script output that it was made from, and that list is hashed again before use (Cargo: dep-info). The row has the key itself, so the check compares keys.

**3. Files are written before names are paths.** Kind 1 or 2. Read in the code.
- In the code a name in another package is (package, number of the item). design-package-records.md chose (package, path), so that a change below does not make a record wrong. Section 9 of this page never mentions that step. Step 3 writes files.
- With numbers, one new private item in `b` moves all numbers after it. The names of `b` are the same, so the key of `c` is the same, and its number now points at *another type*. No error, only a wrong type.
- **Rule:** paths first, or the full key of each package below in the key. For outside packages the second is enough and is needed anyway.

**4. The plan can take the wrong source and call it certain.** Kind 1. Read in the code.

| Case | What happens |
|---|---|
| `old = { package = "bits", git = ".." }` (1.3.2) beside `bits = "2"` | `Lock::find` takes the first listed `bits` that has a git revision, without looking at the version or at where the manifest points. `bits` becomes 1.3.2 |
| The same name and version in two registries | `in_registries` takes the smaller path. The lock file names the registry |
| `paths = [".."]` in `.cargo/config.toml` (Cargo book, overriding) | Nothing in the parser reads it. The lock file still names the registry, so the download is read and the folder is built |
| `[replace]` | The same |

- A `[patch]` with a path in `.cargo/config.toml` is safe: no source is found, and the version is a guess.
- **Rule:** the lock file names a package by name, version *and source*. All three have to be equal. A setting that ploke does not know, but which can move a source, makes the packages open.

**5. "Equal fingerprint `all`: nothing is read again, only the row changes" is true for types and false for "clear".** Kind 1 once steps are used.
- `store` 1.1 has the same signatures as 1.0, and `flush()` now deletes a file. "All" has no bodies. The types of our code stay right, but what `flush` reaches is another answer.
- **Rule:** the table needs the line "steps": equal signatures and other steps mean that types stay and the check walks again. The row needs the fingerprint of the second file. Until steps exist, a call into an outside package must not become "clear" because its *target* is known.

**6. "There, and fits" is not "certain".** Kind 1 for whoever builds from the table in section 4.
- 921 macro calls in 76 packages are not expanded, and build scripts may not have run. Section 8 of the page knows this ("each could make an impl"), the table of cases does not.
- **Rule:** a record that fits is certain *except for the gaps it names*. An answer is certain only if no gap in a reached record could change it. The table needs that line and its cause ("`foo` 1.2 has a macro that is not expanded"). Which gaps are not counted today: review of design-traits-across-packages.md, findings 2 to 4.

**7. Two peaks at the same time.** Kind 4. The page's own numbers, added.
- Section 5: ploke stores the packages *while* the other process makes records. The first index of ploke has 2.8 GB at its peak, the other process 1.2 GB. Together about 4 GB. The page gives each number alone. Making "several packages at a time" adds more.
- The machine of this review has 3.9 GB in all and ran out of memory on the same day, for another reason.
- **Rule:** one after the other on a small machine: the records first, or the process starts when the peak of the index is over. This speaks for "wait" in section 11, or for a limit that is worked out from the free memory. To measure: both together.

**8. The last build is not the next build.** Kind 2. Read.
- The toolchain comes from `.rustc_info.json`. After an edit of `rust-toolchain.toml` and before the next build, the record is that of the old one, and "certain". The page trusts this file only where nothing is protected, which is right for the check.
- **Rule:** if a `rust-toolchain` file or an override is newer than that file, the answer has the cause "not built with this Rust yet". The gate asks its own `rustc`, as the page says.

**9. rustc does not see a package that is declared and never named.** Kind 3. rustc ran it.
- `base` has `impl Give<u8> for Lamp`; `noisy` has `impl base::Give<noisy::X> for base::Lamp`. If `noisy` is only in `Cargo.toml`, `let x = Lamp.give()` is `u8`. With `use noisy as _;` it is an error, "type annotations needed".
- The page describes this correctly for rustc ("the packages that the code names, and all below them") and then loads all that a member *reaches*. ploke gets two candidates and stays open. It does not get a wrong answer from this.

**Sound**
- *The process of B3:* own program by `/proc/self/exe`, hash of the reader, lock, second look, rename. rustup is recognised by link and by copy and left out. `build.build-dir`, `CARGO_TARGET_DIR` and the variables are followed. Cargo empties `.rustc_info.json` when the compiler changes (`Cache::load`), so it never has two.
- *Making before use, below first; a missing record is open; no guess; the check waits.*
- *Not mapping the files*, with the reason given. *Dropping entries after a scan.* *One table of impls for each record.*
- *Two versions of one package* are two records. Where names go wrong between them: review of design-package-records.md, finding 4.

## 3. Contradictions

| Here | There |
|---|---|
| Section 5, step 1: keys follow from `Cargo.lock` and features | design-package-records.md, 4: hash of every source file read, `cfg`, and names below |
| Section 5: `read_with` has no key | Section 8: "Never use a record whose key is not that of the build" |
| Section 8: "What stays open: tests of our packages, which use some packages with other features" | The code uses the features of the tests for all code (finding 1) |
| Section 4: "There, and fits: is certain" | Section 8, the 921 calls |
| Section 9 has no step for names as paths | design-package-records.md, 3 (chosen) and 10, step 2 |
| Section 9, step 3: the key of sections 3 and 4 of design-package-records.md | design-gate.md, 4.8: all of what the packages below say |
| Section 5: toolchain of the last build, nothing that the project names is run | design-std.md: `rustc --print sysroot` in the project's folder, "so that `rust-toolchain.toml` and overrides count". This page is right; the other has to follow |
| 701, 927 and 887 records; 43 and 47 MB | Not explained. Finding 1 may be a part: features depend on the order |

## 4. Departures from rustc and Cargo

| rustc, Cargo, rust-analyzer | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Test build and normal build are different units (Cargo, resolver 2) | One set for a member, that of the tests | Happened | One reading | Finding 1 | **change** |
| `Unit` has mode, flags, `links_overrides` and `dep_hash` too. The page lists only "package, version, features, target, profile" | Version and features | Happened | Short rows | Finding 2 | **change**: the row has the key |
| Path packages: files looked at again in each build. Registry and git: never (`translate_dep_info`, `allow_package`) | "No record is looked at" for all | Chosen | Fast scans | Finding 2 | **change**: the same two kinds |
| The user of a crate wrote down the hash and compares it when loading (`existing_match`, `maybe_resolve_crate`; E0460) | The check compares rows with a plan | Chosen | One comparison for each scan | Good, once keys are compared | keep, with finding 2 |
| A missing crate is an error (`CrateError`) | Open, with its cause | Chosen | Useful before all is there | A state more | keep |
| Loads what the code names | Loads what the member reaches | Happened | Simple | Finding 9 | unclear: count the answers that are open only for this |
| Every answer depends on the crate hash, then red and green for each query | A member is read again as a whole | Chosen, for now | Simple and right | 15 packages again after one change | keep |
| Files are mapped | Files are read | Chosen | A child cannot change them under us | 20 ms, 47 MB | keep |
| rust-analyzer: outside files change rarely (`Durability::HIGH`), but a change *is* seen, since files are watched | Assumed not to change | Chosen | – | Finding 2 | keep for downloads only |
| rust-analyzer adds `rust-src` by itself | Names the command | Chosen | Nothing is installed | One step for the user | keep |
| Cargo: one process for each unit, limited by jobs | One process for all | Chosen | One start | Memory grows inside it (2.2 to 2.5 GB in the measuring tool) | keep, and measure its peak |

## 5. Sources

- **In full:** the page; design-package-records.md, design-std.md, design-dependencies.md, design-what-counts.md with its review, design-build-settings.md (an earlier state of the day); the four chapters of the dev guide in the order (libraries and metadata, incremental compilation, the same in detail, query evaluation in detail); Cargo book: features, resolver, build cache, overriding dependencies; Reference: preludes, extern crates; rust-analyzer `base-db/src/change.rs`. ploke: `std_source/maker.rs`, `records.rs`, `toolchains.rs`, `known/packages.rs`, `known/file.rs`, `expand/features.rs` (without its tests).
- **Only these parts:** Cargo `unit.rs`, `fingerprint/mod.rs` (1–1040, 1500–1730, 1825–1900), `dep_info.rs` (240–520), `util/rustc.rs` (150–330), `cargo_fix/mod.rs` (the start of itself); rustc `creader.rs` (380–1300), `locator.rs` (1–215, 640–960), `cstore_impl.rs` (100–220), `trait_def.rs` (1–130, 150–430); rust-analyzer `base-db/src/input.rs` (200–560), `project-model/src/sysroot.rs` (40–420), `workspace.rs` (1105–1330), and the cited functions in `ide-db`, `hir-ty`, `hir-expand`; ploke `expand/packages.rs`, `build_script.rs` (550–790), `single_crate.rs` (660–900); Cargo book, specifying dependencies (150–420); design-gate.md (4.8), design-types-in-code.md (the lines on memory).
- **Could not get:** the source of `salsa` (a dependency of rust-analyzer, not in the copy), so how durability works inside is from its users only; `rustc_incremental` is not in the copy either.

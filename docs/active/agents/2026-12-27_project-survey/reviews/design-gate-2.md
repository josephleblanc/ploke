# Second look at design-gate.md and design-build-settings.md: the rest of the sources

Only what is new. The numbers "review 1" and "review 2" are the findings in `design-gate.md` and `design-build-settings.md` of this folder.

## 1. In short
Reading the rest changes no verdict of the first reviews. It adds five findings. The largest: an order that is a *test* does not fit into the gate as it is written, neither its folder, nor its features, nor its doors. Finding 5 completes a proposal of my own that had a gap.

## 2. Findings

**1. A test order runs inside the copy that was judged. Wrong "clear" if anything is built from that copy afterwards, else tests that fail. Read in the Cargo book and our code.**
The folder of a running test is the root of its package (`cargo test`, "Working directory of tests"). `env!("CARGO_MANIFEST_DIR")` also puts the full path of the copy into the program; mapping paths with `--remap-path-prefix` did not change it (rustc ran it). ploke's tests use it to find fixtures, and one appends to `tests/reports/` below it (`ploke-tui/src/event_bus/mod.rs`). So tests write into the copy, by design.
The page hashes again in step 6, before the build, and says nothing about a copy in which something has *run*. My proposal to copy only what the orders read (review 1, 13) would leave out the fixtures.
*Rule:* **one copy for each request; nothing is built from a copy in which something ran.** Fixtures are part of the order, as files that are read at run time.

**2. Tests need doors, so "clear in each order that is run" refuses every child as soon as one order is a test. Stays open. Counted by text search.**
4.2 makes each test command one more order, and all code of an order has to be clear. Of 615 files below `crates/` with a test, 244 contain `tempdir`, `TempDir`, `fs::write`, `File::create` or `Command::new`. That is a rough number, since the words may stand outside of the test. No page says which entry points tests get. The table in 4.4 has none for "a folder that is thrown away".
*Rule:* decide it before tests become orders. Either an entry point "temporary folder" that tests use too, or the agent gets only those tests that are clear, by name, and the refusal says so.

**3. A test order builds the program itself too, with other features, at the same path. A mix-up of programs. Read in Cargo.**
With a file in `tests/`, Cargo builds the package's programs as well (book, cargo-targets), and `ploke-eval` has two such files. As soon as a test is built, features asked for by `[dev-dependencies]` count for *all* units of that command (`HasDevUnits::Yes` in `ops/cargo_compile/mod.rs`). Both commands write to `target/debug/ploke-eval`: `test` inherits from `dev`. Whether the features really differ for `ploke-eval` today I did not measure.
4.3 has a new target folder "for each child", so the second order can replace the program of the first.
*Rule:* a target folder for each **order**. The program to start comes from the build order only, and its hash is in the ticket (review 1, 2). Step 2 of section 8 needs a second test: `cargo test -p ploke-eval`, compared with `--unit-graph`.

**4. Answer B: the child writes `Cargo.lock`, and that switches off Cargo's two checks on versions. Wrong "clear" for a bad package. Read in Cargo.**
Cargo leaves out versions that were withdrawn ("yanked"), and since 1.100 also those younger than `registry.global-min-publish-age`. Both checks are skipped for a version that is already in the lock file (`resolver/dep_cache.rs`, `should_allow`). The age is 0 if nobody sets it.
Condition 1 asks for a checksum "in `Cargo.lock`" and condition 2 for "only added lines". But the child chose those lines, for the package and for all that comes with it. An old or withdrawn version with a right checksum passes both.
*Rule:* the child gives name and version. **The gate makes the new lines itself**, from the index, with a minimum age and without withdrawn versions, and compares. The age is also a cheap help for condition 9, which "has no proof at all": a deceiving name is often found within days (argument, not measured).

**5. `RUSTC_BOOTSTRAP` opens more than it is needed for. There is a lock for it. rustc ran it.**
The page uses it for `--unit-graph`, and I proposed it for checksums in the `.d` file (review 1, 12). It also allows `#![feature]` in every package, `cargo-features` in every manifest (`metabuild`: a build script without a file) and the `[unstable]` table in settings.
With `-Zallow-features=` (an empty list) rustc refuses `#![feature(rustc_attrs)]` and still writes the checksums. Cargo has the same option and hands its list on to rustc.
*Rule:* never the variable alone. For `--unit-graph`: `-Zallow-features=unstable-options`. For rustc: the wrapper sets both, for that one run.

**6. For stored rows: a record can be old though its name is right. Wrong "clear". rustc ran the case; that ploke would fall for it is an argument from the page.**
`design-package-records`, 4, names a file by its own sources and the **names** fingerprint of the packages directly below. It says: "a change in `B` cannot change what `C` says". Two of its own rules break that:
- Rule 3 writes the *value* of a const into the record. `pub fn make() -> [u8; b::SIZE]` in `c`: with `SIZE` 4, `c::make().run()` ran the harmless impl, with 8 the one with the door. The sources of `c` and of the caller had the same SHA-256. A value is not in "names", so the record of `c` still says 4.
- `pub use a::*` in `b`, used by `c`: a new name in `a` changes what `c` can see. If the record of `b` keeps the star as a link, the names of `b` stay the same, and `c` is not made again.

*Rule:* a record may hold only what its key covers. Either the value stays a path (`b::SIZE`) and is looked up by the one who asks, or the values used are in the key. For the star: the names fingerprint of `b` includes that of each package it re-exports. The gate's key (4.7) names both fingerprints and the one of the steps file, since the hidden type of `-> impl Trait` is only there.

**7. Smaller: the gate itself should be built twice.** 4.5 knows the gate as "built from one named commit", and the ticket knows it by hash. Nothing ties the two. Wheeler calls a build that repeats bit for bit "a precondition" for his method. *Rule:* built twice from the commit, at the same path, with the same bytes; the owner keeps that hash.

## 3. Departures
| What they do | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| cargo-vet keeps its audits beside `Cargo.lock`, in the project | Lists outside, never read from the child | Chosen | The child cannot approve itself | A second place to look after | **Keep** |
| cargo-vet has two levels, `safe-to-run` (tests) and `safe-to-deploy` (product, build scripts, macros) | One level for all orders | Happened | Simple | Tests never pass (finding 2) | **Unclear**: settled by the count of tests that are clear |
| `safe-to-deploy` asks people to understand "all unsafe blocks" and "powerful imports", no more | Answer B, condition 7: `unsafe` inside is open | Open | - | - | An audit of that exact version covers just what ploke cannot read. **Worth adding** as a condition for packages with `unsafe`, beside the analysis and not in its place |
| Cackle stops the build at each problem and shows the next one later | All refusals before the build, in one list | Chosen | The agent sees all at once | Needs the units before Cargo | **Keep** |
| Cackle runs `--all-targets` if nothing is set | Only orders | Chosen | Less to judge | Code in no order is "not built" (review 1, 10) | **Keep** |

## 4. Sources
- *In full now, with the first round:* Cargo book: configuration, environment variables, resolver, profiles, cargo-targets, unstable, `cargo build`, `cargo test`; Cackle FAQ; cargo-vet: config, audit criteria, built-in criteria with both texts, policies; `design-package-records`.
- *Only answers of the fetching tool:* Wheeler. I asked for the whole page in three parts and got quotes, not the text.
- *Code, the named functions:* Cargo `dep_cache.rs` (`query`), `version_prefs.rs` (`should_allow`), `cargo_compile/mod.rs` and `compile_filter.rs` (`need_dev_deps`), `workspace/features.rs` (allowed features).
- *Run:* rustc 1.101.0, in `work-gate/boot` and `work-gate/size`. No `cargo` command and no test of ploke. The Cargo book here is newer than our toolchain (it names 1.103), so a key can be in it that 1.101 does not have.

# Review: which files and packages count in a build (`design-what-counts.md`)

2026-12-31. Read: the page, the code on `wren/m-all` (`0385e37db`), the sources in section 5. My programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/names/`; rustc 1.101.0 ran them. **ploke was not run**: what it does is read in the code.

## 1. In short

The half about a package that comes back (B6) is sound. The half about switched-off files (A9) is sound for a file that no build has.
Its main rule does not hold for what it calls one target: the library *and* its unit tests are two builds, and the page joins them. So code for tests answers for normal code, and that gives a wrong "clear" today. The page calls this a small open point; it is not.
Before step 3 is built: ask by **build** and not by target, and pin the profile first, since step 3 takes away a doubt that covers it now.

## 2. Findings, worst first

### 1. "Every lookup is asked by one target" is one step too coarse. Kind 1

The rule says: "sees only what exists in the build of that target". Then: "for the library and its unit tests, the normal build **and** the one with `test`". So a target has two builds, and a thing exists if one of them has it.

```rust
struct Cup;
#[cfg(test)] impl Cup { pub fn fill(&self) {} }
trait Fill { fn fill(&self); }
impl Fill for Cup { fn fill(&self) { delete_all() } }
fn start() { Cup::fill(&Cup) }
```
- This is the page's own first example, with `test` in place of `windows`. In the normal build there is no such impl, and `start` reaches `delete_all`. **rustc ran it**, and the test build compiles too.
- ploke, as read: `Impls::new` leaves out what only tests have for libraries that *others* use (`at > 0`, or `without_tests`). For the target's own code it counts, so the harmless method is taken, as certain. The same holds if `mod extra;` leads to a file with `#![cfg(test)]`, since `switched_off` asks `includes`, which is true for it.
- The page's "Open" says of a single item under `cfg(test)`: "it matters only where it hides a name from a glob import". **That is not so.** It also matters
  - where a method of the type hides one of a trait (above);
  - where an own function hides one from a glob: `#[cfg(test)] fn run() {}` beside `use m::*;` (rustc ran it: `m::run`);
  - inside of a function: `#[cfg(test)] let run = || ();` before `run()` (rustc ran it: the outer `run`).
- "rustc refuses code that needs it" is true and does not help: the code does not *need* the test item, it is *covered* by it.
- **Rule in general form:** *every lookup is asked by code in one build. A thing of the other build gives nothing and hides nothing.* For code that both builds have, ask twice; if the answers differ, the use is open, or has one answer for each build. The check then takes the answer of the build that runs.
- This needs no second graph. Each item, impl, method and statement carries its `Builds { normal, test }`, which macros already have. Section 6 rejects "remove them at the end" for a good reason (a hole stays where the hidden one was), so the mark must be asked *during* the lookup.

### 2. Step 3 removes a doubt that today covers other profiles. Kind 1, if the build is not the assumed one

```rust
mod extra { #![cfg(not(debug_assertions))] impl crate::Cup { pub fn fill() { crate::door() } } }
struct Cup;  trait Fill { fn fill(); }  impl Fill for Cup { fn fill() {} }
fn start() { Cup::fill() }
```
- **rustc ran it:** with the development profile no door, with `-C debug-assertions=off` the door.
- ploke takes `debug_assertions` as on. Today an impl in such a file is still a doubt (`Within::SwitchedOff` in `impls/in_code.rs`), so the call is open. By the new rule it "gives no impl", and the call becomes clear.
- The page says "**Never** treat a condition as false that was not decided", but means only those of a build script. A profile, platform or flag that nobody pinned is not decided either. `xtask/src/reach/builds.rs` says it in words: "nothing pins the profile, so `debug_assertions` too" can be on or off.
- **Rule in general form:** *a condition is decided only by a setting that the order of the build fixes. All others are treated like those of a build script that did not run.*
- Order of work: the pinned order (`design-gate.md`, 4.2) first, or keep the doubt for `debug_assertions`, `panic`, `target_feature` and own `--cfg` until then. A file under `cfg(windows)`, the case that brings the 571 calls, is decided by the platform and can go ahead.

### 3. The rule speaks of modules, and the same holds for items. Kind 2

- "A **module** does not exist for a target if ..." The form (section 5) has sets of modules only. A `#[cfg(..)]` on an item, method, field or statement goes other ways: `ActiveCfg::includes` while reading, `not_in_library` for impls, `builds.rs` in the check.
- For what is off in *every* build this gives the same result. For what is in one of two it does not: see finding 1.
- **Rule:** one statement, "*a thing does not exist in a build if a condition on it or on anything around it is false there*", for modules, items and statements alike. This is what rustc's `expand_cfg_true` does with each node.

### 4. The same package in one stored workspace. Kind 2

- Open point 3: when a whole workspace is stored together, the library is one type for its own unit tests too. "An impl for only one of the two could be seen where it is not."
- I agree with the page's reading, and the consequence is small: only unit tests ask in this way, and the loop's program has none. If the agent may later run tests as an order of its own, the two have to be told apart, as `Known.beside` does.
- **How sure:** argument.

### 5. What is not named: builds for the host, and doc tests. Kind 3

- A package used by a build script or a procedural macro is a build of its own: with resolver 2 it has its own features (Cargo book, "Feature resolver version 2"), and its profile can differ. The features are worked out in ploke (`Part { for_tests, for_host }` in `expand/features.rs`), but the table "who asks" does not have this row. The sentence "two uses are one if they are the same build of it" already decides it: **not** the same.
- I found no program in which this gives a wrong answer, since types of the two never meet. It matters for *names*: an item under a feature that only the host has.
- Doc tests are programs too, and use the normal library. Nobody needs them now; one line would say that they are not read.

### Checked and sound

- Code in `tests/`, `examples/`, `benches/` uses the library without `test`, and its unit tests are another crate. `StableCrateId::new` hashes name, `-C metadata`, kind and compiler version.
- `all(probed, windows)` is false on Linux whatever `probed` is, and `switched_off` leaves in what only a script decides (`!includes && !is_by_script`).
- A false line at the top of a file removes the module: `parse_external_mod` adds the inner attributes, and the module is configured once more.
- Keeping such files in search and out of everything else is the right half of the decision.

## 3. Contradictions

| Here | There |
|---|---|
| Section 4, bold rule: "only what exists in the build of that target" | Same section: two builds for the library. Section 7: test items "can still be found" |
| Section 7: a test item "matters only where it hides a name from a glob import" | `2026-12-30_protection-gaps.md`, R11: "calls outside of tests can be led to it", for methods |
| Section 7: "Never treat a condition as false that was not decided" | `design-names.md`, row 12: profile, platform and flags are assumed, and what is left out is only counted |
| Section 4: "with the features that Cargo turns on for it" (of the workspace, by `merge-users.md`) | `design-gate.md` 4.2: features of the order, today `ploke-eval` alone. They differ in one feature today (`test_tables`) |
| Section 6 rejects "a database for each build" | `design-gate.md` 4.2: "One graph for each order". Both can hold (search and check are two things), but no page says so |

## 4. Departures from rustc

| What rustc does | What ploke does | Chosen or happened, why | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Removes a node with a false `cfg` before names (`expand_cfg_true`, `expand.rs`) | Keeps a switched-off *file*, without effect | Chosen by the owner: search and edits | An agent sees the Windows half of its change | Each lookup must ask for it; forgotten once, it is a wrong "clear" | **keep**. Better if the lookup cannot be called without the asker's build |
| The library and its unit tests are two crates, each run with one `cfg` | One target with two builds in one set | Happened: `Builds` was made for macros and stopped there | One reading in place of two | Finding 1 | **change** |
| Settings come from the flags of the run (`default_configuration`) | Development profile and one platform assumed | Chosen, "for now" | No start of rustc | Finding 2 | **change**: pin by order, else doubt |
| Two builds of one library are two crates (`StableCrateId`) | Two for unit tests of a package read alone, one if the workspace is stored together | Happened, from storing each package once | Half the memory | Finding 4 | **unclear**: settled when tests become an order of the gate |
| Refuses what a wrong type shows (E0308) | Takes the types as given | Chosen: ploke reads code that compiles | Simple | None | **keep** |
| rust-analyzer drops the link that closes a circle | Follows it | Chosen | 388 calls more | One rule more | **keep** |

## 5. Sources

| Source | Read |
|---|---|
| Reference, `conditional-compilation` | in full |
| Cargo book: `cargo-targets`, `features` | in full |
| Cargo book: `specifying-dependencies` (development dependencies), `resolver` (feature resolver 2) | only these parts |
| `rustc_expand/src/expand.rs` | only these parts: `expand_cfg_true`, and where a module's file is read |
| `rustc_expand/src/module.rs` | in full |
| `rustc_span/src/def_id.rs` | only `StableCrateId` |
| rust-analyzer: `collector.rs`, `workspace.rs`, `input.rs` | only the places that the page names |
| Issue 14167 | could not get it; only what the two source files say about it |
| ploke: `switched_off.rs`, `not_in_library.rs`, `xtask/src/reach/builds.rs` | in full |
| ploke: `cfg_evaluator.rs`, `impls.rs`, `in_code.rs`, `features.rs` | only these parts |
| Our pages: `design-edition-cfg`, `test-targets`, `design-build-settings`, `design-shared-files` | in full |
| Our pages: `merge-users`, `design-gate` | only these parts |

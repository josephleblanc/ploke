# Which files and packages count in a build

2026-12-31. Covers box **A9** (files that the build switches off) and box **B6** (a package that comes back through its own tests).

| | State |
|---|---|
| B6 | Built. Its tests pass, and rustc found no wrong answer in the calls of ploke that it judged. Not merged yet |
| A9 | Decided by the owner on 2026-12-31, in work. The version that is merged says "it is a doubt" (step 1 below) |

## 1. The question

Rust code means something only inside of one build. The same folder gives several: the library, the library with its unit tests, each program, each file in `tests/`. Before a name or a method can lead anywhere, two things have to be known: which files are in this build, and which packages in it are the same one.

**A file that is switched off.** The first line of a file can say when it counts:

```rust
// main.rs                                       // extra.rs
mod extra;                                       #![cfg(windows)]
struct Cup;                                      impl crate::Cup { pub fn fill(&self) {} }
trait Fill { fn fill(&self); }
impl Fill for Cup { fn fill(&self) { delete_all() } }
fn start() { Cup.fill() }
```

On Linux there is no `extra`, and `start` reaches `delete_all`. ploke keeps the file, because a person or an agent wants to find and edit it. If its `impl` counted as well, `Cup.fill()` would lead to the harmless method, since a method of the type goes before one of a trait. **That is a wrong "clear".**
If the file is only a doubt, nothing is wrong, but calls that rustc answers with one method stay open: 571 method calls in ploke's own code.

**A package that comes back.** `near` depends on `app`, and the tests of `app` use `near`:

```rust
// app/tests/all.rs, with near = { path = "../near" } in [dev-dependencies]
let cup: app::Cup = near::make();                // near returns an app::Cup
cup.take();
```

If ploke takes the `app` under `near` for another package, `cup` has two types that contradict each other, and every call on it is open. If it always took both for the same package, it would be wrong in the unit tests of `app`, where rustc says that they are two types.

## 2. How Rust defines it

- **Reference, [the `cfg` attribute](https://doc.rust-lang.org/reference/conditional-compilation.html#the-cfg-attribute)** (`cfg.attr.effect`): "If any predicate is false, the form is removed from the source code." For a whole crate (`cfg.attr.crate-level-attrs`) the crate stays, without its contents. The text does not speak of a line at the top of a module file; rustc's source does, below.
- **Reference, [`test`](https://doc.rust-lang.org/reference/conditional-compilation.html#test):** the switch is on when the test harness is compiled.
- **Cargo book, [tests](https://doc.rust-lang.org/cargo/reference/cargo-targets.html#tests):** unit tests stand inside of the library. An integration test "is a separate executable binary ... linked with the project's library".
- **Cargo book, [development dependencies](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#development-dependencies):** used "for compiling tests, examples, and benchmarks", and not passed on to packages that depend on this one. [Features](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification): one package has the features that all its users ask for together; with resolver 2, those that only tests ask for count only when tests are built.
- **No text says** that the library is another crate for its own unit tests than for a package that comes back. It follows from the lines above, and rustc 1.101 confirms it: the last program of the test in step 1 is refused with error E0308, "mismatched types".

## 3. How rustc and rust-analyzer do it

**rustc, switched-off code.** `rustc_expand/src/expand.rs`: for each item, `expand_cfg_true` decides the condition, and an item with a false one is replaced by nothing. For `mod extra;` the file is read by `parse_external_mod`. If it brought attributes of its own, the module goes through the same step once more ("we need to re-configure it"), so a false line at the top removes the whole module.
This is before any name is looked up. Only the names of removed items are kept (`append_stripped_cfg_item`), for the hint in an error message. For a crate, `expand_cfg_false` empties the list of items.

**rustc, the same package.** An item is a number inside of a crate (`DefId`). Each crate has a `StableCrateId` (`rustc_span/src/def_id.rs`), made from its name and from what Cargo passes as `-C metadata`. Two builds of one library with different metadata are two crates, and their types are different.

**rust-analyzer, switched-off code.** `hir-def/src/nameres/collector.rs`: `collect_module` reads the attributes at the top of the file. With `CfgDisabled` it reports the code as inactive and makes no module, so nothing below it is collected. For the crate root, `seed_with_inner` does the same. The text of the file stays open in the editor.

**rust-analyzer, the same package.** One crate for each target, also for the library with `test` switched on (`project-model/src/workspace.rs`, `set_test`). It has no second library for unit tests. A dev-dependency that leads back would close a circle, so these links are added last, and the one that closes the circle is refused (`base-db/src/input.rs`, issue [14167](https://github.com/rust-lang/rust-analyzer/issues/14167)). It gives up precision there. ploke does not have to.

## 4. The rule for ploke

> **Every lookup is asked by one target, and sees only what exists in the build of that target.**

**A module does not exist for a target if its condition is false in every build of the target**, whatever the build script could say. Modules inside of it and the files that it leads to do not exist either, nor the `mod` line. Then:

- it gives no name, no trait in scope, no macro and no impl to code outside of it, and it hides nothing;
- a glob import of it brings nothing;
- imports in the graph follow the same rule, so a `use` leads to what rustc takes.

**Which builds:** for the library and its unit tests, the normal build and the one with `test`, each with the features that Cargo turns on for it. For all who use the library from outside, never `test`. So one file can exist for the unit tests and not for a program beside it.

**Code inside of such a file** still sees its own file, so that its types have links and it can be read. All its uses are open, with the cause "switched off?". They are never certain and never "clear".

**What cannot be decided is not off.** A condition that only the build script could decide, if it did not run, leaves the file in, and what it has stays a doubt. A condition like `all(probed, windows)` is decided on Linux: false, whatever `probed` is.

**The same package:** two uses of a package are one if they are the same build of it.

| Who asks | The library that comes back is |
|---|---|
| Files in `tests/`, `examples/`, `benches/`, and programs | the library of the package itself: same types, traits and impls |
| The unit tests inside of the library | another package with the same names |

There is no rule for one name or one trait in either half.

## 5. Form

| | |
|---|---|
| `resolve/switched_off.rs` | `switched_off` and `not_for_others`: two sets of modules for each target, made from the `cfg` values of the package ([one place for them](design-edition-cfg.md)) |
| Names | `ModuleNames` has both sets. It asks before it hands out an item, an import or a glob import, by who asks |
| Impls | `Impls::new` leaves the impls out where it collects them |
| Macros | Each has the builds that contain it since macros are expanded for each build. Expansion runs earlier and does not need the sets |
| Same package | `Known.beside` says for each type, trait and item of a record which one of the graph it is. The unit tests are asked without it |
| Stored | No new table. Links of imports change, so the number of the data format goes up |

**Order:** the sets are known before names are linked, so names, signatures, types and calls all rest on them. The check only sees the result.

**After an edit:** the condition stands in the file, and the features in the manifests. If a manifest changes what is switched on, the package and those that use it are read again. A test turns a feature on and off, in the package and from a package that uses it, and compares the database with a new one.

[Test programs and others as targets](test-targets.md) says how each target gets its own tree, and [files that are used in several places](design-shared-files.md) how one file can be two modules. This page is the answer to question 5 of the first: such files stay in search, and rustc is followed for everything else.

## 6. Alternatives, and why they lose

- **Do not read such files at all**, as rustc. The smallest code, and no special case. But 793 files in 936 downloaded packages have such a line, 633 of them in `tests/`. Nobody could search or edit them, and an agent would not see the Windows half of its own change.
- **Keep them and call it a doubt.** This is what is merged. It is safe, but it leaves calls open that Rust answers, and each question needed its own exception (is there another method for the same type? is it a function or a module?). Several such exceptions were needed within a day.
- **Remove them from the answers at the end.** Then a removed answer leaves a hole: the trait's method that the wrong one had hidden is not found again.
- **A database for each build.** The full answer for several platforms at once. It is parked by the owner, since mistakes there would pass silently in a search.
- For B6, **compare packages by name and version only:** right for test files, wrong for unit tests. **Always two packages:** right for unit tests, and it cost 388 method calls that are now certain.

## 7. What it must never do, and what stays open

- **Never** treat a condition as false that was not decided. A missing impl would be a certain "no", and that can be a wrong "clear".
- **Never** let code of a switched-off file count as "clear".
- **Never** say that two types are the same because their paths are.

Open:
- Two modules of one path, one for each half of a condition (`#[path]` twice), where a package is refused as a whole: R17 in the [list of gaps](../2026-12-30_protection-gaps.md).
- A single item under `#[cfg(test)]` in a file that counts: for outside code its impl is left out, but as a name it can still be found. rustc refuses code that needs it, so it matters only where it hides a name from a glob import. Read from the code, not tried.
- When a whole workspace is stored together, the library is one type for its own unit tests too. Read from the code, not tried. rustc refuses code in which that makes a difference by a wrong type; an impl for only one of the two could be seen where it is not.

## 8. Steps

| Step | Test that fails first | Judge |
|---|---|---|
| 1. Same package (built) | `own_library.rs`: test file, example, unit test, a type that comes through two packages | rustc compiles each program, and refuses the last one |
| 2. Names, and links of imports | `switched_off.rs`: each program has to give one answer where it said `?` | The programs `switched_off_*` in `fool.txt`, run and compared with the calls that rustc compiled |
| 3. Impls | The same file: a method that hides one of a trait, a trait that only such a file implements, one that stands behind `Deref` | `compare-rustc --calls`, `--impls` |
| 4. Undecided, and each target for itself | A build script that did not run: `?`. A file for unit tests only: two answers | rustc for each target |
| 5. After an edit | A feature is turned on and off in a workspace of three | The database is like a new one |

Every function that becomes "clear" by this is compared with what rustc compiled for it.

## 9. Cost

- **B6, measured on ploke:** functions with types that contradict each other 151, now 5; expressions in them 10,126, now 2,188; method calls with exactly one method 192,558, now 192,946 of 238,309.
- **A9:** at most 571 method calls more. How many of them stand inside of such a file, and so stay open, is counted with step 3.
- **Time and memory:** one walk over the modules of a target, and only if a file has such a line. Guess: not measurable. It is measured with the merge.

## 10. To decide by the owner

Nothing. That such files stay in the graph and in search, and count for nothing else, was decided on 2026-12-31.

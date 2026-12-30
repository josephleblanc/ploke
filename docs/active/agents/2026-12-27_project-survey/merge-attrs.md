# Attribute macros, and the derives of serde and thiserror

Lane `attrs` of [MERGE.md](MERGE.md), 2026-12-30. Step 11 of [design-macros.md](design-macros.md). ploke still never runs a procedural macro.

## 1. Attribute macros are recorded

Before, `#[tokio::main] async fn main()` was a plain function, and nothing said that a macro rewrites it. Now it has a row in `macro_call`:
`place = "Attribute"`, `attribute_on` = the function, and in `macro_gap` why the output is not known: `Procedural`, `tokio-macros 2.7.2`, `main`. The function stays as it
is written, with the same ID.

**What is no macro:** the attributes that rustc 1.101 has built in, `rustfmt::`, `clippy::` and the like, `#[test]` and the other macros of the prelude, and helper attributes:
those that a derive on the same item lists (`#[serde(..)]`), and an unknown name after or inside another attribute macro (`#[case]` after `#[rstest]`).

**Shown to an agent:** the tools say for an item, or a type and its impls, "`#[tokio::main] src/main.rs:3`: the output of ... is not known". A search or a lookup of another item in
the module does not list attributes, since most of them make no other item.

**Counted in 981 downloaded packages:** 7,505 calls.

| Why the output is not known | Calls | Most frequent |
|---|---|---|
| a procedural macro that was found | 3,105 | `openssl-macros::corresponds` 1,349, `tokio-macros::test` 787, `tracing-attributes::instrument` 219, `async-trait::async_trait` 172, `rustversion::attr` 77, `zbus_macros::proxy` 52 |
| its package is not on disk | 3,013 | `test_case` 1,862, `coverage-helper` 200, `rstest` 158, `rename_item` 141, `serial_test` 219, `proptest` 107 |
| no such name | 1,374 | 1,064 `tokio::test` in tokio's own tests, which need a feature that is not on by default; the rest is of the same kind |
| the package has no such macro | 13 | `zerovec::derive`, also behind a feature |

**Compared by hand:** 34 of them, one for each name, with the source. 33 have the right item, place and package or gap; for one the script did not find the text.
A first look at such a list showed one fault, older than this lane: a derive or attribute in `tests/`, `benches/` or `examples/` did not see the `use` lines of its own file, so `use serde::Serialize;` there was "not found".
Fixed (`fea1525bf`).

## 2. serde and thiserror

`Serialize`, `Deserialize` and `Error` now make their impls: the header with its generics and bounds, and the methods without bodies. The rules are in
`ploke-mbe/src/modelled/`, one file for each package, taken from the sources of `serde_derive` 1.0.230 and `thiserror-impl` 1.0.69 and 2.0.18.

- The rule is chosen by the package and the name that the path leads to. `rkyv::Serialize` stays a gap. `use serde::Serialize as S` works.
- `macro_call.macro_package` is the version that was read, `serde_derive 1.0.228`. Such a row has `place = "Derive"`, a package and the outcome `Expanded` or `ExpandedVersionGuess`; a built-in derive has no package.
- **Only versions that were compared have rules.** The types made for the tests were expanded with 113 versions (`ploke-mbe/tests/rustc/versions.sh`, results in `versions.txt`):

  | Package | Same impls, so ploke makes them | Not the same, or not compared: a gap `Procedural` that names the version |
  |---|---|---|
  | `serde_derive` | 1.0.177 to 1.0.228, 1.0.230 | before 1.0.177 (the test types use `rename_all_fields`, which is new there); 1.0.229 was never published; any later one |
  | `thiserror-impl` 1 | 1.0.49 to 1.0.69 | 1.0.38 to 1.0.48 write `std::fmt::Display` for `core::fmt::Display`; older ones not compared |
  | `thiserror-impl` 2 | 2.0.1 to 2.0.27 | 2.0.0 has other bounds; any later one |

  Some of these versions leave `#[automatically_derived]` away. The impls of ploke never have it, as those of built-in derives. Before, any 1.x and 2.x got impls. A new version
  needs one run of the script and one number in `ModelledDerive::COMPARED`; a test fails if the list and the results differ.
- A `#[serde(..)]` or `#[error(..)]` that the rules do not know gives the gap `Derive`, "the attribute `x` is not known". None of the 929 packages has one.
- serde puts each impl into `const _: () = { .. }`. ploke has the impl only, in the module of the type.

**Checked:**

| What | Result |
|---|---|
| Types made for this, at least one for each attribute, against `-Zunpretty=expanded` (`ploke-mbe/tests/modelled.rs`) | 114 impls of 114 equal |
| `cargo_metadata` 0.22.0 against rustc, now a pinned package of `compare-rustc` | 669 items: 556 equal, also in their signatures; the 113 others are known differences (57 only for the compiler, 56 `const _`) |
| `cargo_toml` 0.22.3, `cargo-util-schemas` 0.8.2, looked at once | no other difference in names |
| 929 downloaded packages | 1,489 `Deserialize`, 1,417 `Serialize`, 530 `Error` by that name, no failure |

**Not covered:** `deserialize_in_place`, a feature of serde that is off by default.

## 3. Proposal, not built: "signature as written"

For most attribute macros an agent wants to know one thing: can I trust the signature that I see? Their sources answer it for a few:

| Macro | What it does to the function | Can one say it for sure? |
|---|---|---|
| `tracing::instrument`, `openssl_macros::corresponds` | writes every part of the signature again as it was; new body or docs | yes: the signature is as written |
| `tokio::main`, `tokio::test` | takes `async` away, keeps the rest; new body | yes: as written, but not `async` |
| `async_std::main` | drops the parameters | no |
| `async_trait` | other return type, new lifetimes | no, but it could be modelled as a derive is |
| `cached`, `pin_project`, `test_case` | adds items | no: something is missing |

So I propose a closed list of (package, major version, name), as for derives, and a column `macro_call.keeps` with `Signature` or `SignatureButAsync`. Anything else stays unknown. It is
about 40 lines. With it the tools could say "`async` is taken away; callers see a plain function", which matters for `#[tokio::main]` and for calls between tests. The risk is a new version
that does something else, which the major version covers only by convention.

## 4. What changed in storage

New column of `macro_call`: `attribute_on`. (`modelled_on` was in an earlier state of this lane; no query read it.) `place` of lane `typecalls` has two more values and says all that `form` of this lane said: `Items`, `Type`, `Derive`, `Attribute`. Only `name!`
can stand for a type, so nothing is lost, and `form` is gone. IDs of written nodes are as before. The rows of the same source are different, so
`FORMATS` in `ploke-transform/src/schema/data_format.rs` has a new line: a database saved before is refused until its code is indexed again.
The test of the format also asks to raise `STARTING_DB_CACHE_VERSION` in `ploke-eval`. That is not done: it is still 5, and the owner decides.
The line was taken from the merged code, with the columns `place` and `type_id` of lane `typecalls`.

**Together with lane `derives`:** the impls share their types. A type with a parameter stays with its impl; `'de`, `__D`, `__S` and `'_request` (of `thiserror`) count as such. A test
compares the list with all parameters in the made impls; it found `'_request`, which the list by hand did not have.

**Together with calls in types:** an attribute of an item that waits for its types is recorded when the item is. A procedural derive gets `list!(T)` in a field as it is written, so serde gives `T` no bound there; rustc does the same (checked).

## 5. Time

Release build, median of 15 parses, nothing kept between parses. "Before" is `wren/merged` at `14e521c74`. "Whole" and "first file" are two runs of the same program.

| Package | Before | With attributes, whole package read | With attributes, first file read |
|---|---:|---:|---:|
| `reqwest` 0.13.3 | 81 to 86 ms | 276 ms | 114 ms |
| `zbus` 5.15.0 | 319 to 321 ms | 650 ms | 333 ms |
| `cargo_metadata` 0.22.0 | 182 to 190 ms | 221 ms | 102 ms |
| `tokio` 1.52.3 | 417 to 438 ms | 439 ms | 441 ms |
| `syn` 2.0.100 | 358 to 411 ms | 402 ms | 412 ms |
| `openssl` 0.10.83 | 175 to 180 ms | 182 ms | 190 ms |

`#[tokio::test]` made ploke read all 265 files of `tokio` to learn that `test` comes from `tokio-macros`. Now a derive or attribute asks first the file of the library and the modules with
`#[macro_use]` (11 files in `tokio`, since its `pub use` stands in a macro call). The answer counts only if a `use` there writes the name. If a glob or a module that was not read could have it, the
package is read as before. The same holds for `serde`, so `cargo_metadata` is faster than before this lane.

**Same results:** in 987 downloaded packages all 70,985 derives and 7,515 attributes have the same outcome, package and place both ways. The test
`a_name_is_not_taken_from_the_first_file_too_early` has five small libraries, and in four of them the first file alone is not enough; a first version of the change failed it.

Four of the 981 packages cannot be parsed, with the same errors before and after: `fxhash` 0.2.1, `erased-serde` 0.4.6 and 0.4.12 (syntax), `strum_macros` 0.26.4 (two functions with one ID).

## 6. What this lane accepts, and what says so

Nothing that was an error or a gap may be accepted without a word. Checked in the difference to `wren/merged`:

| What | Before | Now |
|---|---|---|
| A missing name in a module with `#[instrument] fn f()` | error `NotFound` | the join with `typecalls` made it "maybe from a macro"; put back to the error, with a test |
| Impls of `serde` and `thiserror` for a version that nobody compared | gap | the first version of this lane gave impls; a gap again |
| The same for a compared version | gap | impls; the row of the derive names the package and version |
| The same without a `Cargo.lock` | gap | impls, with the outcome `ExpandedVersionGuess` |
| `#[from] list!(u8)`: the impl `From<list!(u8)>` | nothing | the call in the impl is a row with a gap, since all other calls are done by then. Its reason, `Circular`, is not the true one. A call that failed in the item itself is repeated with its true reason, as in built-in derives |
| `#[derive(Serialize, Serialize)]`: rustc finds two impls of one trait | gap | the first one makes the impl, the second is a gap that says so, as for built-in derives |
| `#[some_macro] #[derive(Clone)] fn f() {}` | nothing said about the derive | the same: the row is the attribute macro, which gets the derive and can take it away. In the other order rustc refuses the derive, and it is a gap with `place = "Derive"` that names the item in `on_id` |
| An attribute on an `extern` block | gap `Attribute` | gap with the exact reason (`Procedural`, `NotFound`, ..) |
| An attribute of rustc that ploke does not know enough of (`#[coverage]`, `#[optimize]`, `#[cfg_accessible]`, `#[test]`), on an `extern` block, a macro call, a `macro_rules!` or an item made twice | gap `Attribute` | gap `BuiltIn` with its name; the first join had dropped it |
| The same on any other item, which is in the graph as written | nothing | **still nothing**. `#[cfg_accessible(..)]` can take the item away, and `#[test_case]` and `#[bench]` change it. All of them but `#[test]` need nightly Rust. A row for each would close this; the owner decides |
| An unknown attribute after or inside an attribute macro, or beside a derive that cannot be read | nothing | **still nothing**: rustc would refuse it if the macro does not take it away, and ploke cannot know. The text stays on the item |
| An attribute macro on an item that is found by its name | nothing | a row and a gap, shown for the item. A search in its module does **not** list it |

An unknown attribute is the only place where a mistake in the source would pass in silence. It could be a gap of its own, at the price of a row for each `#[case(..)]` and `#[getter]`.

The three refusals of derives (not a type, a second time, a macro in a field of an item with type parameters) were looked for in 993 downloaded packages with 81,039 derives: none.

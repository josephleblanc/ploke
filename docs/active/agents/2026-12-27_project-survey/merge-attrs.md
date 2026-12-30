# Attribute macros, and the derives of serde and thiserror

Lane `attrs` of [MERGE.md](MERGE.md), 2026-12-30. Step 11 of [design-macros.md](design-macros.md). ploke still never runs a procedural macro.

## 1. Attribute macros are recorded

Before, `#[tokio::main] async fn main()` was a plain function, and nothing said that a macro rewrites it. Now it has a row in `macro_call`:
`form = "Attribute"`, `attribute_on` = the function, and in `macro_gap` why the output is not known: `Procedural`, `tokio-macros 2.7.2`, `main`. The function stays as it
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
- `macro_call.macro_package` is the version that was read, `serde_derive 1.0.228`. The new column `modelled_on` is the one whose rules were used.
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

New columns of `macro_call`: `form` (`Bang`, `Derive`, `Attribute`), `attribute_on`, `modelled_on`. IDs of written nodes are as before. The rows of the same source are different, so
`FORMATS` in `ploke-transform/src/schema/data_format.rs` has a new line: a database saved before is refused until its code is indexed again.
The test of the format also asks to raise `STARTING_DB_CACHE_VERSION` in `ploke-eval`. That is not done: it is still 5, and the owner decides.
The line was taken from the merged code, with the columns `place` and `type_id` of lane `typecalls`.

**Together with calls in types:** an attribute of an item that waits for its types is recorded when the item is. A procedural derive gets `list!(T)` in a field as it is written, so serde gives `T` no bound there; rustc does the same (checked).

## 5. Time

Release build, median of 15 parses, two rounds each. "Before" is `wren/merged` at `14e521c74`, with nothing kept between parses.

| Package | Before, first scan | Now, first scan | Now, packages kept |
|---|---:|---:|---:|
| `reqwest` 0.13.3 | 81 to 86 ms | 268 to 275 ms | 67 ms |
| `zbus` 5.15.0 | 319 to 321 ms | 602 to 635 ms | 84 ms |
| `cargo_metadata` 0.22.0 | 182 to 190 ms | 204 to 218 ms | 75 ms |
| `tokio` 1.52.3 | 417 to 438 ms | 428 to 439 ms | 394 ms |
| `syn` 2.0.100 | 358 to 411 ms | 393 to 408 ms | 362 to 373 ms |
| `openssl` 0.10.83 | 175 to 180 ms | 180 to 181 ms | 179 to 190 ms |

The first scan of a package that uses `#[tokio::test]` now reads `tokio`, about 170 ms of the 190 ms more in `reqwest`: only its `lib.rs` says that `test` comes from `tokio-macros`. The later scans of
the app keep it (lane `cache`). "Before" was not measured with kept packages. A way to save it, not tried: read only the files that lead to the name.

Four of the 981 packages cannot be parsed, with the same errors before and after: `fxhash` 0.2.1, `erased-serde` 0.4.6 and 0.4.12 (syntax), `strum_macros` 0.26.4 (two functions with one ID).

# Design: run each procedural macro, record what it made, read it in its place

2027-01-01, box A11, branch `local/night-a11`. Follows [the research](../2026-12-30_generated-code.md), whose parts about a sandbox are overtaken: the owner decided that a macro is clear or not allowed, and that
its output is recorded, put in its place and judged like written code. Everything under "Seen" was printed by rustc 1.101.0 for a small crate with planted macros, or stands in its source; the rest says "not tried".

## State

| Part | State |
|---|---|
| A build that records (`cargo xtask record-macros`) | not built |
| Slice a: derives on items outside of bodies, own workspace | not built |
| Slices b to e: attribute macros, `name!`, in bodies, outside packages | not built |
| Judgement of the macro packages (box J2) | not here; its place is `RunPermit` |

## The way, in short

1. **rustc runs the macros, in an ordinary build, and we listen.** `cargo check` runs with `RUSTC_WRAPPER` set to our program. When rustc is asked for a library of macros, the wrapper hands it a copy of the root file in which each entry function first writes down its
   input, then calls the original, then writes down what came out. All other files are links to the originals. Every other call goes through unchanged, with the name of a file to write to.
2. **The record holds rustc's input, not ours.** ploke works out the input of each call from the source and looks for a record with that input. If ploke is wrong about the input, there is no record, and the call stays open. This is the main reason for this way: a mistake in
   ploke costs an answer and cannot give a wrong one.
3. **The output is a text with a table**, like that of a `macro_rules!`: for each token, whether it was copied from the input (then it keeps its place in the file and its context), or made, and with which hygiene. It goes the way of all made code: visited, lowered, looked up, stored.
4. **Again, until nothing is new.** What a macro makes can have calls. They were recorded in the same build, since rustc expanded them too.

## 1. How a macro is run with stable tools

| | Tried | Result |
|---|---|---|
| A. A program of ours calls the functions of the macro package | yes | `proc_macro` panics outside of rustc: "procedural macro API is used outside of a procedural macro". rustc also refuses `#[proc_macro_derive]` in a package that is not `proc-macro`. So the source has to be changed, every `proc_macro::` type replaced by one of `proc-macro2`, and then the tokens are not rustc's: in the research 105 of 12,499 answers differed in a backslash and 16 failed |
| B. A macro package of ours calls the functions of the other one, in a build of a generated package with one item in it | no, by reading | The tokens are rustc's. The input is what ploke wrote into the generated package, so a mistake of ploke in the input (a `cfg`, an order) gives an answer that looks right |
| **C. The normal build, with recorders in the macro packages** | yes | rustc's tokens and rustc's input. Costs one `cargo check` with a target folder of its own; after an edit Cargo builds again what the edit changes |
| D. Reading what the normal build left | no, by reading | Only `-Zunpretty=expanded` shows it: unstable. It is the judge (7) |

**What a user needs:** nothing new. Cargo, the pinned rustc and the sources of the packages are needed for any build. The wrapper is a setting of stable Cargo.

**What is different in C from a build without it:** the macro's own line numbers (`line!()` in the macro package), and that `Span::call_site().file()` and the like are as before, since the code that calls is not touched. The macro runs in rustc as always: same process, same
environment variables, same working folder. `CARGO_MANIFEST_DIR` is the one of the original, and files that the macro reads by it are the same.

What a macro can see or make, and what the record does with it:

| | Seen | In the record |
|---|---|---|
| `call_site`, `mixed_site`, a token's own span | `Debug` of a span is `#68 bytes(1572..1586)`: a number for the context, and the place. Each call has two contexts of its own. Stable Rust cannot compare spans otherwise | Each output token says: this token of the input, call site, mixed site, or "context of that token of the input". A span that fits none makes the record unusable |
| `def_site` | unstable | cannot occur |
| Text of tokens | `to_string` of a whole stream keeps comments (`/// doc`), single tokens do not | kind and text of each token |
| `'a` | `'` joint, then `a` | one lifetime |
| Joint punctuation | rustc says joint only before another operator; `proc-macro2` outside of rustc also before `'` | kept in the output, not compared in the input |
| Groups without brackets | around each `$e:expr`, `$t:ty`, `$v:vis`, `$l:lifetime`, `$m:meta`; not around `$n:ident`. Two around one thing become one | see "Groups" |
| Comments for documentation | `#[doc = " text"]` with escapes, for lines and for blocks | compared by the value of the text |
| Literals, `r#type` | as written | the text |
| `$crate` | a name with the text `$crate` | a token of the input, which knows its package. One that is none of the input makes the record unusable |
| Environment variables, files, clock | the macro can read them, and stable Rust does not tell | (3) |
| A panic | rustc reports it and goes on | the call has no answer |
| `compile_error!` in the output | is code like other code | stays a gap with its name |
| `proc_macro::tracked_env`, `tracked_path` | unstable | cannot occur |

**Groups.** rustc's parser does not look at a group without brackets that comes out of a procedural macro (`InvisibleOrigin::skip` in `rustc_ast/src/token.rs`), but one that is still as `macro_rules!` made it counts. The record cannot tell them apart. So a group counts as nothing where it makes no
difference: one token tree, or words without an operator. In all other cases the record is not used.

## 2. The input, as rustc gives it

Read in `rustc_expand/src/expand.rs` (`take_first_attr`, `expand_invoc`), `rustc_builtin_macros/src/derive.rs` and `cfg_eval.rs`; each line seen in the record of the planted crate.

- On the item itself, every `cfg` and `cfg_attr` comes first, wherever it stands. `cfg` that holds is gone, `cfg_attr` is replaced by what it adds.
- Then the attributes that are macros, in the order of the text. `derive` is one of them.
- **A derive** gets the item without its own `#[derive(..)]` and those before it. **Those after it are still there**, and so are attribute macros after it, `#[repr]`, comments, and helper attributes. All entries of one `#[derive(A, B)]` get the same.
  Inside of the item, what a `cfg` excludes is gone with the comma after it, `#[cfg(..)]` that holds **stays**, `cfg_attr` is replaced.
- **An attribute macro** gets what is in its brackets, and the item without this attribute. Inside of the item nothing is evaluated: `#[cfg(any())] gone: u8` is still there. A derive above it has run already and is gone; one below it is in the input, and runs on what the macro gives back.
- **An inline module** is given as written, with the macros in it not expanded. `mod name;` is refused for attribute macros on stable.
- **`name!(..)`** gets what is in its brackets, as tokens that nobody has expanded.
- An item that a `macro_rules!` made has the words of both, each with its context, and groups around fragments.
- In bodies, in impls, traits and `extern` blocks it is the same. Attributes on statements that are no items, and on expressions, are unstable for macros.

A derive below an attribute macro gets what that macro made. ploke's input for it, taken from the written item, still has the attribute, so it equals no record. This is right: the derive stays open until slice b.

## 3. When a record counts

A record that does not count is as if it were not there. All of this has to be the same as now:

| | How it is checked |
|---|---|
| The macro and all it is built from | Package with version, found by ploke's own lookup of the name. `Cargo.lock`, byte for byte, which has the version and checksum of each package. For a package that is not a download: a hash of all files in its folder, and in the folders of what it needs by path |
| Features | The manifests of the workspace and its members, byte for byte. They decide the features of all packages, with the command, which is always the same |
| The toolchain | Its release, and `rust-toolchain.toml` |
| Settings | `.cargo/config.toml` in each place where Cargo looks |
| Who calls | The package with its version: `CARGO_PKG_NAME` and the like come from there |
| The input | Each token, in full. Not compared: joint marks and groups without brackets. If that lets two records fit that say different things, none counts |
| The same input with two answers | None counts. This also finds macros that answer differently in the library and in its tests, by chance or by the clock, if the build asks twice |

Too strict on purpose: a change in `Cargo.lock` makes all records old. The build that records is then needed again.

**Not seen: what a macro reads beside its input**, as environment variables that Cargo does not set, files, or the clock. Stable Rust has no way to ask. Reading is what box J2 has to judge in the source of the macro; until then this is an assumption: the macros of this workspace do not do it in a way that matters.
Also not seen: `RUSTFLAGS` in the environment.

**Permission.** The wrapper compiles a macro package only if it is on the list of a `RunPermit`. The type has private fields and one maker, `RunPermit::from_build`: what the build of this workspace with this lock file runs already. It lists the packages of `Cargo.lock` and the members. Box J2 adds a maker that judges, and removes this one.

**The record is not protected.** It is a file in `target/`, as what build scripts said is. Before the loop relies on it, it has to be where the loop cannot write (B3, C1).

## 4. Hygiene

`quote!` writes call site: such a name is looked up as if the caller had written it. Mixed site is that of `macro_rules!`: locals, labels and `$crate` belong to the macro, all else to the caller (`rustc_span/src/hygiene.rs`, `Transparency::SemiOpaque`). Seen: a struct with a mixed-site name is found by the caller.

So ploke needs what it has for `macro_rules!`: a `Context` for each token. Call site is the context of the call; mixed site is a new one, with a mark for this call; a token of the input keeps its own. The code that tells locals apart is the same.

## 5. Order

- A name of a macro can come from what another macro made. ploke expands items in the order of the text, and waits for names that are not known. Derives are last, since "a derive defines no macro". A procedural derive could: it can make `macro_rules!`, `use` and `mod`. **So a recorded derive that makes one of these outside of a block is not read, and stays open.** The same for a `name!` outside of a block, since it could make them.
- What a derive makes can have derives (`ExpectedData` writes `#[derive(Debug, Clone, PartialEq)]`). They go through the same loop, until nothing is new.
- Attribute macros and `name!` (slices b and c) make names like a `macro_rules!` does, so they go into the walk and not to the end.

## 6. Where it lives

- **In the graph** as what a macro call made: each item has the place of the call, the call has the text. `DerivedBy::Recorded` is the third answer to "whose code does a derive put here", beside the compiler and a package whose rules ploke knows. Its methods have code.
- **IDs** of the impls change, since `serde` puts its impl into `const _: () = { .. }` and ploke now reads that as it is.
- **Search**: as for the other derives, a method has no text of its own. Who asks finds the call and the derive in the file. Edits go there.
- **Rules (A5)** stay for what has no record: a project that was never built with the recorder, and an item after an edit. They give headers without code.
- **An edit** changes the input of the macros on that item. Their records do not fit any more, and `record-macros` has to run again: Cargo then builds the packages that the edit changes. An edit in a macro package makes its records old in all packages.

## 7. How a wrong record is found

1. Two runs: the recorder says the same twice.
2. `compare-rustc --recorded`: the impls of each recorded derive in the graph against `-Zunpretty=expanded` of the same package, as `--derived` does for the built-in ones, with `RUSTC_BOOTSTRAP=1` and the real macros, without our wrapper. It is a judge only.
3. The rules of A5 against the record: each says which impls a derive makes.

## Not tried, and open

- Macros whose entry functions are made by a `macro_rules!`: the wrapper counts them and has no record for them.
- Edition 2015 in the package that calls (none in this workspace).
- A package that is asked for twice, for the host and for the target. The records of both are taken.
- Time and size on the whole workspace: below, once it is built.

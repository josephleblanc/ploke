# Review: design-macros.md

Code read at `926048849` (`wren/m-all`; up to `41c4b73d5` only one file was reformatted). What ploke does is **read, not run**. rustc is 1.101.0; programs are in `reviews/work-macros/t/`.

## 1. In short

- The base is sound: source order in a file, open files, path lookup in a loop, and matching, follow sets and transcription, which I compared with rustc by reading both, and found equal.
- One idea is wrong in general form: **which package and which edition a token is from is given up too early.** rustc keeps both with each token until the name is resolved. ploke turns the package into a word (`::tool`) and the edition into one value for the definition or the target. Findings 1 to 3 all follow from this, and each can end in a wrong "clear".
- Change that before more is built on made code. The rest are small repairs.

## 2. Findings

### 1. `$crate` becomes the name of the library, and another package can have that name (kind 1 and 2)

**What is wrong.** Macro lookup keeps the package (`Home`), which is right. But for the result, `Rules::expand` (`expand/mod.rs:1886`) and `bodies.rs:515` call `with_crate_names`, which writes `::<library name>`. From there on it is a path like any other.
**What decides then.** `known/packages.rs`, `PackageRecords::known`: first the names that the caller's own manifest gives; only for a name that is not among them, the packages further below. So there are three cases:

| The caller | Result |
|---|---|
| does not know the name, one package below has it | right |
| does not know it, two versions below have it | a gap, right (the entry becomes `None`) |
| **has that name for another version, or for another package by a rename** | **the caller's one: wrong, without a gap** |

**Smallest case** (`t/dc`). `mid` depends on `tool` 1 and passes on its macros. The user depends on `mid` and on `tool` 2.
```rust
mid::call!();      // a macro of tool 1: () => { $crate::X.run() }   rustc: "tool 1 (danger)"
tool::X.run();     //                                               rustc: "tool 2"
```
ploke links both to `tool` 2. If only version 1 is dangerous, the first is cleared. The same holds for types: `mid::holder!(H)` with a field `$crate::X`.
**How sure.** rustc ran the program. ploke: read in the code; I found no comparison of the package behind the name with the package of the token.
**Rule.** A path that starts with `$crate` carries the package, as a value and not as a word, until the link is made. `::name` is only for showing it to people. This also removes the known hole of edition 2015 (ignored test at `made_links.rs:210`), where `::tool` can be a module.
**This confirms the finding of the other review**, with the limit in the table: it needs a *direct* dependency of the same name.

### 2. The edition of a macro that a macro of another package has made (kind 1 and 2)

**What is wrong.** At item level the edition of a definition is that of the package in which the definition *stands* (`expand/mod.rs:1866`). In rustc it is that of the token `expr` or `pat` in `$x:expr`: `mbe/quoted.rs:405-414`, "if the span is from an expansion, `span.edition()`". rust-analyzer does the same (`hir-expand/src/declarative.rs`, `ctx_edition`).
**Smallest case** (`t/ed`). Package `outer` has edition 2021, the user 2024.
```rust
outer::make!(here);  // makes: macro_rules! here { ($e:expr) => { tame() }; (_) => { danger() } }
here!(_);            // rustc: the second rule, since `expr` of 2021 does not take `_`
```
ploke reads `here` with 2024 and takes the first rule. The same with `$p:pat` and `1 | 2` over the border 2018/2021.
**Inconsistent inside ploke:** for macros defined in bodies, `edition_at` (`bodies.rs:400`) asks the mark of the token, and is right.
**How sure.** rustc ran it (with harmless bodies: "second arm"; the same macro written in the user package gives "first arm"); ploke read in the code.
**Rule.** The edition belongs to the token that asks for it. For a definition that was made, take it from the mark of each fragment name. `ItemMark` has the edition already.

### 3. `::a::b` in made code follows the edition of the target (kind 1, rare)

**What is wrong.** rustc asks the edition of the path's own token (`rustc_resolve/src/ident.rs:1970-1976`): 2018 or later means "a package"; a 2015 token in a newer crate means "the crate root, then the packages". ploke asks the target once (`paths_from_root()`, in `bodies/names.rs:539` and `type_resolution_v2.rs:845`).
**Smallest case** (`t/ed`, `pathuser`). A macro of a 2015 package makes `::tool::run()` in a 2021 crate that has both `mod tool` and a package `tool`. rustc runs the *module*; ploke links the *package*. The other direction is wrong too.
**The page says** (line 105) that only the definition has an edition, and that the price is a parse error, "a named gap". That is not so: this case parses in both editions and only means something else.
**How sure.** rustc ran both directions; ploke read in the code.
**Rule.** As in 2. Until then: a path that starts with `::`, was made by a macro of another edition group (2015 / later), and has both meanings, is a gap.

### 4. `include!` takes `concat!` and `env!` by their last word (kind 1, very rare)

`include.rs:74` compares the last word of the path. An own `macro_rules! concat { .. => {"two.rs"} }` makes `include!(concat!("one", ".rs"))` include `two.rs`; the same with `crate::my::concat!` (rustc ran both, `t/inc`). ploke reads `one.rs`.
Section 7 has the right rule for derives: "Is it the real one? Not by its last word." **Rule:** every built-in macro is found through the one lookup. If the name leads elsewhere, expand that macro or give a gap. rustc does the first (dev guide, "Eager Expansion").

### 5. Words of a macro and of the macro that made it are not told apart outside of functions (kind 2, known)

`design-body-macros.md` says so. It is missing on this page, whose table says "names of items are not hygienic, so nothing is needed". That holds for items, but not for the *variables* `$x` and the locals of a macro that was made by another one: `without_contexts()` drops the marks when the rules are read. It needs a macro that makes a macro and the same word on both levels. It ends with 2 if the marks stay on the tokens.

### Looked for and not found

Fragments that come back as one token tree (the kinds that rustc keeps open, `ident`, `lifetime`, `tt`, are open here too); `$crate` through several packages in *macro* lookup; `macro_use` over files and its order; `local_inner_macros`; calls as items, in `impl`, trait and `extern`, in types; `cfg` on calls. The depth limit is the largest of all targets, which is harmless, as code that compiles never reaches its own. The limit of 2 million tokens ends in a gap.

## 3. Contradictions

| Here | There |
|---|---|
| `design-body-macros.md:21`: if the caller "means another package by that name, the path is a gap ... It is never a link to another item" | The code has no such check (finding 1). This is the most important one: it is a promise of safety that does not hold |
| Line 105: one edition for each definition | `bodies.rs:400`: by token. The page describes the wrong half |
| Line 130: "No invisible groups", parentheses in the text | The code has `Bracket::Fragment` with a kind, as rustc. The code is right |
| Line 87: 'No "undetermined" state' | The notes at 282 and 295: files wait for names, and `ExpandedUnsure` exists |
| Line 307: "`[patch]` in a manifest is not looked at" | `packages.rs` handles `[patch]` with a `path` in the root manifest |
| Lines 306 and 214: features "for this package alone"; `Ambiguous` | Features come from the real build (`Build::find`), guesses are marked |

Someone who builds from this page builds the older design. The text above the "As built" notes needs the corrections in it.

## 4. Departures from rustc

| What | rustc | ploke | Chosen? Why | Gain | Cost | Verdict |
|---|---|---|---|---|---|---|
| Package of `$crate` | In the token's span until resolved (`resolve_crate_root`) | A word after expansion | Happened: `syn` needs text | None that a side table would not give | Finding 1 | **change** |
| Edition | Per token (`SyntaxContext::edition`) | Per definition; per target for paths | Chosen, with a wrong idea of the cost | One value fewer | Findings 2, 3 | **change** |
| Built-in macros in `include!` | Resolved and expanded first | Last word | Happened | Some lines | Finding 4 | **change** |
| Marks on macros made at item level | Kept | Dropped | Known, open | Simpler `Rules` | Finding 5 | **change**, with the edition |
| Order | One queue for the crate, retried (`fully_expand_fragment`) | Source order in a file, files wait for each other | Chosen: parallel files, stable numbers of impls | Time; the textual scope is always complete | Files that wait for each other: gap `Circular` | keep |
| Two meanings of a name | Error E0659 | Looked up again at the end, gap `ChangedMeaning` | Chosen; that code does not compile anyway | – | – | keep |
| Result of a macro | Tokens with spans | Text with a table | Chosen: `proc_macro2` spans cannot leave a thread | Any thread; text to show | Everything not in the table is lost, see 1 | keep, with package and mark in the table for as long as names are open |
| Attribute macros | Run, replace the item | Item stays as written, gap | Chosen: no foreign code is run | Safe | All under it must stay open, see the review of derived code | keep |
| Procedural macros | Run | Never, gap | Chosen | Safe | Stays open | keep |
| `cfg(test)` | One way for each build | Both, with `Builds` | Chosen | One graph | A second answer for each name | keep |
| Time a definition is checked | When defined | At the first call | Chosen; it compiles | Time | None | keep |
| Size | No limit | 2 million tokens, gap | Chosen | Memory | None seen | keep |
| `${count(..)}`, `macro` 2.0 | Unstable | Gap | Chosen | – | `std` uses them | keep |

## 5. Sources

**In full:** the page; `design-body-macros`, `design-macros-wren`, `design-macro-expansion`, `design-edition-cfg`; Reference `macros-by-example`, `procedural-macros`, `names/scopes`; dev guide `macro-expansion`, `name-resolution`, `ast-validation`; RFC 550, 1561, 1584 (1584 only says that hygiene will come in another RFC, so it settles nothing); rustc `mbe/{macro_rules, quoted, macro_parser, transcribe, macro_check, metavar_expr}.rs`, `mbe.rs`, `rustc_expand/src/config.rs`, `rustc_resolve/src/macros.rs`; ploke `ploke-mbe/src/{lib, rules, matching, follow, transcribe, fragment, expression, tokens, error}.rs`, `expand/{mod, scope, include, select, words, names_only, bodies, types, version}.rs`.
**Only these parts:** rustc `expand.rs` (1-1330 and 2010-2560), `base.rs` (outline only), `module.rs` (60-306), `placeholders.rs` (1-60), `build_reduced_graph.rs` (1080-1578), `hygiene.rs` (1-1500), `ident.rs` (the edition rules only); rust-analyzer `mbe/src/{lib, expander, parser}.rs` (most), `hir-expand/src/{declarative, eager, hygiene}.rs`, `collector.rs` (1190-1860); ploke `expand/{names, packages}.rs` (most), `known/packages.rs` (most).
**Not read:** rustc `mbe/diagnostics.rs`, `proc_macro*.rs`, `stats.rs`, `build.rs`; rust-analyzer `matcher.rs`, `transcriber.rs`, `fixup.rs`, `builtin/fn_macro.rs`; ploke `expand/features.rs`, the copied macros of `std`.
**Could not get:** `rustc_parse/src/parser/nonterminal.rs` (not in the local copy), so "can this token start a fragment" was compared through the Reference and the callers only.

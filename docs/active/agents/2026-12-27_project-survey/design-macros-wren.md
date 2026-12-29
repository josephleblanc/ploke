# Macro expansion: review of the design, and a plan

Nothing was built or run. SP = `crates/ingest/syn_parser/src`, V = `SP/parser/visitor`, MBE = `crates/ingest/ploke-mbe/src`.

## Where the design of 12-28/29 is wrong

1. **"All tokens from one unbroken piece" refuses tokio.** `cfg_windows!` and its siblings emit `#[cfg(..)] $item` (`tokio-1.52.3/src/macros/cfg.rs`), so each item starts with tokens of the macro. `ast_struct!` in `syn` writes the `#[ ]` around each attribute itself.
2. **"Same visitor, merged like a file" loses items.** `register_in_module` looks up the module in its own graph. If it is missing, it warns and drops the item (`V/code_visitor.rs:698-750`). Methods live inside `ImplNode` (`SP/parser/nodes/impls.rs`), which `append_all` cannot reach.
3. **"IDs need nothing new" is wrong for repeats.** The `#n` counter lives in one `VisitorState` (`V/state.rs:56-76`). Two calls that each make `impl Foo {}` or `const _` are valid Rust, but would share an ID and the package would be refused (`SP/parser/graph/unique.rs:44`).
4. **"All calls of one pass run in parallel" can pick the wrong macro.** An earlier call may define a macro of the same name.
5. **The present walk has no textual order.** `ModuleFiles::find` is breadth first over `mod` edges only (`SP/resolve/module_files.rs:148`).
6. **ploke-mbe "already reads the rules" only in part** (section 2).
7. **Standard-library macros are not covered.** `thread_local!` is a `macro_rules!` used in hyper, reqwest and rayon-core. `rust-src` is not installed here, so its rules cannot be read.

## 1. Token form

**What `proc_macro2` 1.0.106 does here** (`span-locations` is on, `Cargo.toml:99`):
- The source map is `thread_local!` (`fallback.rs:326`). `Span` and `TokenStream` are not `Send` (`marker.rs:12`, `tests/marker.rs:53-54`), so a file result holding them cannot leave rayon: a compile error, not a quiet fault.
- On one thread, an item's span is first token joined with last (`quote/src/spanned.rs:28`). Same file: the range covers everything between macro and call. Different files: only the first token (`fallback.rs:622-641`). Both look valid and are wrong.
- `invalidate_current_thread_spans` is never called, and the parse threads are static (`V/mod.rs:1281`). So the text of every parsed file stays in memory. With dependencies this matters.

| Alternative | Result |
|---|---|
| A. `proc_macro2` throughout | Loses: cannot cross threads; wrong joined ranges |
| B. Expand to text plus an offset map, like rust-analyzer's `SpanMap` | Loses: text cannot hold the invisible groups around `$e:expr`, which precedence and nested matching need |
| C. Own tokens | **Chosen** |

C in three forms:
- **Stored per file:** the text of each definition and call, plus its start byte. It is `Send` and no larger than the source. It is lexed again when expanded.
- **Working:** a flat array of kind, text, spacing and `Origin { piece, index }`. Matcher and transcriber copy the origin unchanged.
- **To `syn`:** lex a filler of n one-character tokens and give token i the span of character i. Then `item.span().byte_range()` is a range of token numbers, and joins always work. Invisible groups survive. This is from reading; the first test must prove it.

## 2. Matcher

- **Algorithm:** rustc's, with parallel positions over a flat matcher, committing at a fragment (`macro_parser.rs`). rust-analyzer ports the same. A fragment that fails to parse ends the call; no later rule is tried.
- **Fragments:** `syn` on one `ParseStream` for the whole call, with `fork` per rule. One `parse2` per fragment would be quadratic for `$($item:item)*`.
- **Before each fragment:** rustc's `nonterminal_may_begin_with` table on ploke's own tokens. `expr` and `pat` follow the edition of the definition. `stmt` without `;` and `vis` need own code.
- **Transcriber:** fragments go into invisible groups, except `tt`, `ident` and `lifetime`. An unknown `$x` is emitted as written, which nested `macro_rules!` need.
- **`$crate`:** carries a package key. It becomes `crate` at home, otherwise a reserved name that is mapped back.
- **Limits:** depth 128 or `#![recursion_limit]`.

**ploke-mbe has** rule splitting, repetitions and 15 fragment names. **It lacks:**

| Gap | Place |
|---|---|
| Matcher and transcriber | - |
| Any position | `ir.rs:20-38` |
| Spacing of punctuation | `Op::Punct(char)` |
| Separators of two characters (`=>`, `::`): refused | `parse.rs:230-240` |
| `$crate` as its own case (now a variable) | `parse.rs:170` |
| `${..}` and `$$` | `parse.rs:174` |
| `$x` without a kind in a matcher: accepted | `parse.rs:215` |
| Edition, `guard`, `attr`/`derive` rules | `ir.rs:71` |

One bad rule discards the whole macro (`parse.rs:37-40`). Instead, keep it as `Rule::Unreadable { at, reason }`. Matching stops with that error if it gets there, because skipping it could choose a later rule.

## 3. Scope and lookup

Each file yields an ordered list per module: definition, call, `mod`, `use`, `extern crate`. The walk is depth first in source order. A single name is looked up in this order:

1. Textual scope.
2. The module's macro names.
3. `#[macro_use] extern crate`.
4. Standard library.
5. Built-in.

rustc reports a conflict between 1 and 2 as an error.

- **Expand in parallel, commit in source order.** At commit, repeat the lookup. If an earlier call has defined the name since, expand again. An unresolved name waits; no progress means a named gap.
- **Paths:** `#[macro_export]` puts a macro at the crate root. `use` and globs are followed for macro names only, since `link_imports` runs later. `local_inner_macros` must be honoured.
- **Missing data:** `ImportNode` has no attributes, so `#[macro_use] extern crate` is lost today.
- **Dependencies:** a `MacroIndex` per locked version, edition and feature set, made by the same per-file parse and walk. Task 5 then stores the graphs of the same run.
- **Standard library:** a small table in ploke for macros that make items.

## 4. From expansion to graph

- Add `expand_package` between `ParsedFiles::collect` and `merge_targets`. The visitor gets a seeded state: file, guessed module path, owner, inherited `cfg`s. It returns a `Fragment` whose items are attached to the owner, also inside an impl or trait.
- **IDs:** unique kinds use the same formula, and no existing ID changes. For repeats (impls, `const _`, `use`, macros) the number counts within a key: hash of the call's text plus its count among equal calls. A call inserted elsewhere then moves nothing. A named item made twice stays an error, with both calls named.
- **Types:** a fragment can create a type node its file already has. Merge equal ones by ID; a different payload is an error.
- **`cfg` in the output:** the visitor evaluates it with the calling crate's settings, as rustc does.
- **`mod` lines:** use the `Place` of the call's file. Files under `src` are parsed already; others are parsed on demand.
- **Shared files:** expand per target and keep the first result, as paths do now. A difference is reported.
- **Bodies:** ADR-024 keeps them out of the graph. The engine accepts statements, expressions, patterns and types, and each function records its scope position. Task 7 expands on demand.
- **Edition 2015:** those files use `syn` 1 (`V/mod.rs:864`), so both visitors need the hook.

## 5. Origin

```rust
pub struct SourceRange { /* private: file, start, end */ }
pub enum Origin {
    File(SourceRange),
    InCall { written: SourceRange, call: MacroCallId, added: AddedAttributes },
    Made { call: MacroCallId, from: MacroSource }, // node, dependency, std, derive
}
```

- **`InCall` rule:** remove leading attributes that come from the macro. The rest must equal, token by token, one unbroken stretch of the call. This accepts the tokio wrappers and plain `ast_struct!`. It refuses `ast_struct!` with `#full`, because the call has a token the item lacks.
- **Mixed items** are `Made`; the tool offers the call.
- `origin` replaces `span` in the nodes, so every reader must handle all cases. `MacroCall` gets a typed ID and a table.
- **Database:** `span` becomes empty for `Made`. `get_byte_offsets` (`ploke-db/src/result/mod.rs:232`) must return an error instead of panicking.
- **Edits:** `WriteSnippetData` has public byte fields (`ploke-core/src/io_types.rs:176`). Replace them with an `EditTarget` that only `ploke-db` can make.
- **Limit:** `Edit::Splice` takes raw bytes from the model (`ploke-tui/src/rag/tools.rs:807`), and insertions compute their own. Types cannot stop these; they need a check for overlap with protected ranges.
- After an `InCall` edit, expand again and require exactly the new item.

## 6. Derives

- The rules emit tokens that go through the same visitor. The derive's path is looked up first, since `Debug` may be another crate's.
- **Built-in:** Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, with rustc's bounds. 85 of the 1,380 derived items are `StructuralPartialEq` and `TrivialClone`, internal to the compiler (question 5).
- **Common:** Serialize, Deserialize, Error, each tied to package and version range. Outside the range: a named gap.

## 7. Cost

Only estimates; measure peak memory and time on the 12 crates.

- **Stored:** at most the source text of calls and definitions. Working tokens live for one expansion.
- **Time:** one lex per call, and one parse per expansion.
- **One-line edit:** a rescan already parses the whole crate and writes only differences, so expansion repeats too.
- **Cache:** the `MacroIndex` of dependencies. **Do not cache** local expansions until measured. If needed later, key by rule text, call text and edition; origins are relative, so moved lines keep the entry.
- **Fix first:** clear the span map after each file.

## 8. Checks

| Part | Check against rustc | What it misses |
|---|---|---|
| Matcher, transcriber | Saved expansions of small macros, compared as tokens | Forms nobody wrote a case for |
| Scope | File lists; items | A wrong macro giving equal names |
| Items | `compare-rustc` | Bodies, bounds, visibility, `use`; impls that differ in generics; other features |
| Origin | Bytes of `InCall` equal the item | Whether an edit survives, hence the second expansion |
| Derives | Impl headers with bounds, saved from rustc | Versions not saved |

`compare-rustc` must change first. It reparses each impl from its file bytes (`xtask/src/compare_rustc.rs:503-505`), which fails for `Made` impls. It also needs a cause per missing item.

## 9. Steps

**Only ploke-mbe:**

| # | Step | Needs |
|---|---|---|
| M1 | Flat tokens, lexing with origin, `Send` test | - |
| M2 | New rule reader | M1 |
| M3 | Bridge to `syn`, filler spans, `InCall` rule | M1 |
| M4 | Matcher | M2, M3 |
| M5 | Transcriber, `$crate`, `${..}` | M2 |
| M6 | Expected cases saved from rustc | - |
| M7 | Built-in derives | M3 |

M2, M3 and M6 can go side by side, then M4, M5 and M7.

**Others:**

| # | Step | Files | Needs |
|---|---|---|---|
| S1 | Clear span map | `V/mod.rs` | - |
| S2 | Causes, no reparse | `compare_rustc.rs` | - |
| S3 | Ordered list, stored text, attributes on `extern crate` | both visitors, `state.rs`, `nodes/{macros,import}.rs` | Task 3 step 6 (same files) |
| S4 | `Origin`, `EditTarget`, call table | `nodes/*`, `ploke-transform/schema`, `ploke-db`, `ploke-core`, `ploke-tui`, `ploke-io` | Task 3 steps 5 and 6 (schema) |
| S5 | Scope walk and lookup | new `SP/expand/`, `module_files.rs` | S3 |
| S6 | Fragments in modules | `V/*`, `parsed_graph.rs` | M4, M5, S4, S5, task 3 step 1 |
| S7 | Impl, trait, `extern` positions | same | S6 |
| S8 | `mod` lines | `V/mod.rs`, `expand/` | S6 |
| S9 | `MacroIndex` | `discovery/`, `expand/` | S5, question 1; base of task 5 |
| S10 | Standard-library table | `expand/` | S6 |
| S11 | Derives | `expand/` | M7, S6 |
| S12 | Search grouped by call | `ploke-db`, `ploke-rag` | S6 |
| S13 | Bodies | `expand/` | with task 7 |

S1, S2 and all M steps can start now. S7 to S11 share `expand/`; S9 can run beside the others. rustix, anyhow and thiserror also need the build-script result, a separate task.

## 10. Questions for the owner

Already answered: reading dependency source (yes), search (found, grouped by call), new test databases (allowed).

1. **May indexing run `cargo metadata --offline --locked`?** `Cargo.lock` lacks features, and they decide which macros exist. `ploke-tui` already runs it (`tools/cargo.rs:827`); for `syn_parser` the crate is a new dependency. Recommended: yes.
2. **One version with two feature sets in one build?** "Each locked version once" does not say. Recommended: use the features of the normal target build and report the other set.
3. **Standard-library macros:** a table in ploke, or require `rust-src`? Recommended: the table, checked against rustc's lists.
4. **Numbers for repeated items from calls:** how IDs are made is parked. These are new IDs only. Recommended: section 4.
5. **Compiler-internal impls (85 items):** store or name? Recommended: name them as "compiler internal".
6. **A call that stays unexpanded and may hide a module:** Recommended: refuse in runs that protect code. Elsewhere store, name the gap, and let failed lookups there say so.
7. **Build-script results:** how to tell they are current? Recommended: accept only if newer than the script, manifest and its `rerun-if` files; else a named gap.

## Sources and what I did not read

- **Fetched, rustc master:** `macro_parser.rs` and `nonterminal.rs` in large part, extracts of `quoted.rs`, `transcribe.rs`, `metavar_expr.rs`, and the scope order in `ident.rs`.
- **Fetched, rust-analyzer:** `span/map.rs`; the openings of `tt`, `span` and `matcher.rs`; only function names of `collector.rs`.
- **From memory:** rustc's waiting on undetermined names, recursion limit, `local_inner_macros`, derive bounds.
- **Not read:** the `nomon` experiment (its numbers come from the documents), most of `code_visitor_syn1.rs`, `ploke-rag`, `ploke-eval`, and `TASKS.md` and `findings.md` beyond searches.

### Critical Files for Implementation
- /home/dev/ploke/crates/ingest/ploke-mbe/src/ir.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/visitor/state.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/resolve/module_files.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/graph/parsed_graph.rs
- /home/dev/ploke/crates/ploke-core/src/io_types.rs
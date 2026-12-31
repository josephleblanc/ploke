# Second opinion: the outside sources of the 64 boxes

2026-12-31. Read only; nothing in the repository was changed. All paths below are under `/tmp/claude-1000/s/148249410440/scratchpad/ref/` unless they start with `docs/`.

## 1. Recommendation

1. **A mix, with Idea 2 as the base, and one rule dropped: "every box needs a link".** That rule made the filler. For 11 boxes rustc never answers the question, so no Rust text can exist, and looking harder there only makes better-looking filler.
2. **Make the design page the unit, not the box.** The newer pages already hold the real sources in their sections "How Rust defines it" and "How rustc does it", with quotes, and they already say "No text says ..." where that is true. The link of a box should be taken from there, not searched for a second time.
3. **Idea 2 works where Rust has an answer.** For 13 boxes I found a better match inside Rust than the link shown now (table). 38 shown links are good as they are. Every reading list fits beside its page: the largest is about 180k tokens by my estimate, most are 60k to 120k.
4. **Keep the label of Idea 1, but with four kinds, not three:** *Rust text* (Reference, Cargo book, RFC), *rustc code* (no text; the code is the definition), *same problem* (another answer to a similar question, inside or outside Rust), *none: our own design*. "Rule" as one kind hides that the Reference and rustc's code are not equally complete.
5. **The sentence "what our design takes from it" is not needed as a new field.** It is sections 2 and 3 of the page. Where a page has no such section (the older pages), that is the gap to close.
6. **Where I disagree with the owner:** Rust's own texts are not uniformly precise. The Reference has two placeholders exactly where A2 and D8 need it, calls its `.await` rule "approximate", and our own page found a gap in the `unsafe_code` lint. Order of trust: rustc run on a program, then rustc's code, then the Reference, then the dev guide. A source in the context proves nothing by itself; the reviews found their faults by running rustc.
7. **Where I disagree with Idea 1:** a label on a web link does not repair it. Links should name a local, pinned file and a function or rule number, since the local copy (about 1.103) is already newer than the rustc that runs here (1.101).
8. **Least sure of:** I did not read every design page in full, so for the older pages "what the design needs" comes from the box's line and the page's headings. And the token numbers are estimates.

## 2. All 64 boxes

"Shown" is the first candidate in `map.tsv`, the one the graph shows. Marks: **[T]** I opened it and the text says what is claimed. **[E]** I saw that the file, heading or function exists, and did not read its body. **[N]** not opened (web only, or not looked at).
Short paths: `R/` = `reference/src/`, `G/` = `rust/src/doc/rustc-dev-guide/src/`, `C/` = `rust/compiler/`, `K/` = `cargo-src/doc/book/src/reference/`.

### A. Read the code

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| A1 | Reference, module source filenames: **good** for files. Says nothing on build settings | Add `K/features.md` "Feature unification" (second candidate) and `R/conditional-compilation.md`. Code: `C/rustc_expand/src/module.rs`, `mod_file_path`, `default_submod_path` [E] | Rust text, two authorities (Reference for files, Cargo for features) |
| A2 | Reference, name resolution, imports: **good** for imports. [T] the chapter is detailed on imports, shadowing and ambiguity | **Gap in Rust's text:** its sections "Primary name resolution" and "Type-relative resolution" are placeholders [T]. For names in bodies the definition is code: `C/rustc_resolve/src/ident.rs` and `late.rs`. Add `G/name-resolution.md`, RFC 1560 [E] | Rust text for imports; rustc code for the rest |
| A3 | Reference, macros by example: **good** | Add `R/macro-ambiguity.md` [E] and the header of `C/rustc_expand/src/mbe/macro_parser.rs` (70 lines on how matching runs) [T]; `mbe/transcribe.rs` [E] | Rust text + rustc code |
| A4 | Reference, derive: **thin** (3.9k characters; says what a derive is, not what `Clone` writes). Second candidate `deriving/mod.rs` is the wrong file (3.4k, only the registry) | `C/rustc_builtin_macros/src/deriving/generic/mod.rs`: `TraitDef`, and lines 307 to 440 where the bounds of the impl are made [T]; one file for each trait beside it (`clone.rs`, `debug.rs`, ...) [E] | rustc code. rustc can check us: it prints the expanded code |
| A5 | Reference, `proc_macro_attribute`: says **where** output goes, not what. Second candidate (tokio's page) is one macro's own manual [N] | Rust has nothing: rustc runs the macro and never has to know. The rule part is `R/procedural-macros.md`, `macro.proc.result` and `macro.proc.derive.output` [T] | **None: our own design**, one record for each macro. Judge: rustc's expanded output |
| A6 | Reference, ambiguities: **weak**, it is about two names that exist, not one that may come | **Better:** `C/rustc_resolve/src/ident.rs` about line 1211: "Check if one of unexpanded macros can still define the name", answer `Undetermined` [T]; `ModuleData::unexpanded_invocations` in `lib.rs` line 717 [T]. Text: `R/names/name-resolution.md`, rules `expansion.speculation` and `expansion-order-stability` [T]. This is rustc doing A6 | rustc code + Rust text |
| A7 | Reference, orphan rules: **good** for where an impl may stand | `macro.proc.derive.output`: "appended following the input item within the same module or block" [T]. For the open state itself rustc has no match: it expands first, then collects impls | Rust text for the limits; **own design** for "open" |
| A8 | Reference, item declarations: **good** | `C/rustc_resolve/src/build_reduced_graph.rs`, `block_needs_anonymous_module` (line 533) [T]; `late.rs`, `resolve_block` [T]; for impls inside functions: the text of the lint in `C/rustc_lint/src/non_local_def.rs` [T] | Rust text + rustc code |
| A9 | Reference, the `cfg` attribute: **good**. Second candidate (a setting of rust-analyzer) is weak | `C/rustc_expand/src/config.rs`, `cfg_true`, `in_cfg`, `configure` [E]; `K/cargo-targets.md` for when `test` is on | Rust text + rustc code; Cargo decides `test` |

### B. Signatures

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| B1 | Reference, type expressions: **good** | `C/rustc_type_ir/src/ty_kind.rs`, `TyKind`: "Defines the kinds of types used by the type system" [T]; `G/ty.md` | Rust text + rustc code |
| B2 | Dev guide, metadata: **usable**; it describes rustc's own record, which is made from compiled code, not from source | rustc never reads `std` from source. Closest: `rust/src/tools/rust-analyzer/crates/project-model/src/sysroot.rs` [E], which does. What a record has to hold: `C/rustc_metadata/src/rmeta/mod.rs`, `CrateRoot` (line 276) and `define_tables!` (line 623) [T] | Same problem (rust-analyzer) + rustc code for the contents |
| B3 | rustup, components: **good** as a fact (what `rust-src` is). Local: `tools-rustup/doc/user-guide/src/concepts/components.md` [E] | Nothing in rustc. rust-analyzer `sysroot.rs` [E] | Fact + own design |
| B4 | Dev guide, rmeta: **usable**, prose | **Better:** `rmeta/mod.rs`, the two lists named at B2 [T]: the exact list of what rustc keeps of a package | rustc code |
| B5 | Dev guide, crate loading: **usable** | **Better:** the header of `C/rustc_metadata/src/locator.rs`, lines 1 to 215: a written tour of how a name becomes one crate, with versions and hashes [T] | rustc code (with a real text in it) |
| B6 | Cargo book, development dependencies: **good** | `C/rustc_span/src/def_id.rs`, `StableCrateId`: made from the name and `-C metadata` [T]. The page itself says no text states the rule and that rustc confirmed it with a program | Rust text (Cargo) + rustc code |

### C. Traits

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| C1 | Dev guide, candidate assembly: **good** | `C/rustc_trait_selection/src/traits/select/candidate_assembly.rs` [E] | Dev guide + rustc code |
| C2 | Reference, orphan rules: **good** | `G/coherence.md` [E]; `C/rustc_next_trait_solver/src/coherence.rs` (`InCrate`, `OrphanCheckMode`) [T, start only]; RFC 1023 and 2451 [E] | Rust text + rustc code |
| C3 | Dev guide, placeholder leaks: **the exception, not the rule** | **Better:** `G/traits/resolution.md` lines 97 to 103: "lifetime matching is *not* considered during selection" [T]; `G/solve/invariants.md`: "Trait solving must not depend on lifetimes being different" [T]. Keep the shown link for the leak check, with `C/rustc_infer/src/infer/region_constraints/leak_check.rs` [E] | Dev guide + rustc code |
| C4 | Dev guide, candidate preference, ParamEnv: **very good**; has a section "Preference over `Impl` candidates" [T, headings] | none needed | Dev guide |
| C5 | Reference, auto traits: **good**, the rules are listed [T] | `C/rustc_next_trait_solver/src/solve/assembly/structural_traits.rs`, `instantiate_constituent_tys_for_auto_trait` (line 25) [E]; `G/solve/coinduction.md` | Rust text + rustc code |

### D. Types inside functions

For all of D the line numbers in `map.tsv` agree with the local source; I checked each named function.

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| D1 | Dev guide, inference variables: **good** | none needed | Dev guide |
| D2 | Dev guide, trait resolution, major concepts: **good** | `select_obligations_where_possible`, `fn_ctxt/_impl.rs` line 772 [E] (second candidate) | Dev guide + rustc code |
| D3 | Reference, integer literal default: **good** | `C/rustc_hir_typeck/src/fallback.rs`, `type_inference_fallback` line 25 [E] | Rust text + rustc code |
| D4 | Reference, coercion sites: **good** | header of `C/rustc_hir_typeck/src/coercion.rs` (36 lines) [E]; `G/hir-typeck/coercions.md` | Rust text + rustc code |
| D5 | rustc, `coerce_from_inference_variable` (line 371): **good**, no text exists | `G/hir-typeck/coercions.md`, "Fallback to subtyping" [E] | rustc code |
| D6 | std, module `ops`: **weak**, a list of traits, not the rule for the type | **Better:** `R/expressions/operator-expr.md` (second candidate) with `C/rustc_hir_typeck/src/op.rs` [E]; for `for`, `?`, `.await`: `C/rustc_ast_lowering/src/expr.rs`, `lower_expr_for` (line 1853, with the rewritten code in its comment) [T], `lower_expr_try`, `lower_expr_await` [E] | Rust text + rustc code |
| D7 | rustc, `try_index_step` (`place_op.rs` line 104): **good** | Reference, index expressions (second candidate) | rustc code + Rust text |
| D8 | Dev guide, the probe phase: **good** | `R/expressions/method-call-expr.md`; `C/rustc_hir_typeck/src/method/probe.rs` [E] | Dev guide + Rust text + rustc code |
| D9 | rustc, `structurally_resolve_type` (line 1613): **good**, no text exists | none | rustc code |
| D10 | Reference, never type: **thin** (1.2k characters) | **Better:** `R/divergence.md`, a newer chapter that lists which expressions never finish [T]; `fallback.rs`, `calculate_diverging_fallback` line 197 [E]; `G/hir-typeck/coercions.md`, "Never-to-Any coercions" [E] | Rust text + rustc code |
| D11 | rustc, `deduce_closure_signature` (line 291): **good** | Reference, closure expressions | rustc code |
| D12 | rustc, `check_expr_closure` (line 48): **good** | `R/types/closure.md` | rustc code + Rust text |
| D13 | Reference, capture modes: **good**, long and exact | header of `C/rustc_hir_typeck/src/upvar.rs` (31 lines) [E]; RFC 2229 [E] | Rust text + rustc code |
| D14 | Reference, function item types, coercion: **good** | `coercion.rs`, `coerce_from_fn_item` line 1089, `try_find_coercion_lub` line 1378 [E] | Rust text + rustc code |
| D15 | Reference, async blocks: **good** | `closure.rs`, `deduce_future_output_from_obligations` line 959 [E]; `rustc_ast_lowering/src/expr.rs`, `make_desugared_coroutine_expr` line 943 [E] | Rust text + rustc code |

### E. Calls

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| E1 | Reference, call expressions: **good** | `C/rustc_hir_typeck/src/callee.rs` [E] | Rust text |
| E2 | Bacon and Sweeney, abstract only: **weak**. The reviewer could not open the paper and read a thesis chapter in its place | Rust has no text and rustc no code: it decides only once the type is concrete ("the mono item we are currently at is always monomorphic", `collector.rs` header [T]). That the list of impls is complete follows from coherence (C2) | **None: our own design**, resting on C2 |
| E3 | Dev guide, method lookup: **good**; the box is a goal, its sources are those of D8 | none | Dev guide |
| E4 | rust-analyzer blog [N] | `G/queries/incremental-compilation-in-detail.md` (second candidate) [E]. rustc stores other things than we do | Same problem, inside rustc. The real rule is ours: after an edit, the same rows as a fresh run |

### F. Hidden calls

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| F1 | Reference, operator traits, Deref, Drop: **good** | `R/destructors.md` | Rust text |
| F2 | Dev guide, MIR construction, operator lowering: **very good**. "Operators on builtin types are not lowered to function calls ... all other types get lowered to a function call to their `impl`" [T] | none needed | Dev guide |
| F3 | Dev guide, coercions, adjustments: **usable** | **Better:** `C/rustc_middle/src/ty/adjustment.rs`, 10k characters, read whole: `Adjust`, `OverloadedDeref`, `PointerCoercion` [T, type names]. It is the list of what a conversion can run | rustc code |
| F4 | Reference, `for` desugaring: **good**. Note: the Reference calls its `.await` rule "approximate" | `rustc_ast_lowering/src/expr.rs`: `lower_expr_for` [T], `lower_expr_try` line 2030, `make_lowered_await` line 1084 [E] | Rust text + rustc code |
| F5 | Reference, drop scopes: **good** | `collector.rs` header, "Drop glue" [T]; `G/mir/drop-elaboration.md`; `C/rustc_mir_transform/src/elaborate_drop.rs`, `shim.rs` [E] | Rust text + rustc code |
| F6 | Dev guide, THIR: **good** | `collector.rs` header, "Finding uses": the list of the forms a use can take [T] | Dev guide + rustc code |
| F7 | rustc, collector, finding uses: **good** [T] | none | rustc code |

### G. Code behind values

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| G1 | Reference, function item types: **good** | `collector.rs` header, "Taking a reference to a function or method": "It suffices to just take a reference in order to introduce an edge" [T] | Rust text + rustc code |
| G2 | Møller and Schwartzbach, contents page: the book fits, **the link does not** (a contents page) [N] | The page says it itself: "No text says which functions a given call can reach. rustc has no such answer either." Nearest in rustc: groups by type for control flow integrity, `C/rustc_sanitizers/src/cfi/typeid/itanium_cxx_abi/transform.rs` [E] and `rust/src/doc/unstable-book/src/compiler-flags/sanitizer.md` [T, one line]; `C/rustc_mir_transform/src/mentioned_items.rs` [E] | **None: our own design.** Same problem: the book's chapters 10 and 11, and rustc's CFI |
| G3 | Bacon and Sweeney, abstract only: **weak** | **Better (second candidate):** `collector.rs` header, "Unsizing Casts": a cast to `dyn` makes all methods of the trait used [T]; `create_mono_items_for_vtable_methods` line 1233 [E]; `R/types/trait-object.md` on the table of methods [T] | rustc code + Rust text |
| G4 | std, `sort_by`: **weak**, one example, not a rule | Rust has nothing. rustc needs no rule: generic code of `std` is compiled again inside our crate (`collector.rs`, "Interaction with Cross-Crate Inlining" [E]) | **None: our own design.** Evidence is the source of `std` |

### H. What outside code does

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| H1 | Cargo Scan, a paper [N] | **Better (second candidate):** `collector.rs`, cross-crate section [E], and the comment at `should_encode_mir` in `C/rustc_metadata/src/rmeta/encoder.rs` (about line 1160): which bodies of another crate rustc itself keeps [T] | Same problem inside rustc (it keeps only some bodies; we need all) |
| H2 | Capslock, capabilities: a list of groups for Go. It does not say what a function of Rust's `std` does | No Rust text says what each function of `std` runs. The source is `std` itself: `std-1.101/library/std/src/sys/` [E] | **None: our own design.** Evidence is the source of `std`, pinned to the version |
| H3 | Reference, external blocks: **good** | `R/inline-assembly.md`, `std-1.101/library/core/src/intrinsics/` [E], `std/src/sys/pal/unix` (second candidate) [E]. The judging is the owner's. The design page is on another branch; I did not read it | Rust text for what the bottom is; the judgement is ours |
| H4 | Dev guide, strict version hash: **usable** | Header of `cargo-src/src/compiler/fingerprint/mod.rs`, about 400 lines, with a section "Considerations for inclusion in a fingerprint" [T, headings] | Same problem (Cargo, rustc) |

### I. The check

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| I1 | rustc, collector, general algorithm: **good** [T, heading] | Second candidate (Wikipedia on Tarjan) adds nothing: drop | rustc code |
| I2 | Capslock, capabilities [T]: Go, and it says of itself "not meant to be exhaustive" | Rust has no such list. Nearest in Rust: `tools-cackle/src/config/built_in.rs` [T]: module paths of `std` for files, network, processes, environment; Linux only. Second candidate (cap-std) describes the opposite design, which `design-clear` rejects: drop | **None: owner's decision.** Two lists to compare against |
| I3 | Wikipedia, trusted computing base: **filler** | Nothing. The Rust facts it rests on are those of A2 and C2 | **None: our own design** |
| I4 | Reference, unsafety: **good**, a list [T] | `R/unsafe-keyword.md`; `C/rustc_lint/src/builtin.rs`, `impl EarlyLintPass for UnsafeCode` (line 195): what the lint reports [T]; `C/rustc_mir_build/src/check_unsafety.rs`, `UnsafeOpKind` (line 641): every unsafe operation [T]. Our page found a gap in that lint, so it is a list to compare with, not a guarantee | Rust text + rustc code |
| I5 | Cargo book, feature unification: **good**. Here Cargo is the authority, not rustc | `K/resolver.md` (resolver 2), `cargo-src/src/compiler/unit_graph.rs` [E]. Second candidate (Capslock on Go build tags): drop | Rust text (Cargo) |
| I6 | soundiness.org [N]: an idea, proves nothing | Nothing; it is a measure of our own | **None: our own design** |

### J. In front of the loop

| Box | Shown link | Better match or companion inside Rust | Kind |
|---|---|---|---|
| J1 | Dev guide, persistence in incremental compilation: **usable** | `G/queries/incremental-compilation.md` [E] | Same problem, inside rustc |
| J2 | rust-analyzer, security: correct, 675 characters, and calls itself "non-exhaustive" [T] | **Better:** `R/procedural-macros.md`: macros "have the same security concerns that Cargo's build scripts have" [T]; `K/build-scripts.md`, `K/config.md`, `K/environment-variables.md` [E] | Rust text for what runs; the guard is our own design |
| J3 | Dev guide, stages of bootstrapping: an **analogy**. Second candidate (Wheeler) [N]: `design-gate` itself says it "does not show that the source is good" | Nothing | **None: our own design** |
| J4 | Cackle, how it works: **misleading as a description of J4.** Cackle builds first and analyses during and after the build [T]; J4 refuses before compiling. Its `SECURITY.md`: "like an antivirus that only knows about 90% of viruses" [T]. Second candidate (Wikipedia): filler | Nothing | **None: our own design.** Cackle is a comparison that shows the other order |

**Count.** 38 shown links are good as they are. For 13 a better match exists inside Rust (A4, A6, B2, B4, B5, C3, D6, D10, F3, G3, H1, H4, J2). For 11 Rust has nothing, because rustc never has to answer (A5, E2, G2, G4, H2, I2, I3, I6, J3, J4, and the "open" half of A7). 2 are the same problem inside rustc (E4, J1).

## 3. Does a combination fit into 400k tokens? Yes, with room

**How measured:** characters counted with `wc -c`, divided by 4. This is an estimate. Rust source usually needs more tokens than prose for the same length, so add about a quarter to the "code" numbers. "k" means thousand tokens.

Whole collections do **not** fit and are not needed: the whole Reference is about 285k, the whole dev guide about 480k, `rustc_hir_typeck` alone about 540k.

Fitting is not the same as being read with care. The reviews in `reviews/` read parts of the large files (line ranges are in their source lists) and found real faults that way. I would keep that: documents whole, small code files whole, large code files by function.

| Design page (boxes) | Page | Documents, whole | Code | Sum |
|---|---|---|---|---|
| `design-names` (A1, A2) | 5k | 39k: Reference `items/modules`, `names`, `names/*` (4 files), `paths`, `use-declarations`, `extern-crates`, `visibility-and-privacy`, `conditional-compilation`; dev guide `name-resolution`; Cargo `features` | 68k: `module.rs`, `ident.rs`, `build_reduced_graph.rs`, `imports.rs` whole; `lib.rs` 690 to 830. `late.rs` is 65k whole: read only `resolve_block`, patterns, `resolve_qpath` | about 115k; 180k with all of `late.rs` |
| `design-what-counts` (A9, B6) | 3k | 30k: `conditional-compilation`; Cargo `cargo-targets`, `features`, `resolver`, `specifying-dependencies` | 9k: `config.rs`, `module.rs`, `def_id.rs` whole. `expand.rs` (26k): only `expand_cfg_true` and where a module file is read | about 45k |
| `design-macros` (A3) | 11k | 19k: Reference `macros`, `macros-by-example`, `macro-ambiguity`; dev guide `macro-expansion` | 68k: `mbe/macro_parser`, `transcribe`, `quoted`, `macro_rules`, `metavar_expr`, `macro_check`; `rustc_span/hygiene.rs` | about 100k |
| `design-derived-code` (A4) | 3k | 1k: Reference `attributes/derive` | 31k: all of `rustc_builtin_macros/src/deriving/` | about 35k |
| `design-outside-macros` (A5, A6, A7) | 4k | 23k: Reference `procedural-macros`, `names/name-resolution`, `use-declarations`, `items/implementations`; dev guide `macro-expansion` | 66k: `expand.rs`, `ident.rs`, `rustc_resolve/src/macros.rs` whole; `lib.rs` 690 to 830 | about 95k |
| `design-items-in-code` (A8) | 3k | 9k: Reference `statements`, `names/scopes`, `items/implementations` | 28k: `build_reduced_graph.rs`, `non_local_def.rs`, `inherent_impls.rs`, `def_collector.rs` whole; `late.rs` 5400 to 5520 | about 40k |
| `design-type-ids` (B1) | 3k | 34k: Reference `types` and all of `types/`; dev guide `ty` and `ty-module/` | 13k: `ty_kind.rs` | about 50k |
| `design-std`, `design-outside-signatures`, `design-package-records` (B2 to B5, H4) | 17k | 37k: dev guide `libs-and-metadata`, three chapters of `queries/`; Reference `preludes`, `extern-crates`; Cargo `build-cache`, `features`, `resolver`, `overriding-dependencies`; rustup `components` | 31k in parts: `rmeta/mod.rs` and rust-analyzer `sysroot.rs` whole; `locator.rs` 1 to 215; `creader.rs` 380 to 1300; Cargo `fingerprint/mod.rs` 1 to 400. `encoder.rs` is 30k whole: read the functions the page names | about 85k; 115k with all of `encoder.rs` |
| `design-trait-resolution` (C1, D7, D8, E2) | 6k | 27k: Reference `implementations`, `trait-bounds`, `special-types-and-traits`, `method-call-expr`; dev guide all of `traits/`, `method-lookup` | 61k: `candidate_assembly.rs`, `method/probe.rs`, `method/confirm.rs`, `place_op.rs`, `autoderef.rs`. `select/mod.rs` is 34k: parts | about 95k; 130k with `select/mod.rs` |
| `design-traits-across-packages` (C2 to C5) | 5k | 54k: dev guide `coherence`, all of `traits/` and `solve/`; RFC 1023, 2451; Reference as the row above | 31k whole: `rustc_next_trait_solver/src/coherence.rs`, `hir_analysis/coherence/mod.rs` and `orphan.rs`, `traits/coherence.rs`, `structural_traits.rs`, `higher_ranked.rs`. 36k more if `trait_goals.rs` and `assembly/mod.rs` are read whole | about 90k; 125k with the two |
| `design-inference` (D1 to D5, D9, D10) | 7k | 23k: dev guide `type-inference`, all of `hir-typeck/`, `traits/resolution`; Reference `type-coercions`, `divergence`, `never`, `statements`, `literal-expr`, `method-call-expr` | 71k whole: `fallback.rs`, `coercion.rs`, `expectation.rs`, `fn_ctxt/_impl.rs`, `lib.rs`, `traits/fulfill.rs`. `expr.rs` and `fn_ctxt/checks.rs` are 78k together: parts | about 100k; 180k with both whole (the largest list) |
| `design-closures` (D11 to D15) | 4k | 33k: Reference `closure-expr`, `types/closure`, `function-item`, `function-pointer`, `block-expr`, `type-coercions`; dev guide `closure`, `coroutine-closures`; RFC 2229, 2394 | 57k: `closure.rs`, `upvar.rs`, `callee.rs` whole; `coercion.rs` 1080 to 1140. `expr_use_visitor.rs` 20k: 330 to 1260 | about 95k; 115k with it |
| `design-runs-of-types`, `design-unwritten-calls` (D6, F1 to F7) | 5k | 37k: Reference `destructors`, `special-types-and-traits`, `operator-expr`, `loop-expr`, `await-expr`, `array-expr`, `type-coercions`, `method-call-expr`; dev guide `thir`, `mir/construction`, `mir/drop-elaboration`, `hir/lowering` | 38k: `op.rs`, `place_op.rs`, `autoderef.rs`, `adjustment.rs`, `elaborate_drops.rs` whole; `rustc_ast_lowering/src/expr.rs` 800 to 1200 and 1820 to 2130; `collector.rs` 1 to 215. `elaborate_drop.rs`, `shim.rs`, `scope.rs`, `thir/cx/expr.rs` are 73k whole: parts | about 80k; 155k with all four |
| `design-call-graph`, `design-calls-through-values` (E1, G1 to G4) | 12k | 30k: Reference `call-expr`, `function-item`, `function-pointer`, `types/closure`, `trait-object`, `impl-trait`, `type-coercions`; dev guide `backend/monomorph`, `traits/unsize`, `hir`; unstable book `sanitizer` | 46k whole: `collector.rs`, `mentioned_items.rs`, CFI `transform.rs`, `callee.rs` | about 90k |
| `design-from-target`, `design-types-in-code`, `design-reach-tree`, `design-check-reach` (E3, E4, I1, I6, J1) | 14k | 31k: dev guide `overview`, `query`, `queries/incremental-compilation`, the same "in detail", `queries/salsa`, `hir-typeck/summary`, `method-lookup`, `type-inference`, `backend/monomorph`, `mir/index` | 21k: `collector.rs` | about 65k |
| `design-outside-independent`, `design-std-bodies` (H1, H2, H3) | 10k | 43k: dev guide `backend/monomorph`, `mir/optimizations`, `lang-items`, `panic-implementation`, `implicit-caller-location`, `traits/specialization`; Reference `external-blocks`, `linkage`, `inline-assembly`, `runtime`, `panic`; unstable book `intrinsics`, `lang-items` | 23k: `collector.rs`, `mentioned_items.rs`, `std/src/sys/mod.rs` whole; `encoder.rs` 1150 to 1215 | about 80k, plus the files of `std` that a claim names |
| `design-clear` (I4, I6) | 4k | 14k: Reference `unsafety`, `unsafe-keyword`, `behavior-considered-undefined`, `behavior-not-considered-unsafe`, `attributes/diagnostics` | 23k: `check_unsafety.rs`, `rustc_attr_parsing/src/safety.rs`, `rustc_middle/src/lint.rs` whole; `builtin.rs` 90 to 280; `collector.rs` 1 to 215 | about 40k |
| `design-gate`, `design-build-settings`, `2026-12-30_generated-code` (I3, I5, J1 to J4) | 19k | 74k: Cargo `build-scripts`, `features`, `resolver`, `config`, `environment-variables`, `overriding-dependencies`, `source-replacement`, `cargo-targets`, `profiles`, `workspaces`; Reference `procedural-macros`; rust-analyzer `security`; dev guide `what-bootstrapping-does`; rustup `overrides`, `environment-variables`. Cargo `unstable` is 25k more: only `unit-graph` and `checksum-freshness` | 24k: Cargo `fingerprint/mod.rs` 1 to 400, `unit_graph.rs`, `custom_build.rs`; rustc `passes.rs` 500 to 760 | about 120k |
| Outside tools, one list for all pages that compare | | 12k: Cackle `README`, `HOW_IT_WORKS`, `SECURITY`, `FAQ`, `CONFIG`, `built_in.rs`; Capslock `README`, `capabilities`, `caveats`; cap-std `README` | | 12k |

Not measured: `merge-attrs.md` (A5, old page), `ingestion.md` (A1, old page), `test-targets.md` (A9, old page), `design-parser-as-checker.md` (I3, J3; it has no Rust source to read beside it), and the smell-test page on another branch (H3, I2).

## 4. The short list for the owner

If the 13 replacements are made and the 11 "none" boxes say "none", only three sources from outside of Rust stay worth leaning on at all, each as a comparison and never as a rule.

1. **Møller and Schwartzbach, "Static Program Analysis", chapters 10 and 11 (G2).** A textbook, precise. Not in the local copy; I did not read it. Two reviewers did, from the PDF with damaged formulas. *To check:* that our rule is the careful one (too many targets, never too few), and that the book's condition is named in our page: such analyses assume code that keeps to its types, which `unsafe` and `transmute` break. One review already found this. Link the chapters, not the contents page.
2. **Capslock, `docs/capabilities.md` and `docs/caveats.md` (I2, I6).** About 10k characters, read in a few minutes. Written for Go. Honest about its limits: its groups are "not meant to be exhaustive", and what it cannot follow it reports as a power of its own, not as clear, which is our "no catchalls" rule. *To check:* use it as a list of groups to compare `forbidden.txt` against. Nothing else in it carries over to Rust.
3. **Cackle, `src/config/built_in.rs` (I2 only).** 2k characters, Rust. A list of module paths of `std` for files, network, processes and environment; Linux only, other systems commented out. *To check:* is anything on its list missing from ours. Do **not** lean on Cackle for J4 or I4: it builds first, and its own `SECURITY.md` expects to be got around.

Drop from the graph, since nothing of our design comes from them: Wheeler, the three Wikipedia pages (trusted computing base, time of check, Tarjan), soundiness.org, the abstract of Bacon and Sweeney (two boxes), cap-std (two boxes), Capslock on Go build tags, the tokio page, `sort_by`, rust-analyzer's `cargo.cfgs`. They may stay inside a page's "Alternatives" where the page argues with them, as `design-clear` does with cap-std.

Sources from Rust projects that depart from rustc on purpose, to mark as *same problem*: everything of rust-analyzer (`design-what-counts` notes that it "gives up precision" for a package that comes back), and Cargo's fingerprint, which is made for rebuilding and not for safety.

## 5. What I did not read

- **Web only, not opened:** Bacon and Sweeney; Møller and Schwartzbach; Cargo Scan; soundiness.org; Wheeler; all Wikipedia pages; the two rust-analyzer blog posts; the tokio page; the nightly rustc docs pages (I read the same text in `collector.rs`).
- **Design pages:** I read the headers of the ten newer drafts, and sections 2 and 3 of six of them (`outside-macros`, `what-counts`, `calls-through-values`, `clear`, `gate`, `build-settings`). Of the older pages only the sections named in `map.tsv` for B6, G4, I3 and J3. The smell-test page (H3, I2) is on another branch and was not read. So where an older page needs something that its box's line does not show, I can have missed it.
- **Reviews:** only their lists of sources, not their findings.
- **rustc and Cargo source:** for entries marked [E] I checked that the file and the function or heading exist and nothing more. For [T] I read the lines named, not the whole file. I did not read any large file whole.
- **Reference:** `name-resolution.md` in parts (rules on expansion, and the two placeholders), `procedural-macros.md` in parts, `unsafety.md` whole, `divergence.md` its start. The other Reference chapters named as "good" I judge from the earlier reviews having read them in full and from their size, not from my own reading.
- **Not checked:** that the local source agrees with rustc 1.101 where it matters. The copy is newer. A line that I could not find: `design-gate` quotes Cargo's fingerprint file with "Only a small part of the environment is captured"; my search for those words in the local file found nothing, possibly because the sentence is broken over two lines.
- **Nothing was run.** No rustc, no cargo, no test.

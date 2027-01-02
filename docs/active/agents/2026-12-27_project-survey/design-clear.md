# What "clear" means, and why `unsafe` is refused

2026-12-31. Covers **I4** (refuse `unsafe` outside of the protected places) and **I6** (nearly every function can be judged).
**Built:** a measuring tool with the three answers (`cargo xtask check-reach`). It blocks nothing. **Built since 00fa92cdd, 1 January:** the refusal of `unsafe` in editable code (section 4, all forms and all 206 attributes of rustc 1.101.0; `tests/rustc_reach/unsafe.txt`), judged by rustc with `-F unsafe_code` in `cargo test -p xtask`. **Not built:** several facts that "clear" needs (table in section 4).
Since 2027-01-01 the rule of section 4 for protected code that is no entry point is built too: a certain step to it from outside is `forbidden`, and the way is named ([design-check-reach](design-check-reach.md)).
The other half, who asks, about which files, and what happens after a "no", is in [design-gate.md](design-gate.md).

Words: a **door** is a function on the forbidden list. A **piece** is anything with code that can run: function, method, closure, const, static. A **protected place** is code that may use doors, and an **entry point** is a function there that others may call. **Editable** is all other code of ours. **Outside** code is that of packages and of the standard library.

## 1. The question

```rust
fn tidy(names: &[String], hook: usize) -> usize {
    let run: fn() = unsafe { std::mem::transmute(hook) };  // a function made of a number
    run();
    names.iter().map(|name| name.len()).sum()
}
```

Every call in the last line can be followed. No list of calls says what `run()` does, because `hook` is a number. If a tool says "clear" here, the door is open. Without `unsafe` rustc refuses to build this function.

Both boxes are one question: **what has to be true before we may say that a function cannot reach a door?** A wrong "can't tell" costs one harmless edit. A wrong "clear" costs the whole protection. And it will be found: a loop that keeps the children that pass searches for wrong "clears", without anybody meaning to.

## 2. How Rust defines it

- **`unsafe`:** the Reference lists [where the word can stand](https://doc.rust-lang.org/reference/unsafe-keyword.html): blocks, functions, traits, impls, `extern` blocks, statics, attributes such as `#[unsafe(no_mangle)]`. After [undefined behavior](https://doc.rust-lang.org/reference/behavior-considered-undefined.html) nothing holds that the text says, so also no list of calls.
- **"What can this reach"** is not defined by Rust. rustc has it as code only: [the collector](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_monomorphize/collector/index.html), which finds everything that has to be compiled.
- **A lint that cannot be switched off:** [`forbid`](https://doc.rust-lang.org/reference/attributes/diagnostics.html) "also forbids changing the lint level afterwards".

## 3. How rustc, rust-analyzer and others do it

**`unsafe` in rustc, two parts:**
- *Is it needed here?* `check_unsafety` in `rustc_mir_build/src/check_unsafety.rs`. Each body is judged alone, from the signatures of what it calls. rust-analyzer does the same in `hir-ide/src/diagnostics/unsafe_check.rs`.
- *Is it there at all?* The lint `unsafe_code`: `UnsafeCode` in `rustc_lint/src/builtin.rs` reports blocks, `unsafe fn`, `unsafe trait`, `unsafe impl`, `unsafe extern`, `global_asm!` and `allow_internal_unsafe`. Attributes come from `check_attribute_safety` in `rustc_attr_parsing/src/safety.rs`: each one that rustc counts as unsafe.
- **The lint has a gap that matters to us.** It is not declared with `report_in_external_macro`, and `rustc_middle/src/lint.rs` then stays silent about code that a macro *of another package* wrote. If such a macro is `($e:expr) => { unsafe { $e } }`, our file holds an unsafe operation, no word `unsafe`, and `forbid(unsafe_code)` says nothing. (Read in the source, not tried.)

**Reach in rustc:** `collect_items_rec` in `rustc_monomorphize/src/collector.rs` starts at the roots and follows every *use*. A function that is taken as a value counts as used, and so do all methods of a type that becomes `dyn`. It works after all types are known, so it has no "can't tell".

**Others:**
- [Cargo Scan](https://arxiv.org/html/2602.06466) marks each effect as safe, unsafe or "caller-checked". The last kind moves up to the callers.
- [Capslock](https://github.com/google/capslock/blob/main/docs/caveats.md) (Go) reports unsafe pointers and reflection as powers of their own: where it cannot follow, it says so.
- [Cackle](https://github.com/cackle-rs/cackle) lists which package may use `unsafe`, and says that one should assume that it can be got around.
- [Joe-E](https://en.wikipedia.org/wiki/Joe-E) (Java) and [Wyvern](https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ECOOP.2017.20) go the other way: a power is a value that somebody must hand to you. Then types answer and no call graph is needed. Section 6 says why this is not enough here.

## 4. The rule for ploke

### Four answers at each place, three for each piece

Each place in the code that can run something has one of four answers ([design-from-target](/docs/active/agents/2026-12-27_project-survey/design-from-target.md), section 4): *this one*; *one of these* (a closed list); *as the caller says*; *not known*, with the cause. For an editable piece `f`, walk over all it can run. Stop at entry points, and look at all of a closed list.

| Answer | Exactly when |
|---|---|
| **forbidden** | One chain of *this one* steps leads from `f` to a door, or to protected code that is no entry point |
| **clear** | Every place on every way has a complete answer, **and** none leads to a door, to protected code that is no entry point, or to code with `unsafe` in our own editable text |
| **can't tell** | Everything else. It carries every cause: the place, the missing fact, and what could be there if that is known |

- **"Clear" is never the rest.** It needs a proof for each place. A piece that was not read, or that nobody asked about, is "can't tell".
- A closed list with a door in it is "can't tell", with the door named. It is refused all the same; only the message differs.
- **As the caller says** (`fn show<T: Shape>(x: T)`) is a complete answer and no gap. `f` gets the line "clear if `T::area` is". Each caller fills in its type and gets the verdict. If nobody in the build calls it, it stays a question and blocks nothing, since nothing of it is compiled.
- **Protected code** has other words: *allowed*, with the kinds of doors it reaches. What cannot be told there refuses nothing, and the owner sees it (the owner, 2026-12-30).

### What a child needs

**Every editable piece in the build is clear.** Not only those that `main` reaches. By the graph alone, `main` would be enough. But then one forgotten edge would hide a whole piece from the check, and now that piece is judged by itself. Dead code has to be clear too. That is cheap.

So "nearly every" is a target for the tool and not a rule for a child. With some 40,000 pieces, 99% leaves 400, and a single one refuses the child. What is left at the end has two ways out: it is rewritten so that it can be followed, or it moves behind an entry point. There is no third way, such as "known and accepted": a list of accepted gaps is where a child would hide.

### What has to be true for "clear"

Each line is a promise to the next one. A line that does not hold makes wrong "clears", unless the code carries a mark there.

| # | Promise | Box | If it is false |
|---|---|---|---|
| 1 | The code that was read is the code that is built: files, features, target, versions | I5 | Another program was judged |
| 2 | Every item exists, or a mark stands where one may be missing: macros, derives, items in functions | A5 to A8 | A nearer `run` hides the one that was found |
| 3 | Every written call has all its targets | E3, C3, C5 | A call leads to the wrong function |
| 4 | Every call that nobody writes is there: drops, `*x`, `+`, `?`, `for`, `.await` | F7 | A `Drop` opens the door in silence |
| 5 | What a value holds is a closed list: `dyn`, function pointer, closure, and what outside code calls back | G2 to G4 | `sort()` runs our `cmp`, and nobody says so |
| 6 | The same for outside code, down to C functions and instructions | H1 to H4 | A harmless package function starts a process |
| 7 | The list of doors is whole at the bottom | I2, H3 | A door that nobody knows |
| 8 | Memory is as Rust says: no `unsafe` in editable code | **I4** | All lines above |
| 9 | What a program has once is judged once: panic hook, allocator, logger, statics with code in them | R10, R15 in the [list of gaps](/docs/active/agents/2026-12-30_protection-gaps.md) | It runs inside of protected code |
| 10 | Protected code keeps what its entry points promise | I3 | An entry point hands the door on |

**Trusted, by name:** rustc and LLVM; `unsafe` in outside packages of a pinned version, and C code; the kernel. One known fault belongs here: safe Rust can break memory through [rust#25860](https://github.com/rust-lang/rust/issues/25860), open since 2015. No check of `unsafe` sees that.

### `unsafe`: what is refused

In editable code, after macros are expanded:

1. **All that rustc's lint `unsafe_code` reports**, with its list of attributes, since rustc keeps that list: `no_mangle`, `export_name`, `link_section` and those that come later.
2. **An `extern` block without the word.** Editions before 2024 allow it, and the lint reports only `unsafe extern`.
3. **`#![feature(..)]`, `allow_internal_unsafe` and `#[global_allocator]`.** The first two switch rules off. The last is safe to write and puts code under every allocation, also those in protected code.
4. **`unsafe` written by an outside macro**, if a token of the *caller* stands inside of it. That closes the gap of section 3. An `unsafe` that holds only the macro's own tokens is outside code and is judged as such. If ploke did not expand the macro, line 2 of the table already says "can't tell".

#### Every attribute of rustc 1.101.0, decided

The names are those of `builtin_attrs.rs` of rustc 1.101.0 (`compiler/rustc_feature/src/builtin_attrs.rs`, the built-in attributes and the attribute macros): 206. Each is decided in `xtask/src/reach/unsafety.rs` by name, and a test there fails when a name of that list has no decision, so an attribute of a new rustc is refused until it is decided. Nothing is undecided, and no attribute ends as "can't tell" for being an attribute. `cfg_attr` is decided by what it adds, whatever its condition says (another build can have it on). An attribute that is not of rustc (of a package, of a tool, a helper of a derive) is not decided here: it is a macro, and the gap for a macro stands as before.

How rustc decides. An attribute whose template says `AttributeSafety::Unsafe` has to be written as `#[unsafe(..)]` (`compiler/rustc_attr_parsing/src/safety.rs`, `check_attribute_safety`): written bare, it is an error, or before edition 2024 the lint `unsafe_attr_outside_unsafe` for those that were stable then. Seven are of that kind in 1.101.0: `export_name` (`attributes/codegen_attrs.rs:112–119`), `naked` (229–231), `no_mangle` (417–423), `force_target_feature` (627–634), `link_section` (`attributes/link_attrs.rs:518–522`), `ffi_const` (585–590), `ffi_pure` (598–603). The lint `unsafe_code` (`compiler/rustc_lint/src/builtin.rs:188–270`) reports an `unsafe` block (211), an `unsafe trait`, an `unsafe impl`, `global_asm!`, an `unsafe extern` block (235), `#[allow_internal_unsafe]` on a macro definition (240–248), and an `unsafe fn` (261): a free one, a method without a body as `DeclUnsafeMethod`, one with a body as `ImplUnsafeMethod`. Where `span.allows_unsafe()` holds (198; `rustc_span/src/lib.rs:1055`, the `allow_internal_unsafe` of the expansion) it reports nothing. Tried with 1.101, three rules come out: (1) what stands in the file that rustc compiles is reported, in the arguments of a macro too (a raw pointer dereferenced in a `thread_local!` initializer: E0133); (2) what a macro of the same crate made is reported, at its definition; (3) what the body of a macro of another crate made is not reported: `std::pin::pin!` passes under `-F unsafe_code` though its `unsafe` (`library/core/src/pin.rs`) has no `#[allow_internal_unsafe]`, and so does a `macro_rules!` of a library that was compiled first. `#[allow_internal_unsafe]` on a definition is reported itself (240–248). The check follows the three: a block whose place is that of a call of a macro written with an outside package in front (`std::pin::pin!`, `tokio::pin!`) is outside code; a macro of ours is refused where it is used and in its own text; `#[allow_internal_unsafe]` is refused. The check does not ask its resolver where a macro stands: it goes by the name as it is written and by what of ours can have that name. A bare name is outside code only when it is known to be: a macro of `std` (the list `is_standard` of `syn_parser`), or a name that an import brings from another package (`pin!` after `use std::pin::pin;`, the program `quiet_bare_pin_after_a_use`, cleared), and nothing of ours has the name: no macro of ours, also none written inside a body, and no import that is not known to lead outside. A name of which nothing is known is refused. In ploke, by a text search, every `pin!` is `tokio::pin!` (5 files) and the bare `thread_local!` (3 files) makes no `unsafe` block in a tree of the check (the program `quiet_thread_local_in_a_body` is cleared).
Of several calls that share a place, each has to lead into another package (`unsafety::all_outside`): the body of a macro writes other calls there, with the same place. `tokio::select!` writes `::tokio::count!`, `::core::panic!` and a bare `panic!`; `crossbeam_channel::select!` writes `::crossbeam_channel::crossbeam_channel_internal!` and a bare `unreachable!`. rustc resolves such a bare name where the expansion stands, so it is ours when a `macro_rules!` of ours with that name is in scope (tried with 1.101: with a `macro_rules! panic` in the file, `tokio::select! { .. }` fails with "no rules expected `"all branches are disabled and there is no else branch"`", the text that tokio writes; with a `macro_rules! unreachable`, the error of `-F unsafe_code` says "this error originates in the macro `unreachable` which comes from the expansion of the macro `crossbeam_channel::select`"). So a bare name of ours is never outside (`unsafety::Bare`; the programs `macro_inside_the_function`, `panic_inside_the_function`, `renamed_import_from_a_module_named_core` and `macro_made_by_a_macro`, all refused by rustc too); in ploke no `macro_rules!` and no import has the name `panic` or `unreachable`, so the places with `tokio::select!` and with `crossbeam_channel::select!` keep their answer. This has no program: the check expands a macro of another package only when it read that package, which it does in the build of ploke and not in the build of a program (there `crossbeam_channel::select!` stays a gap `macro`), and the macros of `std` write their own names behind `$crate::`, never bare. The rule is unit-tested (`of_several_calls_at_a_place_all_have_to_be_outside`). A bare name written in our text is judged the same way: `pin!` after `use std::pin::pin;` is outside code (`quiet_bare_pin_after_a_use`, cleared), `wrap!` of ours is refused (`unsafe_in_a_macro_of_ours`). A callback into a macro of ours by a path of ours is caught by the path; no outside macro in the build does that, so there is no program of that shape.
What "in front" means (`unsafety::is_outside`, `Outside` in `unsafety.rs`, filled in `stored::outside`): the names of the packages that the build depends on and that are not ours, and of the standard library, each under the name that the code has for it. A dependency of ours under another name (`fancy = { path = "../ours", package = "ours" }`) is not one, under its new name and after `::` too; whether a dependency is ours says its `package` and, when it is stored, its namespace. The first word of a call has to be such a name, and the call needs at least two words. The check does not resolve the path of a macro, it only knows what of ours can have that name, and each name that something of ours can have is taken out: after a leading `::` only an `extern crate .. as name` of ours can put ours behind the name (`extern crate fancy as tokio;` makes `::tokio::wrap!` ours; tried with 1.101); without `::` a module of ours (`mod core { .. }` with `core::wrap!`, and ploke has five modules named `core`) and an import of ours with `as` (`use crate::mine as std;` with `std::wrap!`, also one written inside a body: the code of the piece says what its imports bring) can. A name that an import brings and one that a module has is taken out for the whole build, so a `mod core` in one file makes `core::some_macro!` in every file refused: more than rustc reports, never less. `extern crate self as core;` with `core::wrap!` is not a form: rustc 1.101 refuses it (E0433, the macro of the crate is not behind that name) and the same for `extern crate self as tokio;` without a package of that name. Programs: `module_named_core`, `import_named_std`, `module_named_like_a_dependency`, `use_in_the_body`, `package_of_ours_under_another_name`, `extern_crate_of_ours_under_another_name` (all refused, the first four also by rustc), and the twins `quiet_module_named_core`, `quiet_tokio_pin_in_a_body` (`tokio::pin!` and `std::pin::pin!` stay outside code). Pieces of ploke: with the repaired rule the answer of each piece of ploke is the same as before (`--pieces` against the run before, same build scripts: 59805 the same, only pieces of the check itself differ).
An `unsafe` block written in the argument of such a macro is ours and is refused (the program `unsafe_in_the_argument_of_pin`: `std::pin::pin!(unsafe { value })`): it has a place of its own, inside the call, so no call stands there. The same words in a string or in a comment refuse nothing (the program `quiet_words_in_a_string`): the walk reads syntax, and a string or a comment is no syntax with an `unsafe` in it.

What the check refuses, by kind (`Unsafe` in `xtask/src/reach/facts.rs`; the programs are in `tests/rustc_reach/unsafe.txt`, each form with a harmless twin): an `unsafe` block, an `unsafe fn` (also a method of a trait without a body), an `unsafe impl`, an `unsafe trait`, an `unsafe extern` block, an `extern` block without the word (rule 2: rustc does not report it before 2024, and it is the same declaration), `asm!`, `global_asm!`, `naked_asm!`, `#[unsafe(..)]`, and each attribute below that is refused. In the text of a file, by a walk over its syntax tree: a function body, a nested item, a closure, a test, a `const` or `static`, a `build.rs`, a macro of ours, and an item without a body (an `unsafe impl`, a trait, an `extern` block, a bodiless method: that becomes a piece of its own). A `macro_rules!` of ours that wraps `unsafe` around its argument is refused where it is written and where it is used.

| Decision | Count | Attributes | Why |
|---|---|---|---|
| `Harmless` | 91 | `allow`, `automatically_derived`, `cfg`, `cold`, `collapse_debuginfo`, `crate_name`, `debugger_visualizer`, `deny`, `deprecated`, `doc`, `expect`, `forbid`, `ignore`, `inline`, `macro_escape`, `macro_export`, `macro_use`, `move_size_limit`, `must_not_suspend`, `must_use`, `no_core`, `no_implicit_prelude`, `no_std`, `non_exhaustive`, `optimize`, `path`, `pattern_complexity_limit`, `prelude_import`, `proc_macro`, `proc_macro_attribute`, `proc_macro_derive`, `recursion_limit`, `register_attribute_tool`, `register_lint_tool`, `register_tool`, `repr`, `should_panic`, `type_length_limit`, `warn`, `windows_subsystem`, `track_caller`, `rustc_abi`, `rustc_assert_variance`, `rustc_capture_analysis`, `rustc_clean`, `rustc_confusables`, `rustc_conversion_suggestion`, `rustc_delayed_bug_from_inside_query`, `rustc_diagnostic_item`, `rustc_diagnostic_opaque`, `rustc_doc_primitive`, `rustc_dummy`, `rustc_dump_clauses`, `rustc_dump_def_parents`, `rustc_dump_def_path`, `rustc_dump_generics`, `rustc_dump_hidden_type_of_opaques`, `rustc_dump_inferred_outlives`, `rustc_dump_item_bounds`, `rustc_dump_layout`, `rustc_dump_object_lifetime_defaults`, `rustc_dump_symbol_name`, `rustc_dump_user_args`, `rustc_dump_variances`, `rustc_dump_variances_of_opaques`, `rustc_dump_vtable`, `rustc_effective_visibility`, `rustc_evaluate_where_clauses`, `rustc_expected_cgu_reuse`, `rustc_if_this_changed`, `rustc_insignificant_dtor`, `rustc_lint_opt_deny_field_access`, `rustc_lint_opt_ty`, `rustc_lint_query_instability`, `rustc_lint_untracked_query_information`, `rustc_mir`, `rustc_no_implicit_bounds`, `rustc_on_unimplemented`, `rustc_partition_codegened`, `rustc_partition_reused`, `rustc_regions`, `rustc_show_spans`, `rustc_strict_coherence`, `rustc_test_marker`, `rustc_then_this_would_need`, `rustc_trivial_field_reads`, `test`, `test_case`, `bench`, `cfg_accessible`, `cfg_eval` | They say something to people, to lints or to the optimizer, or where a file is, or they are a limit (`inline`, `allow`, `doc`, `repr`, `path`, `type_length_limit`). `track_caller` only changes which place `Location::caller()` names: nothing runs or is linked by it. The `rustc_*` ones here are diagnostics of the compiler itself, which print or change a message. `test`, `test_case`, `bench`, `cfg_accessible` and `cfg_eval` are of the test harness and of `cfg`. All nightly ones stay refused in practice, as rustc refuses them in stable code. |
| `Refused(AllowInternalUnsafe)` | 1 | `allow_internal_unsafe` | Switches the lint off for a macro, as rustc's lint says (`builtin.rs:240–248`). |
| `Refused(ExportName)` | 1 | `export_name` | `#[export_name]`: the symbol is there for other code. One of rustc's seven. |
| `Refused(GlobalAllocator)` | 1 | `global_allocator` | `#[global_allocator]`: safe to write, and runs under every allocation, also in protected code. |
| `Refused(Link)` | 1 | `link` | `#[link]`: a foreign library is linked. |
| `Refused(Naked)` | 1 | `naked` | `#[naked]`: the body is assembly. One of rustc's seven. |
| `Refused(NoMangle)` | 1 | `no_mangle` | `#[no_mangle]`: the symbol is there for other code. One of rustc's seven. |
| `Refused(PanicHandler)` | 1 | `panic_handler` | `#[panic_handler]`: runs at each panic. |
| `Refused(LinkSection)` | 1 | `link_section` | `#[link_section]`: the item is put in a section of the object file. One of rustc's seven. |
| `Refused(TargetFeature)` | 3 | `target_feature`, `instruction_set`, `force_target_feature` | `#[target_feature]`: other instructions, and the function is unsafe to call. `force_target_feature` is one of rustc's seven. |
| `Refused(Used)` | 1 | `used` | `#[used]`: a static stays in the object file, whoever calls it. Tried: with `link_section = ".init_array"` it runs before `main`. Not one of rustc's seven: the owner's rule. |
| `Refused(Runtime)` | 16 | `alloc_error_handler`, `compiler_builtins`, `coverage`, `crate_type`, `default_lib_allocator`, `needs_allocator`, `needs_panic_runtime`, `no_builtins`, `panic_runtime`, `profiler_runtime`, `rustc_allocator`, `rustc_allocator_zeroed`, `rustc_allocator_zeroed_variant`, `rustc_deallocator`, `rustc_reallocator`, `sanitize` | Changes what is linked as the runtime: the allocator, the panic runtime, the compiler's builtins. |
| `Refused(Entry)` | 4 | `no_main`, `reexport_test_harness_main`, `rustc_main`, `test_runner` | Changes where the program starts. |
| `Refused(Codegen)` | 15 | `custom_mir`, `instrument_fn`, `patchable_function_entry`, `rustc_align`, `rustc_align_static`, `rustc_autodiff`, `rustc_comptime`, `rustc_force_inline`, `rustc_no_mir_inline`, `rustc_offload_kernel`, `rustc_pass_indirectly_in_non_rustic_abis`, `rustc_preserve_ub_checks`, `rustc_scalable_vector`, `rustc_splat`, `rustc_unroll` | Changes the instructions that are made (`custom_mir`, `patchable_function_entry`, `instrument_fn`). |
| `Refused(Symbol)` | 13 | `cfi_encoding`, `export_stable`, `link_name`, `link_ordinal`, `linkage`, `no_link`, `rustc_canonical_symbol`, `rustc_macro_transparency`, `rustc_objc_class`, `rustc_objc_selector`, `rustc_proc_macro_decls`, `rustc_std_internal_symbol`, `thread_local` | Changes the symbol or the linkage of an item: `link_name`, `linkage`, `thread_local`, `no_link`. |
| `Refused(Promise)` | 13 | `ffi_const`, `ffi_pure`, `fundamental`, `lang`, `may_dangle`, `marker`, `rustc_builtin_macro`, `rustc_coherence_is_core`, `rustc_deprecated_safe_2024`, `rustc_eii_foreign_item`, `rustc_intrinsic`, `rustc_nounwind`, `rustc_pub_transparent` | A promise to the compiler about what is safe (`ffi_const`, `ffi_pure`, `rustc_intrinsic`, `may_dangle`). `ffi_const` and `ffi_pure` are two of rustc's seven. |
| `Refused(Unstable)` | 13 | `allow_internal_unstable`, `feature`, `rustc_allowed_through_unstable_modules`, `rustc_allow_const_fn_unstable`, `rustc_const_stable`, `rustc_const_stable_indirect`, `rustc_const_unstable`, `rustc_default_body_unstable`, `rustc_intrinsic_const_stable_indirect`, `stable`, `unstable`, `unstable_feature_bound`, `unstable_removed` | An unstable feature, which switches a rule of the compiler off. |
| `Refused(Types)` | 28 | `const_continue`, `coroutine`, `loop_match`, `pin_v2`, `rustc_allow_incoherent_impl`, `rustc_allow_lifetime_dependent_specialization`, `rustc_always_gca`, `rustc_coinductive`, `rustc_deny_explicit_impl`, `rustc_do_not_const_check`, `rustc_dyn_incompatible_trait`, `rustc_has_incoherent_inherent_impls`, `rustc_inherit_overflow_checks`, `rustc_legacy_const_generics`, `rustc_must_implement_one_of`, `rustc_must_match_exhaustively`, `rustc_no_implicit_autorefs`, `rustc_no_writable`, `rustc_non_const_trait_method`, `rustc_nonnull_optimization_guaranteed`, `rustc_panics_when_zero`, `rustc_paren_sugar`, `rustc_pass_by_value`, `rustc_promotable`, `rustc_simd_monomorphize_lane_limit`, `rustc_skip_during_method_dispatch`, `rustc_specialization_trait`, `rustc_unchecked_type_alias` | Changes the rules of types or of code that the compiler runs (`rustc_specialization_trait`, `rustc_inherit_overflow_checks`, `coroutine`). |

**`unsafe` is refused, not followed.** It is not a gap that better analysis closes. The answer comes from the tree of the file alone and needs no types, so it is the first answer that an agent gets.

**Tests are editable code too.** By a text search, outside of `ploke-eval` ploke has `unsafe` only in tests (`set_var`) and in one example. They are in no build of today's loop. As soon as the loop runs tests, they have to go.

### What "clear" does not say

It does not say that the function ends, that it needs little memory, that it does not panic or that its result is right. It does not say that the text it hands to an entry point is harmless. So an entry point treats everything that it is given as hostile. Time and memory are Q1 to Q5 in the list of gaps.

## 5. Form

- `Reason` in `xtask/src/reach/facts.rs` stays the list of causes. `Unsafe` leaves it and becomes a refusal of its own, since "can't tell" invites the agent to explain itself.
- `Step.is_sure: bool` becomes the four answers: `One`, `OneOf(list)`, `Caller(parameter, item)`, `Open(cause, limit)`. Today a closed list and a guess look the same.
- **Order:** the `unsafe` rule runs after names, on expanded code. The rest runs after calls, as the last step. Nothing before the last step knows the list of doors: a stored "harmless" would be wrong on the day the list changes.
- **After an edit:** the steps of the edited bodies are made again. The walk over all pieces runs from the start each time, over groups of functions that call each other ([design-check-reach](/docs/active/agents/2026-12-27_project-survey/design-check-reach.md) says why not from each function on its own).

## 6. Alternatives

| Way | For it | Why it loses |
|---|---|---|
| **Judge each function by its own steps only.** All are checked, so the first wrong step is enough. rustc checks `unsafe` this way | Short messages, one bad function does not spoil 200 callers | Correct only if every step is known, so it needs the same facts. [Measured](/docs/active/agents/2026-12-27_project-survey/measure-own-steps.md): 7% fine without types; and where the maker of a closure or value is charged in place of the one who runs it, eight small programs open a door. **Kept for the message:** the refusal names the piece that takes the first wrong step |
| **Powers as values** (Joe-E, Wyvern): `fs::write` needs a token that only protected code can make | A question about types only | `std` and the 493 packages do not ask for tokens, so somebody has to show that nobody calls them directly. That is this check. Good for the *inside* of entry points, later |
| **`forbid(unsafe_code)` and nothing more** | One line, checked by rustc | It speaks while compiling, which is too late. It has the gap of section 3. A package with one protected `unsafe` cannot have it. **Kept as the second judge** in packages without a protected place |
| **Compare with the parent:** refuse only what got worse | Could run today, with 10.2% judged | An old gap is a hidden way. A child edits what stands *behind* it, no function gets a new cause, and the door is open |
| **Let a proof come with the `unsafe`** | The end state for the protected places (U1) | Needs Verus and people. Not for code that an agent rewrites all the time |

## 7. What it must never do

- Say "clear" about something that it did not read, or in place of an error. A crash of the check is a refusal.
- Count a gap as closed because the name looks harmless. A name is a limit at best, and the report says how much is clear only by one.
- Have a list of exceptions ("this function is fine"). An exception is a new entry point, with a reason, or it does not exist.
- Trust what the child says about itself: a comment, an attribute, a record.

**Stays open:** which `dyn` or function pointer runs. rustc cannot say it either. The list of all that it can be is a complete answer and settles most of them.

## 8. Steps

| # | Step | Test that fails first |
|---|---|---|
| 1 | **Built (00fa92cdd).** Refuse `unsafe` on expanded code, rules 1 to 4 | One small program for each form in the Reference, one for each attribute that rustc counts as unsafe, `extern` in edition 2021, and an outside macro that wraps its argument. Each has to be refused; the same words in a string or comment must not. **Built:** 57 programs in `tests/rustc_reach/unsafe.txt`, each door program with a twin; `no_hidden_door_is_missed` reads them whole (every piece that a program names in its `refuse.txt` has to be `forbidden` for that, and in a twin no piece may be `forbidden`). The same words in a string or in a comment have a program (`quiet_words_in_a_string`, cleared), and so has an `unsafe` block of ours in the argument of `std::pin!` (`unsafe_in_the_argument_of_pin`, refused). **Open:** a macro of another package that calls a bare macro name which a `macro_rules!` of ours catches has no program (section 4: the check does not expand such a macro in the build of a program); the rule is unit-tested |
| 2 | Judge for step 1 | rustc with `-F unsafe_code` on the same programs and on all packages of ploke. We report everything that it reports. The only things that we report in addition are rules 2 to 4. **Built for the programs:** `rustc_refuses_what_it_lints` compiles each program whose `refuse.txt` says `by rustc` with `-F unsafe_code -F unsafe-attr-outside-unsafe` and wants an error, and each twin without `refuse.txt` and wants none. **Open:** a run over all packages of ploke, and what rustc reports there |
| 3 | The four answers in `Step` | A program with `T: Shape`: called with a harmless type it is clear, with a bad one forbidden, and the function itself is neither |
| 4 | A child is clear only if all pieces are | A program whose bad function nobody calls is refused |
| 5 | The ten lines as a list that the tool prints: each line with the count of pieces that rest on it | Take one promise away in a test (one package not read): no piece above it is clear |

**Judges for "clear", all there:** the small programs that try to fool the check (`tests/rustc_reach`, rustc ran them); rustc's MIR for each clear function, where each step has to lead to something clear; the machine code (`--binary`). At the last count (1 January, `ploke-tui`) no clear function reached a door there, of 2,055 that could be compared. 6 of these only make a `dyn`: what they reach stands in tables that they fill, and nothing calls it there. 29 clear closures are listed apart and not judged: ploke does not know which number rustc gives them, and another closure of the same function, or the code of the `async fn` around them, is on the list and not clear either. If all closures of such a function are clear and one is on the list, that is a hole and an error. The programs come first after each merge that makes something new clear. The judge of the machine code has a judge too: `check-reach --binary --programs` follows the same 633 programs, and is an error if a door is missed. Run it after a change of that walk, of `cut.txt`, and for each new program. From 31 December to 1 January it failed and nobody read it: 13 doors, of which one was a hole (an allocator of a package was taken for that of `std`). The small programs are built with the release in `rust-toolchain.toml`; before, it was the default one of the computer if Cargo did not start the check. `--binary <package>` knows nothing of protected code: only the programs judge that rule.

## 9. Cost

- The `unsafe` rule: one look at trees that are in memory anyway. A guess: well below a second for ploke.
- Four answers in place of a bool: some bytes for each step. A guess: a few MB.
- The walk is one pass over the groups. Its time is in the report of `check-reach`; I did not measure it again.
- **The real cost is code that is refused though it is harmless.** Today that is nearly all: 10.2% can be judged. An earlier estimate for the end, before outside code is well known, was 62 to 73% clear, with 15 to 20% that really reach the list. So a part of ploke has to be rewritten to be followed, or moved. How much is known only after lines 3 to 6 are built.

## 10. To decide by the owner

1. **May an editable function stay "can't tell" at the end?** This page says no: it is rewritten or moved behind an entry point. The other choice is a list of accepted gaps that you keep. That is less work and a place to hide.
2. **Tests with `unsafe` in editable code** (`set_var` in tests of `ploke-tui`): rewrite them before the loop runs tests, or keep tests out of the loop? This page assumes the first.

# Second check: rustc's own tests

**Which:** all files in `tests/ui/` under `imports`, `resolve`, `use`, `privacy`, `modules`, `hygiene`, `shadowed` with `check-pass`, `build-pass` or `run-pass`, also those that pass in only one of their variants. 316 files: 131, 55, 8, 37, 34, 49, 2. The lists are in `build/pass_*.txt`.
**How read:** each file was printed and read to the end, with the packages beside it (`auxiliary/`). Printed without blank lines and without four directives that say nothing about names (`run-rustfix`, `needs-`, `ignore-`, `only-`).
Not read: the files with the expected warnings (`.stderr`), and tests that must fail.
I did not run the tests themselves. Where a program is named, I wrote a small one after the test and ran that.

## A. Shows something that the table had no line for

| Test | What it shows | Program, and ploke's code as read |
|---|---|---|
| `imports/ambiguous-trait-and-struct-in-scope`, `ambiguous-trait-in-scope-and-underscore` | One glob brings a struct (or type) `Foo`, another a trait `Foo`. The name is unusable, but the methods of the trait work, in both orders. | `glob_struct_then_trait`: `b::Foo::go` twice. Now in the line `lib.rs::ensure_traits`. ploke collects traits apart from other names, so by reading it has this one (traits_here.rs:44-85). |
| `modules/mod_dir_path_multi`, `special_module_name_ignore` | One file is two modules by two `mod` lines. They are two sets of items, and `super` differs. | `one_file_two_mods`: `a::part -> a::run`, `b::part -> b::run`. Our page `design-shared-files` has it, linked from the names page. |
| `privacy/restricted/lookup-ignores-private` | A private *method* does not end the search: `x.run()` goes on to the next type by `Deref`. For names in a module it is the other way round (finding 4 of the report). | `private_method_deref`: `Inner::run`, then `Outer::run` from inside. ploke skips methods that the user cannot see (impls/methods.rs:1488-1493). Right. The two rules should stand side by side, since they are easy to mix up. |
| `hygiene/hir-res-hygiene` | `for`, `?`, `.await` never look up a name. In the test a package called `std` changes nothing. My program shows `for` beside an own `IntoIterator`, and `?`. | `desugar_ignores_names`: `loop 7`, `Ok(5)`. A matter of the page on unwritten calls. I did not check its code. |
| `imports/issue-62767` | `use m::*; use Same::Same;`: an import may bring the very name that its own path starts with. | No program. ploke has a rule for it (`skip`: "An import does not hide what its own path goes through", type_resolution_v2.rs). |
| `privacy/use-in-impl-scope-12729`, `required-pub-in-blocks`, `impl-privacy-cross-crate-2`, `issue-57264-1`, `-2`, `issue-92755`, `issue-117997`, `fn-returns-unnameable-type`, `reachable-unnameable-items` | An `impl` has no name. It counts wherever it stands, in a private module or a function too. A method can be called on a type that nobody can name from there. | No program. Belongs to `design-items-in-code`, which says it for functions. |
| `resolve/name-collision-in-trait-fn-sig` | `fn f(b: i32, b: i32);` compiles in a trait if it has no body. | No program. Changes no item. ploke must only not refuse it. Not checked. |
| `imports/ambiguous-panic-*` (4 files) | `panic!` by a glob beside the one of the prelude is no error but a warning. | No program. Both are macros that panic, so the check loses nothing. |

## B. Needs a nightly compiler, so it is not in code for our version

| Test | What it shows |
|---|---|
| `use/import_trait_associated_*` (3), `resolve/resolve-issue-135614` | `use Trait::function;`. Our rustc refuses it (`trait_fn_import`: E0658). If it becomes stable, a name of a module can be a function of a trait without a fixed type. **Look at this when the Rust version changes.** |
| `resolve/open-ns-5`, `-6`, `-8`, `namespaced-crate-self-import` | Packages called `a::b`. The first *two* words of a path are then one package. **Look at this too.** |
| `hygiene/` with `macro m() {..}`: 24 files; `imports/underscore-imports/hygiene*`, `private-from-decl-macro` | A `macro` looks up its own words where it is defined. In the table such lines are `not ours`, as only `std` can use it. But we read `std`: the page `design-std` has a rule for it, with a list of one macro looked at by hand. I did not check that list. |

## C. Has a line, but is worth keeping as a test for ploke

| Finding of the report | Tests |
|---|---|
| 4, an own private name hides the glob | `resolve/hidden_glob_reexports`, `imports/remove-unused-private-import-errors`. Program after the second: `variant_glob_hidden_type`. A private import hides only the *type* side of an enum variant, its value still comes through. |
| 1, visible per namespace | `privacy/privacy-ns`, `imports/private-from-decl-macro`, `privacy/ctor` |
| 5, traits in scope | `imports/underscore-imports/basic`, `cycle`, `intercrate`; `resolve/block-with-trait-parent` |
| 2 and 7, edition 2015 | `imports/import7`, `imports/empty-import-prefix-pass-2015`, `hygiene/xcrate` |
| 6, generic parameters | `hygiene/generic_params`, `resolve/type-param-local-var-shadowing`, `local-shadows-inner-generic` |
| 9, variables and items of a block | `resolve/blind-item-local-shadow` (`let foo` before `use bar::foo`: the variable), `hygiene/hygiene-dodging-1` (a variable `x` does not hide the module in `x::g()`) |
| Names of built-in types | `resolve/shadow-primitives`: nearly every case in one file |
| Same item by several globs | `imports/ambiguous-import-visibility-globglob*`, `overwrite-different-vis*`: it is no clash, and the most visible one counts |
| Packages before the prelude | `resolve/extern-prelude`; program `package_hides_prelude` |
| Macros with `#[macro_export]` | `imports/local-modularized`, `local-modularized-tricky-pass-2`: at the root, also when written in a function or in the length of an array, and before their line |

## What this check changed

Only the first line of A added a rule to the table. Reading the code again for these tests and for the comparison with the reviews showed two faults that neither the table nor the reviews had: `use x::{self}` *inside of a function* (finding 3, program `self_import_in_block`), and private traits that a glob in a function brings (finding 5, program `glob_private_trait`). It also corrected a line of mine, `lib.rs::traits_in_scope`: I had blamed the code for blocks of functions, where it is right.

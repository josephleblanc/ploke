# Design: macro calls inside function bodies

2026-12-30, branch `wren/m-bodymacros`, built. Adds to [design-call-graph](design-call-graph.md) (the tree of a body) and [design-macros-wren](design-macros-wren.md) (calls in the place of items). Derives, attribute macros and procedural macros are not part of it.

## What is there

`check-reach` on ploke, with the list of protected code, written code without tests: 1,866 pieces are clear, 29,234 cannot be told. Functions that each macro keeps open (one can be kept open by several):

| | | | | | |
|---|---|---|---|---|---|
| `format!` | 5,478 | `tracing::trace!` | 360 | `println!` | 152 |
| `stringify!` | 1,533 | `panic!` | 330 | `quote!` | 125 |
| `matches!` | 1,358 | `unreachable!` | 296 | `assert!` | 113 |
| `vec!` | 1,356 | `eprintln!` | 253 | `thread_local!` | 101 |

116 names in all. Those of `std` are most of it, so they come first, then our own, then `tracing`, whose macros are read from the package.

## The way

**1. When.** A body is lowered while its file is parsed, before it is known what a macro name means. So each call in a body leaves a *pending call*: its ID, its place, the range of its argument, its path. The body as a whole becomes an entry of the walk that expands a module, beside the entries for derives, and remembers the module, the textual scope and the build at that place. At the end, when all names are known, the bodies are expanded side by side, and calls within results go through the same queue. Packages that a name needs are read in rounds, as for derives.

**2. Where the result goes.** `MacroCall` gets a result. An expression, pattern or type hangs below the ID of the call. `$e:expr` goes in as one expression, so `$e * 2` with `1 + 2` is `(1 + 2) * 2`. Statements are put into the block after the call, since a made `let` holds for what follows; made items and imports go into the block's lists. A made block stays a block, since its end decides when a value is dropped. A call without a result keeps a cause (`NotExpanded`). `Block::made_names` ("a macro here may make this name") is empty once every call of the block is expanded.

**3. IDs and places.** Made parts get IDs from the ID of their call, so no ID of a written part changes. A token of the argument keeps its place in the file, as a span of rustc does. A made token has the place of the call. Several parts can share a place then, so whoever joins by place also compares kind and name, and takes no answer if two fit.

**4. Hygiene.** Each token has a *context*: the calls that made it. A `macro_rules!` hides only local names and labels, so only those get a `Name` of their own: same text, other ID. Items, types, fields, methods and imports do not. A lookup compares locals by ID. If it passes the definition of the macro that made the name, going outwards, the mark comes off: so a macro defined in the body sees the locals before it, and one of a module sees none. This is `resolve_ident_in_lexical_scope` of rustc, with `MacroRulesNormalizedIdent` for locals. The code of a function that a macro has made follows the same rule; there only words that both the macro and its caller have written get another ID.

**5. Definitions in the body** hold from their statement to the end of the block, textually, and hide those of the module. If a call before it was not expanded and has that name among its words, the name is not sure, and the later call is a gap.

**6. `$crate`** is the package of the definition: `crate`, or the name under which the caller knows it. If the caller does not know it, or means another package by that name, the path is a gap that says so. It is never a link to another item.

**7. Macros of `std`.** Their rules are copied for the 25 that are called and go through the same engine. `panic!` and `unreachable!` follow the edition of the caller. The copies are those of Rust 1.101.0: if the last build of the project had another compiler, or there was none, each call is a gap (`target/.rustc_info.json` says it). What they make has the full path, such as `::std::io::_eprint`, so the list of forbidden functions can name it. The source of `std` takes their place once it is read; all copies are in `ploke-mbe/src/standard`.

**8. Built into the compiler**

| Macro | What it becomes |
|---|---|
| `format_args!` and its kin | `Argument::new_display(&x)` and so on for each hole, as in rustc's lowering. `{x}` is the `x` of whoever wrote the text. That `new_display` runs `Display::fmt` of the type is a fact about that function, for the types lane |
| `assert!` | `if !c { panic }`, by edition |
| `concat!`, `stringify!` | The text |
| `line!`, `file!`, `env!`, `cfg!`, `include_str!`, ... | A value from the build. Its content is not stored: a line number would change IDs |
| `asm!`, `compile_error!`, all others | A gap with its name |
| Procedural (`json!` is not one, `select!` uses two) | A gap. They are never run |

## How others do it

- **rustc** expands before it resolves: `rustc_expand` puts the result into the syntax tree, `mbe/transcribe.rs` marks each made token, and names are looked up later with the marks. `rustc_ast_lowering/src/format.rs` builds what `format_args!` runs.
- **rust-analyzer** lowers a body on demand and expands each call when it gets to it (`expr_store/lower.rs`, `collect_macro_call`), into the same arena. Statements are put into the block around, definitions are statements with a scope of their own, bindings and paths have a `HygieneId`.

## Another way, and why not

**Lower bodies at the end**, with macros, as rust-analyzer does. It is simpler: no pending calls, one recursion. It loses because the file is parsed by then and its syntax tree dropped (`syn` trees cannot go to another thread). Keeping the text and parsing every body twice costs about as much as parsing all of ploke, and bodies without macros pay too. **Expanding the text of the body first** and lowering the result once loses all places and changes the IDs of written code.

## What would break it

- A made and a written `x` in one closure; a macro that gets a name and binds it (`mylet!(x)`), and one that binds its own.
- A macro in the body that uses a local which is hidden again before the call.
- `macro_rules!` made by a macro, in a body; the same macro name before and after a new definition.
- Statement calls whose last expression is the value of the block, with and without `;`.
- One file in two targets where the name means two macros: a gap, not the first one.
- A local function called `format`, an own macro `vec`, a crate renamed to `std`.
- An argument that is copied twice: two parts at one place, and what is dropped or called runs twice.
- A call that `syn` cannot read (`super let` in `pin!`, written as `let` in our copy): a gap.

## How it is judged

`compare-rustc --made`: each known call inside a macro call has to be a call in the MIR of that function, and each call of the MIR has to have a name in the tree. Only the last name of a path is compared, in functions that both have, in 13 packages: 994 are there and 25 are not. 18 of these are `write_box_via_move`, which rustc replaces before the MIR, and 7 are texts that rustc puts together at compile time. The other way 1,074 of 18,094 calls have no name here. Those looked at are run by types (`Deref`, `.await`, `a..=b`), or stand in `asm!`, which is a gap. `compare-rustc --bodies`: none wrong, before and after.

## What is open

- **No bound for nesting.** A macro can put any number of brackets around its argument, up to the limit of 2,000,000 tokens for one call. A level takes about 15 KB of stack in a debug build, and the threads have 64 MB. The deepest code in ploke has 150 levels, in six packages at most 33. Beyond about 4,000 the program would end with a stack overflow; a refusal with the place would be right.
- **`check-reach` still counts each macro call as open.** It reads the text of a function by itself, for the operators and drops that no table has, and does not see those in made code. It has to read the tree.
- **Gaps by cause:** the version of a package is a guess, `include!`, `thread_local!`, `asm!`, `compile_error!`, procedural macros, calls in a `mod` inside of a body, and names of modules that a block declares.
- **Not told:** a macro that another macro has defined, both outside of functions, does not tell the words of the two apart. If a call in the place of items is not expanded, it could define a macro with the name of one of `std`.

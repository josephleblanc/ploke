# Design: the call graph

2026-12-30, branch `wren/m-calls`. Earlier texts are in the history of this file. What the check of protected code still cannot see is
in [protection-gaps](../2026-12-30_protection-gaps.md). The next step, types of expressions, is [design-types-in-code](design-types-in-code.md).

**In the database today:** links for all names in code (tables `body_*`), read from a flat list of names. The list says `name` for
`x.name()`, but not what `x` is, so types cannot be worked out from it. That was my mistake: I chose the tables by measuring, and did not
check the form in memory against the next step, nor look at rust-analyzer.

## The form: one tree for each body

While a file is parsed, each body is lowered from `syn` to a tree of our own, `Code` (`syn_parser/src/parser/code.rs`): lists of
expressions, patterns, local names, written types, blocks and paths, which refer to each other by typed ID, with the place of each. All later
steps walk it: names, then types of expressions, then calls and what is handed over. When the package is stored, the trees are dropped.

**The base is the owner's design of June** (`2026-06-22_call-graph-id-domain-correction.md` in `69bf64e28`): items, types and expressions are
three worlds of IDs, an ID can only be made by the parser when it has seen that syntax, both ends of a link are typed, and what is not proven has
an explicit status.
- `ExprId`, `PatId`, `LocalId`, `TypeRefId`, `BlockId`, `PathId`, and one for each kind of call: `CallId`, `MethodCallId`, `OperatorId`, `ForId`,
  `MacroCallId`. None is a `NodeId` or `TypeId`. Only the module that lowers can make one.
- Links inside a body are typed too: `Local::from` leads from a name to the expression whose value it has, and says whether it is all of it, a
  part, a parameter, or given later.
- A name leads to an enum: a local name, items, a path outside, or a gap with its cause. There is no link "perhaps".

**Departures from June, and why:**

| June | Here | Why |
|---|---|---|
| Only calls have IDs | All expressions, patterns and names | What `x.name()` runs depends on `x`, and that on any other expression |
| Owners are functions and methods | Also consts, statics, macros | Their code runs as well |
| Relations `BodyContainsCall` | The tree | Containment cannot be missing or wrong |

## IDs in a body

The owner's decision: real IDs, made as those of types. `parser/code/ids.rs` is the only place that makes them, and what is in them is private, so plain
numbers as rustc's `ItemLocalId` can replace them later without a change elsewhere.

- **Made from** the owner, the kind, the IDs of the parts in it, every token that is in none of them, and its number among equals in that owner. Only places,
  layout and comments are left out. Nothing has to be listed: a token that nothing here knows still counts. An attribute and `( .. )` are in the ID of what is around
  the expression. In a macro call it also counts whether two signs touch, since a macro can see that.
- **Tested on real code** (`parser/code/every_token.rs`): bodies of ploke, syn, tokio, chrono, itertools and regex-automata, one token changed, removed or added
  at a time. No expression around the change may keep its ID. 330,000 changes that still parsed, 0 kept one.

- **After an edit** an ID means the same code or nothing. If `send(blah)` becomes `receive(blah)`, the old ID of the call, of what it calls, and of
  all around it find nothing. `code.get(id)` says `None`; `code[id]` stops with the ID and the owner in the message. The same if the ID is from another function.
- **Two equal calls** have the numbers 0 and 1. If the first goes, the second takes its ID. No stored fact can go wrong by that: facts with
  such IDs are only stored as part of all facts of their body, which are replaced in one step, and no other table may keep such an ID. The same rule covers an
  `x` that stays as written while its `let` changes. Today no table has one.
- **The same text gives the same IDs.** Each body is lowered alone, from front to back, so other files, threads and a rescan change nothing. A macro call has its ID
  from its path and tokens. What it makes, once it is expanded, hangs below that ID, so no other ID in the body changes.
- **Keeping trees of unchanged functions** is possible later. A tree depends on the ID of the owner, its text, the active `cfg`s, the edition, and later on what its
  macros make, and on nothing else. The tracking hash stands for the text only, so the others have to be compared too. What names *lead to* is not in the tree and has to be looked up
  again: `use disk::save;` to `use network::save;` changes `save(file)` in a function whose hash stays (tested).
- **A fingerprint of what a function does** is possible later: the ID of the outermost expression already changes with each part, and not with the layout.


## How others do it

| | Form | Names in blocks | Types |
|---|---|---|---|
| rust-analyzer | `hir_def::expr_store`: arenas of `Expr`, `Pat`, `Binding`, `TypeRef`, places kept apart (`lower.rs`, `collect_expr`) | `nameres.rs`, `block_def_map`: a block with items is a small module | `hir_ty::infer`: one table by `ExprId` |
| rustc | AST, HIR (`rustc_ast_lowering/src/expr.rs`), MIR | `rustc_resolve::late`: one stack of `Rib`s, for local names and for blocks (`build_reduced_graph_for_block`) | `rustc_hir_typeck`. Calls are read from MIR (`rustc_monomorphize/src/collector.rs`) |

The form is that of rust-analyzer, the search for names that of rustc. `for`, `?` and `.await` stay kinds of their own instead of being rewritten
into calls, so that a gap can say what was written.

## Alternatives that lose

1. **Add to the flat list** a number for the receiver, the value of a `let`, the arguments. Each question about types needs one more link, until it is
   a tree that no compiler checks. The work of August went that way: each *shape of code* had a type and a proof, 20,000 lines. Here the language
   fixes the kinds (about 40), and what `x` is follows from one function that calls itself on the parts of `x`.
2. **Parse a body again when it is asked for**, as rust-analyzer. Every body is asked for once, so all code is parsed twice.
3. **Lower to MIR.** It has every call, also `Drop`, but needs all types first.

## The hard cases

| Case | How it goes through |
|---|---|
| `x.name()` | The type of the receiver goes to `Impls::method`. Until then a gap with the limit "a method called `name`" |
| Closures, function values | The code of a closure counts for the owner that writes it. A function named without a call is handed over. `f()` for a local `f` runs what the name holds, or what was given |
| Operators, `?`, `for`, `.await` | Calls of a known item of a trait of `std`, linked as "any impl of it" until types say which |
| `Drop`; code outside that calls ours (`sort` runs `cmp`) | Whoever makes a value or hands over an impl answers for it. Until types are known: who names a type reaches its impls of traits |
| `T::go(&x)`, `Default::default()` | "Any impl" of the item of the trait. The impls are one table for each package, joined when asked, so a new impl does not change the rows of callers |
| Macro calls in code | Later the result is lowered into the same tree, below the ID of the call. Until then a gap |

| Blocks with items | A small module. A scope that *may* have a name, because of a macro or a glob import, stops the search with a gap |
| Items in code | They have no nodes. Their code counts for the owner around them, and an `impl` in code leads to that owner |
| Unread, derived and foreign code; attribute macros | No tree, a gap until then: see the next section. On items the mark is `attribute.state` (branch `wren/m-users`) |

| Several targets | One tree for each file. Names are looked up for each target, and links **and** gaps of all are kept |
| Code of dependencies | The same, once for each version and set of features. Not now |

## What resolves each open case

The goal is that a call is **resolved**: every function that it can run is known. **Open** (marked) is a failure that happens to be safe, **missed** (no sign) is a
fault. So a form that can only mark a thing loses against one that can resolve it later.

| Open today | What resolves it | What the tree has for it |
|---|---|---|
| `x.name()`, `T::name()` | Types of expressions, then `Impls::method` | The receiver, and `Local::from` for names |
| Items of traits, `dyn` | All impls of the trait, for types that the program makes | Types named in code |
| Calls of values: closures, `fn` pointers, fields | The type of the value. For a pointer all functions with that signature that are named without a call | `Local::from`, arguments of each call, names of fields |
| `Drop`, operators, `?`, `for`, `.await` | Types, then the impl of the trait of `std` | One kind of call for each. The end of each block for `Drop` |
| `macro_rules!` in code | Expanding it as for items (`ploke-mbe`) and lowering the result | The path and place of the call |
| Macros built into rustc (`format_args!`) | A rule for each: which traits it calls on which arguments | The same |
| Built-in derives, on items and in code | Their code is known, and is lowered as if it were written | The derives of each item, names of fields |
| Items in code | The same search as for names in modules | Items, imports, generics, fields, also of a `mod` |
| Code of dependencies | The same tree for each version and set of features. Callbacks through the impls that are handed over | - |
| Functions that nobody calls but the system (`.init_array`, replaced symbols) | They are starts, by their attributes | - |
| **Output of procedural macros and build scripts** | **Nothing here.** ploke does not run them. The owner decides | One way in: the lowering takes the expanded syntax in place of the item or call |

A foreign function, inline assembly and `transmute` to a function are not open cases: each is a thing to forbid by itself, and the tree has them by name. The lookup takes
`Code` apart field by field, so it cannot pass over `unread` and `attributes`.

**Every answer** is `ploke_core::Answer`: `All`, or `AtLeast` with what is missing. A function that returns one has a test in which something is missing.

A written call that fits nothing is the gap `NothingFits`, not an empty list: the code compiles, so ploke has a fault there.


## Compared with the two other designs


*Independent*: `design-bodies-independent.md` (`wren/m-body-design`). *Free*: `2026-12-30_code-inside-functions.md`. The tree and the names on it are needed in all
three.

| Point | This one | Independent | Free | Taken |
|---|---|---|---|---|
| Form in memory | Lists by kind, 12 typed IDs | One list of nodes, `ExprId`, `MethodCallId` | Values and steps | **This one**: more is checked by the compiler. Values and steps can be made from it: nothing they need is missing |
| Generic calls, `dyn`, closures | Who names the type | Who hands it over | Follow the value | **Independent**, once there are types. Ours is only the step before |
| Gaps | Kind, cause, path, place | Also a limit | Named in the answer | **Independent**: a limit in each gap |
| An answer | One enum | Facts and gaps | `All` or `AtLeast` with what is missing | **Free**: a list cannot be read without seeing that it is not complete |
| Types | - | One body at a time, only from signatures | Over all code | **Independent**: parallel, and an edit stays local |
| Names in blocks | One stack, "may have it" stops | A scope for each block | - | **This one** |
| Judge | rustc's names by place | MIR by place, `mono-items`, a stop rule | rustc compiles the printed form | **Independent** |
| Trust | - | - | A small check that a list is closed | **Free**, for the deny list. It works on any of the three |
| Stored | Rows | One value for each body | Facts and answers | **Open, for the owner** |

**Counterexamples**, all compiled and run:
- *"Misses nothing"* (independent). `impl Tr for L { type A = Door; }` and `fn f<T: Tr>() { <T::A as Go>::go() }`: `f::<L>()` runs `<Door as Go>::go`, and no
  body says so. An impl has to be an owner of facts, for the bounds of its associated types. And `Makes` has to include naming a const
  (`let _ = GUARD;`) and a constructor as a value (`.map(Guard)`): both run `Drop`.
- *A list closed under calls is never too short* (free, point 4). A function in `#[link_section = ".init_array"]` runs before `main`. A
  `#[no_mangle] extern "C" fn getenv` is called by `std` itself. Such items have to be starts, besides `main`.
- *rustc refuses the printed form if ploke misunderstood* (free, point 5). Not for a `Drop` that ploke did not see, nor for a callback that generic code of `std`
  makes: neither is in the text, so rustc accepts it.

## Tables

Measured on ploke (43,471 items that can have code), release, all links and gaps with their places:

| | One row for each item (built) | A row for each link and gap |
|---|---|---|
| Rows | 122,000 | 390,000 |
| Saved file, these tables only | 66 MB | 100 MB |
| What an item names | 0.16 ms | 0.33 ms |
| Who names an item, by the links | 0.25 ms | 0.16 ms |
| All links and gaps, for a check of everything | 0.45 s | 0.65 s |

**What decides is not the size.** With one row, what is missing stands beside what was found, so it cannot be read without it. With rows, "no gap" and "nobody
looked" are both "no row", and each query has to ask a second table. The price: Cozo cannot ask for one link inside a list by itself; `ploke-db/src/code_uses.rs`
reads it in Rust.

- **`body`**: for **every** item that can have code: what it leads to here, the full paths outside, and the gaps, each with its places. How a target is meant is
  in the link: this one, one of several, or any impl of the item of a trait. Where there is no Rust code to read, the row says why: foreign, made by a derive, not readable.
- **`body_outside`**: where the paths outside end. Apart from `body`, since it changes when the other package does. A path that was not looked up is an error when read.
- **`body_user`, `body_outside_user`**: the way back, IDs only.
- **`open_code_at`, `open_code_total`**: the way back for the gaps, by name, so that the question who uses an item does not read all code.
- **From the item of a trait to those of its impls** there is no table: `type_user` (role `ImplTrait`) and `syntax_edge` have it, and are joined when asked.
- **Reading** gives `Answer`: complete, or at least this much with the gaps. `users_of` counts everything that can hide a user, so it is complete only in a small package.
- **Older databases:** the app and `import_from_backup` refuse them by their format. `create_new_backup_default` does not look at the format, and `ploke-eval` opens its
  starting databases with it. There every question about code is an error, since the tables are missing, and all other tables are as before.


**Rows for expressions** do not exist. Rows that point at one, such as for the arguments of a call, can use its ID. A row for each would be 924,000 rows
for ploke, or 264,000 for calls only. To follow a single call through edits is not a goal (the owner).

## What it makes harder later

- One more form between source and database: new syntax has to be added in the lowering. What it does not know is always a gap.
- Changing one function still means reading its file again.
- Trees live until the package is stored, which costs memory at the peak.

## Measured

ploke, 30 packages, release, only parsing, all trees held at once, medians of 7 in turns:

| | Time | Peak |
|---|---|---|
| No code read | 4.49 s | 386 MB |
| Flat list | 4.43 s | 437 MB |
| Tree | 4.84 s | 529 MB |

27,254 trees with 924,476 expressions, 164,194 patterns, 128,873 local names, 395,829 paths, 86,429 calls, 143,571 method calls, 33,773 operators and
37,571 macro calls. Nothing was left unread.

What the IDs cost, measured later in the same way:

| | Time | Peak |
|---|---|---|
| Flat list | 4.39 s | 447 MB |
| Tree with plain numbers | 4.71 s | 537 MB |
| Tree with these IDs | 5.77 s | 651 MB |

So 1.1 s and 114 MB, for the 924,476 expressions and about as many other parts. A first form that did not have every token in it took 0.6 s.

The memory is only used until the package is stored. After indexing ploke and giving free memory back, 511 MB are in use with trees and 512 MB without (medians of
3). The peak of the whole indexing goes from 907 to 1,176 MB (the flat list, 60 MB, is still there beside the trees), since all packages are parsed before the first is stored.



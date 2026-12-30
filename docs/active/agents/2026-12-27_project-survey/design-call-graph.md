# Design: the call graph

2026-12-30, branch `wren/m-calls`. Earlier texts are in the history of this file. What the check of protected code still cannot see is
in [protection-gaps](../2026-12-30_protection-gaps.md).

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
| `CallId(Uuid)` | A number in a list of one body, with a typed ID | The compiler checks the same. The same source gives the same numbers, so (owner, kind, number) can be a key in the database later without another tree |
| Only calls have IDs | All expressions, patterns and names | What `x.name()` runs depends on `x`, and that on any other expression |
| Owners are functions and methods | Also consts, statics, macros | Their code runs as well |
| Relations `BodyContainsCall` | The tree | Containment cannot be missing or wrong |
| Not checked: | That a number belongs to *this* body | It is an index, as in rust-analyzer |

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
| Macro calls in code | Kept with their tokens. Later the result is lowered into the same tree, at the place of the call. Until then a gap |
| Blocks with items | A small module. A scope that *may* have a name, because of a macro or a glob import, stops the search with a gap |
| Items in code | They have no nodes. Their code counts for the owner around them, and an `impl` in code leads to that owner |
| Unread, derived and foreign code; attribute macros | No tree, always a gap. On items the mark is `attribute.state` (branch `wren/m-users`) |
| Several targets | One tree for each file. Names are looked up for each target, and links **and** gaps of all are kept |
| Code of dependencies | The same, once for each version and set of features. Not now |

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

Owner, target, and how the target is meant (runs, only named, any impl, one of a list) are the key; the kind and the places are the value. One list
of gaps with kind, cause, limit, path and place. One table from the item of a trait to the items of impls. One that starts with the target.
Forms, rows and bytes: to be added here before that step.

**An ID in the database for each expression is open** (the owner decides). Owner and place already name an expression in one state of the code. It would
make possible: rows that point at an expression, such as the arguments of a call. It costs up to 924,000 rows for ploke,
or 264,000 for calls only. The number of an expression changes with an edit above it in the same body, so alone it does not follow
a call through edits.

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
37,571 macro calls: 116 MB. Nothing was left unread.

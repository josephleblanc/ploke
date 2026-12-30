# Design: the call graph

2026-12-30, branch `wren/m-calls`. It replaces the text of 2026-12-28, which is in the history (`git show c499d6b7a:<this file>`).
What the check of protected code still cannot see is in [protection-gaps](../2026-12-30_protection-gaps.md).

**Built today:** links for all names in code, in the tables `body_*`. They come from a flat list of names that is made while a file is
parsed. The list says `name` for `x.name()`, but not what `x` is, and it leaves out types, operators, arguments and `let`. So types
cannot be worked out from it. That was my mistake: I chose the tables by measuring, and did not check the form in memory against the next
step, nor look at rust-analyzer.

## The new form: one tree for each body

While a file is parsed, each body is lowered from `syn` to a tree of our own, `Code`: lists of expressions, patterns, local names, written
types and blocks, which refer to each other by number, and a list with the place of each. The `syn` tree is dropped as today. All later
steps walk `Code`: names, then types of expressions, then calls. When the package is stored, the trees are dropped.

**Three worlds of IDs**, from the owner's design of June (`2026-06-22_call-graph-id-domain-correction.md` in `69bf64e28`):
- `ExprId`, `PatId`, `LocalId`, `TypeRefId` and `BlockId` are types of their own, and none is a `NodeId` or `TypeId`. Only the lowering can
  make one, and only when it has seen that syntax. They hold within one body.
- Both ends of a link are typed: the owner is a `BodyOwnerId`, the target a `BodyTargetId`. The answer for a name is an enum: a local name, an
  item, an item of a trait, one of a list, outside with its path, or a gap with its cause. There is no link "perhaps".
- What the compiler does not prove: that a number belongs to *this* body. It is an index, as in rust-analyzer.

**Nothing is skipped silently.** The enums of `syn` are `#[non_exhaustive]`, so the lowering must have a last arm. It makes `Expr::Unread`, which is
a gap, and `compare-rustc` counts these. All walks over `Code` are a `match` without a last arm, so a new kind of expression does not compile until
each walk handles it.

## How others do it

| | Form | Names in blocks | Types |
|---|---|---|---|
| rust-analyzer | `hir_def::expr_store::Body`: arenas of `Expr`, `Pat`, `Binding`, `TypeRef`, with a separate map to places (`expr_store.rs`, `lower.rs` `collect_expr`). Made when asked for, and cached | `nameres.rs` `block_def_map`: a block with items is a small module | `hir_ty::infer`: one table by `ExprId` |
| rustc | AST, then HIR (`rustc_ast_lowering/src/expr.rs`), then MIR | `rustc_resolve::late`: a stack of `Rib`s on the AST; `build_reduced_graph_for_block` makes a module | `rustc_hir_typeck`, on HIR. Calls that run are read from MIR (`rustc_monomorphize/src/collector.rs`) |

We take the form of rust-analyzer. Two differences: ploke needs all bodies, not only those on the screen; and `for`, `?` and `.await` stay kinds of
their own instead of being rewritten into calls (`collect_for_loop`, `collect_try_operator`), so that a gap can say what was written.

## Alternatives

1. **Add to the flat list**: a number for the receiver, for the value of a `let`, for arguments. Least work now. But each question about types needs
   one more link between entries, until it is a tree without a compiler that checks it. The work of August went that way.
2. **Keep only the text, and parse a body again when it is asked for**, as rust-analyzer does with its cache. No memory. But every body is asked for
   once, so all code is parsed twice, and places in code made by macros are lost.
3. **Lower to MIR** as rustc does. It has every call, also `Drop`. But it needs all types first, and an order of steps that we do not ask about.

**Why this does not grow as the branch of August did** (more than 20,000 lines): there each *shape of code* had its own type and proof, such as "a
local name with a method call on a path". Here the language fixes the number of kinds (about 40 expressions, 16 patterns), and what
`x` is follows from one function that calls itself on the parts of `x`. A new shape is a new combination, not new code. The check: if a
kind of expression needs a second type, or a walk asks for the parent of a parent, something is wrong with this design.

## The hard cases

| Case | How it goes through |
|---|---|
| `x.name()` | `MethodCall { receiver, name, args, types }`. The type of `receiver` goes to `Impls::method`. Until then a gap with the name |
| Closures, function values | `Closure` is an expression of its owner, so its code counts for the owner that writes it. `f()` for a local `f`: the value of the `let` if there is one, otherwise the gap "a value". A named function counts as used, as in rustc |
| `+`, `==`, `x[i]`, `*x`, `?`, `for`, `.await` | Each is a call of a known item of a trait of `std`, such as `ops::Add::add`, and gets a link "any impl of it", until types say which |
| `Drop`, and code outside that calls ours (`sort` runs `cmp`) | Not visible as an expression. The wide rule: who names a type reaches its impls of traits. So all types in code are recorded |
| `T::go(&x)`, `Default::default()` | A link "any impl" to the item of the trait. Which impls there are is one table for each package, joined when asked, so a new impl does not change the rows of callers |
| Macro calls in code | `MacroCall` with its tokens. After all files are known, its result is lowered into the same tree, with the place of the call. Until then a gap |
| Blocks with items | A block is a small module: its items, imports, and "a macro here can make more names". A name is searched from the inside out, local names and blocks on **one** stack, and a scope that *may* have it stops the search with a gap |
| Items in code | They have no nodes, and their code counts for the owner around them. An `impl` in code is kept with its type and trait and leads to that owner |
| Derived, foreign and unread code, attribute macros | No tree, but a gap with the cause, always |
| Code of dependencies | The same tables, made once for each version, set of features and target (review, section 4). Not now |
| Several targets | One tree for each file. Names are looked up for each target, and links **and** gaps of all are kept |

## Tables

Owner, target, and how the target is meant (runs, only named, any impl, one of a list) are the key; the kind and the places are the value. One list
of gaps with kind, cause, path and place. One table from the item of a trait to the items of impls. One that starts with the target.
Forms, rows and bytes: to be added here before that step.

**An ID in the database for each expression is open** (the owner decides). Owner and place already name an expression in one state of the code. An ID
would add: following one call through edits, and rows that point at an expression, such as the arguments of a call. It costs a row for
each expression, and an ID made from the place changes with every edit above it in the same function. Numbers: below.

## What it makes harder later

- One more form between source and database: new syntax has to be added in the lowering.
- The numbers change with each parse, so nothing may store them.
- Changing one function still means reading its file again.
- Trees live until the package is stored, which costs memory at the peak.

## Measured

To be added by the prototype: all bodies of ploke lowered. Limit: about 2 s and 150 MB at the peak.

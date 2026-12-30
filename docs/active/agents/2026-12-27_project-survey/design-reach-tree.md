# Design: `check-reach` reads the tree

2026-12-30, branch `wren/m-bodymacros`. Status: agreed with the coordinator and with lane `runs`, whose files `xtask/src/reach` are. Step 1 is built.

Today `reach/source.rs` parses the text of each body a second time with `syn`. It sees no macro call from inside, so each one is a gap, although the
tree has the expanded code. 480 functions wait for nothing else. That is an upper limit, from a trial in which these gaps were ignored; what stands in the calls brings gaps of its own.

## Who answers what

| | Lane | By |
|---|---|---|
| **Sites:** where in the code something can run | this one | `BodyReport::sites()`, new file `bodies/sites.rs` beside `dropped.rs` |
| Which values can be dropped | `runs`, is there | `BodyReport::values()`; `sites()` does not repeat it |
| What a name leads to | `calls`, is there | the uses, and the stored rows for other packages |
| Type of an expression, conversions, methods | `calls`, being built | by `ExprId` |
| What an operator, `?`, `.await`, `for`, a conversion or a drop runs for a type | `runs`, is there | `Impls::operation`, `converted`, `drops` |
| What a function of `std` runs of what it is given | `runs`, is there | `Impls::run_by_std`, for the types of all arguments and of the result |

```rust
pub struct Site { pub what: SiteKind, pub place: BodyPlace, pub around: Around }
pub struct Around { pub closure: Option<ExprId>, pub is_const: bool }

pub enum SiteKind {
    /// A path that names an item, by its number in the uses. `None`: no use has it, which is a gap.
    Name { path: PathId, number: Option<usize>, call: Option<CallId> },
    /// A call of what a value holds.
    Value(CallId),
    Method(MethodCallId),
    Operator(OperatorId), // also `*x`, `x[i]`, `x?` and `x.await`
    Field(ExprId),        // can go through `Deref`
    For(ForId),
    Macro(MacroCallId),   // not expanded, with the cause
    Derive(PathId),
    GlobImport(BlockId, usize),
    Attribute(usize), LeftOut(usize), // by their number in `Code`
    Unsafe, Unread,
}
```

A conversion, where rustc may put a `Deref`, is not a site: where one stands depends on types, so it comes with them. Until then the rules of `reach/tree.rs` name these places, as those of the
text did.

In step 2 `runs` has one function for a `Site`, and one for all `CodeValues` of an owner: what is given to the caller counts only if something that is kept can run code. Both take IDs, so nothing is joined by bytes there. For each function of
`std`, the first one also gives the gap that its own code is not known.

## Two steps

1. **The tree with the rules of today.** `source.rs` is rewritten over `sites()`: the small list of what is known of a type (`Number`, `Reference`, ..) and all its rules stay. The only
   change that is meant is what stands in macro calls, so every other difference is a fault. No type is needed for this.
2. **Types in place of these rules**, one kind of site after another as `calls` and `runs` have them. That is work of those two, in one function each. The list of what is known goes then.

Signatures and fields are read from the text in step 1 as they are now. They go in step 2.

**When.** The trees are gone once a package is stored. So `check-reach` walks them between `parse_workspace` and `store_workspace` and keeps the sites by owner. No table and no row changes. It costs
one more lookup of names; the time will be in the report. *Not taken:* sites as rows (about a million, for one reader), or trees kept in the database object (memory for all who use it).

**Places in made code.** Several parts can have the place of one call. A stored link is joined by place and kind, and all that fit count, for each site there. That can say too much, never too little. Whether a path has
a use at all is asked by ID before that, so one name cannot hide that another is missing. If several closures have one place, what is there counts for each.

## What the text shows today and the tree does not

| Today | Tree | What is done |
|---|---|---|
| `unsafe { }` | `BlockKind::Unsafe` | nothing to add |
| `unsafe fn` | not for functions in code | a field in `Function`; the owner's is in its node |
| `#[no_mangle]`, `#[export_name]`, `#[target_feature]`, .. | only attributes that can change the code are kept | all are kept, each with its name and whether it can change code. The stored row takes the same ones as now |
| **`#[cfg(not(debug_assertions))]`** and any flag | **left out without a word**: off in the build that ploke reads. The text takes both sides | a list of what was left out, with place and condition. A gap, unless it is off in every build of the child. Which builds those are is one value in one place (`reach/builds.rs`), not a rule of the walk. Nothing pins the profile of the child today, so `debug_assertions` can be both |
| Whole items under such a `cfg` | not in the graph | counted, as now, with a line of its own. Not solved here |
| `asm!` | a macro call that is not expanded | the same gap, with its name |
| `extern { }` | names in the tree | a call is a `foreign` gap, as now |
| Syntax that `syn` does not read | `Code::unread` | the same gap |
| A macro call in an `impl` or `trait` in code | not expanded, noted in `Code::unread` | a gap, as now. How many there are is counted in step 1 |
| `use a::*` | in the tree | the same gap |

New gaps that the text did not have: a derive of another package on a type in code, a literal that is not read, a macro call in a pattern or type.

**Nothing in silence.** Each `match` names all kinds, without a last arm. And after the walk each expression, pattern, path and call of the tree has to have been visited: if not, `check-reach` ends with an error and the place.
A forgotten branch is a fault in ploke, not a gap.

## How it is judged

1. **Gap by gap.** Both readers run on all of ploke in one process, until `source.rs` goes. Each gap and step of the text has to be in the tree, at the same place and with the same reason, or in an expanded call, or fall under a rule that
   is written down with its number. This finds what sums and answers hide: a function with three gaps that loses one.
2. **By piece** (`--against`). Each piece that became clear is listed and compared with rustc's MIR: all of its calls and drops lead to clear code. If a package cannot be compared, its pieces are counted as not checked.
3. `--programs`: none of those with a door is clear. New programs: a door in an argument of `format!`, in a rule of a macro of the code, in a closure that a macro makes, behind `cfg(not(debug_assertions))` in a block, and in `Drop` of a value that a macro makes.
4. Time and memory before and after.

### The rules for what only one reader has

On all of ploke, outside of macro calls that are now expanded, both readers have the same gaps and steps but for these:

1. `None => ..`: the text took a pattern with a capital letter for a new local name. It is an item, and what is known of it is unknown.
2. A name that holds `matches!(..)`, `cfg!(..)` or another macro that is expanded now: `!is_plain` is `!` on a `bool`, and a `bool` cannot be converted or dropped. The same for texts from `stringify!`, `concat!` and `env!`.
3. `|=`, `&=` and `^=` on numbers and `bool`s cannot panic. The text said that they can.
4. Code under a `cfg` that is off is one gap, `left-out`, in place of the gaps that stand in it.
5. The place of `x[i]`, of a call in parentheses, of a closure with `move` or `|..|`, of an `unsafe fn` and of a glob import is another by a few bytes. A gap can so fall together with one of the same name that starts there.
6. `(&[..])` in parentheses is the same as without them.
7. `self()`, a call of what `self` is, is a gap `function-value` and not `not-in-graph`.
8. An attribute on an item in the code that is no attribute of rustc is a gap. The text saw those on statements only.

Inside of calls that are expanded, no function has lost a kind of gap but by rules 1 to 4.

## Other ways, and why not

- **Read the text of macro calls too** in `source.rs`: a second expansion with its own names. That is the doubt this step removes.
- **Wait for the types and build only step 2.** Less code is written once and thrown away (about 600 lines of rules). But then two changes come at once, and a gap that vanishes has two possible causes.
- **MIR of rustc.** It exists only after the child is compiled, which is what the check comes before.

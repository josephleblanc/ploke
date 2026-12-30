# Review of the merged parts

2026-12-30, lane `seams` of [MERGE.md](MERGE.md): do the parts that were merged into `wren/merged` work together?

## Code that stable rustc refuses

`wren/merged` accepted three kinds of code that nomon's version answered with an error or a gap. 42 small sources (62 runs
with the editions) went through rustc 1.101.0 stable, nomon's version (`796c51eca`) and the merged one. "Error" means the
package is refused, "gap" that the call is stored with its reason and makes nothing.

**3. `~const`**

| Source | rustc stable | nomon | merged |
|---|---|---|---|
| `fn f<T: ~const Tr>`, 2015, 2018, 2021 | error | error | accepted |
| in `where`, in `trait Sub: ~const Tr`, in `type Out: ~const Tr`, `const fn`, with `#![feature]`; all three editions | error | error | accepted |
| `impl ~const Tr`, `&dyn ~const Tr`, 2018 and 2021 | error | error | error |
| the same two, **2015** | error | error | **accepted** (our own editions disagree) |
| under `#[cfg(any())]` | error | error | accepted |
| inside a macro argument that is dropped | ok | ok | ok |

So stable rustc takes no `~const` that reaches an item. Accepting it only helps nightly code.

**4. Edition 2015, read by `syn` 2**

| Source | rustc stable | nomon | merged |
|---|---|---|---|
| `-> impl Send + use<'a>`, also beside `Box<Tr>` | ok | error | ok |
| `unsafe extern "C" { safe fn f(); }` | ok | error | ok (another change, not the `syn` 2 one) |
| `use<'a>` and `async fn g()` in one file | error | error | **accepted** |
| `use<'a>` and `async move { }` | error | error | **accepted** |
| `use<'a>` and `if let .. && ..` | error | error | **accepted** |
| `use<'a>` and `fn g(u8);`, or `mod async` | ok | error | error (still refused, wrongly) |
| `trait dyn {}` | ok | ok | ok |
| `async fn`, `async { }`, `async \|\| 1`, `if let .. && ..` alone | error | accepted | accepted (same in both) |
| `use<'a>` and `Box<dyn>` as a type; `gen { yield }` | error | error | error |

What the change adds is `use<..>` in 2015, which is valid. The wrong acceptances are ones that both versions already had for
files without `use<..>`.

**5. Unstable macros**

| Source | rustc stable | nomon | merged |
|---|---|---|---|
| `${count($i)}`, `${index()}`, `${len()}`, `${ignore($i)}`, `${concat(get_, $i)}` | error | gap | expanded |
| `$$` for an inner macro | error | gap | expanded |
| `$g:guard` | error | gap | expanded |
| a rule `attr() ..` or `derive() ..` beside `() => ..` | error | gap | expanded by the other rule |
| `${count}` only in a rule that is not used | error | gap | expanded |
| `$$` alone as output | error | gap | gap |
| `${count}`, never called, or the call under `#[cfg(any())]` | error | accepted | accepted |

### What was done

The line: what stable rustc refuses goes back to what nomon's version did, and what it accepts stays. Each change is one
commit, so that each can be taken back alone.

| | Now | Commit | Affected in the registry (938 packages) |
|---|---|---|---:|
| 3 | An error in every edition: "`~const` is unstable: `~ const Tr` (file: ../lib.rs:3)". In what a macro makes, a gap | `cbe14efdf` | 0 packages |
| 4 | Stays | | |
| 5 | A gap: "`${count($i)}` in a definition is unstable". The switch is `TOOLCHAIN` in `parser/expand/scope.rs` | `191a51062` | 0 of 6,168 definitions |
| | `c"x"` in 2015 is an error with file and line, no longer a panic | see F143 | |
| | A macro whose matcher rustc refuses, such as `$a:expr + ..`, is a gap | `9b4dfc5b3` | 0 of 6,168 definitions |

- With this, all 42 sources give what nomon's version gave, but for the valid ones of point 4. `impl ~const` and `&dyn ~const` in
  2018 and later are refused by `syn` itself, which says "`~const` is not allowed here".
- The code that stores `~const` stays, with its columns, which hold `false` for now.
- The rules for unstable macros stay too. The tests against rustc read the definitions as the nightly one.
- Macros of `std` and `core` do not change: ploke never reads their source, so a call of one was and is the gap "other package".
- In the registry `~const` is only in comments and one message of `syn`. ploke's own code has both only in tests.

## Can each part be built on?

By reading the code, and by tests that use several parts at once (`parts_together.rs` in `ploke-db` and `ploke-tui`): a
workspace with macros, derives, `include!` and a build script in one member and their users in others, edited several times,
saved and loaded. After each edit its rows, words and vectors equal those of a new index.

| Part | | What to know |
|---|---|---|
| macros, types, items, app checks, values, truth, derives, related, deps, buildrs, tools, links | yes | |
| traits | yes | `T::Out`, where the trait is in another package, has no link, only a cause: 148 times in ploke |
| typecalls | yes | |
| cache | yes | |
| pace | yes | By reading, and all suites. Rows are laid out once and sorted; two rows with one key are still an error before anything is written |
| save | yes | |
| strict | yes | Each point is an error with a test. Two tests that expect an update beside an unloaded member are ignored until the owner decides (F124) |
| onefile, first part | yes | One gap to the macros was left and is closed: parameters without a name in a trait that a macro or `include!` makes |
| vectors | yes | Each search compares with every vector, so no item is lost. The time grows with the number of items: 125 ms for ploke with 384 numbers, 242 ms with 1,536. The index is still made and held, though no search reads it: a question to the owner |

## The join of `reach`, `derives`, `attrs` and `tools`

Done in two steps, `dc8c8cab8` and `5d531013a`, so that databases have to be made again only once for each.

| What two lanes did in two ways | Now |
|---|---|
| The item of a derive (`derives_on`) and of an attribute macro (`attribute_on`) | One column `macro_call.on_id`; `place` says which of the two it is |
| What is not expanded in a module: a list of all, or only calls that can hide an item | The list has what can hide an item. Derives, attribute macros and calls in types are counted |
| The same in the answers for a made item, for a macro and for a search | They said nothing of the rest. Now they give the number too |

One thing had become looser and is back: an attribute of rustc whose effect ploke does not know (`#[coverage]`, `#[cfg_accessible]`,
`#[test]` ..) is a gap on what has no node of its own. Details and the open point are in section 6 of [merge-attrs.md](merge-attrs.md).

Measured after it: 73 of 78 facts right ([merge-truth.md](merge-truth.md)), and 323 of 327 app checks ([merge-app.md](merge-app.md)).

Open, none of it new:

- `#[cfg_accessible(..)]` on an item that is in the graph: rustc can drop the item, and ploke says nothing. Nightly Rust only.
- An unknown attribute after or inside an attribute macro, or beside a derive that cannot be read, is not told.
- An example or test can switch on more features of a dependency than a normal build. A macro behind such a feature is a gap there
  (`smithay-clipboard`).

## What to change first

1. **Store why a name has no link.** Today the causes inside a package are counted and thrown away. A table
   `link_gap { source_id => kind, cause, detail }` for the causes that tell something needs about 1,340 rows for ploke, less than 1% more.
   Storing all would be 67,000.
2. **Places where a fault makes no sound:** indexing after a panic of the parser (F144); a patch in a manifest that cannot be read
   (`patched()`); folders and script files that cannot be read (`declares`, `build_script.rs`); a library that is not on disk keeps the
   name of its package without a sign.
3. **Edits of an included file are not noticed** if the file belongs to a package that is not loaded.

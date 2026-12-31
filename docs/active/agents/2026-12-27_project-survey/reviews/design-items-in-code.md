# Review: items written inside of functions (`design-items-in-code.md`)

2026-12-31. Read: the page, the code on `wren/m-all` (`0385e37db`), the sources in section 5. My programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/names/`; rustc 1.101.0 ran them. **ploke was not run**: what it does is read in the code.

## 1. In short

Sound in the main: impls in bodies count for the whole crate, step 1 makes doubts and never answers, and nodes (A) are the right end.
Three rules are too narrow, and they matter in step 3, which takes away the safe fallback "the inner code counts for the outer function". **Rule 5 must change before step 3 is built**: a function also runs inner code that it does not name. Rule 1 does not mention imports, and rule 3 forgets other packages.

## 2. Findings, worst first

### 1. Rule 5: an inner item runs without being named. Kind 1, once step 3 is built

"The outer function runs an inner one only if it names it. Certain if the inner one has a node."
```rust
fn go() {
    struct G;
    impl Drop for G { fn drop(&mut self) { door() } }
    let _g = G;                                        // nobody names `drop`
}
fn start() { go() }
```
- **rustc ran it: door.** The same with
  - an operator: `impl Add for G`, then `G + G;`
  - a value that goes out: `fn go() -> Box<dyn T>`, then `go().r()` in another function
  - `fn go() -> impl Display`, then `go().to_string()`.
- Today this is safe: the inner code counts for `go`. In step 3 the node gets its own row, and `go` keeps only what it "names". Then the door is lost, unless drops, operators and `dyn` calls lead to the new node.
- **How sure:** rustc ran it. That ploke would lose it is an argument from the rule; step 3 does not exist yet.
- **Rule in general form:** *an item in a body is run like any other item: by name, method, operator, drop, or through `dyn` and generics. The code of an inner item stops counting for the outer function only when each of these ways is either answered or a doubt.*
- So step 3 has a condition that the page does not name: calls that nobody writes (list of gaps, R2). A simple order: move plain `fn` items first, which can only be named. Leave impls with the outer function until R2 is done.
- One point more for plain functions: `let f = inner;` names it and does not call it. To name must count as "can run", as the word "names" suggests.

### 2. Rule 3: "no other impl for this type" needs more than this package. Kind 1, if used as written

- "Certain if all code of the package is read, bodies and array lengths too." By the orphan rule, an impl for a type of ours can stand in a package that *uses* us, if the trait or an argument of it is theirs.
```rust
// library: pub struct L;  pub trait G<T> { fn go(&self, _: T); }  impl G<u8> for L { .. }
//          pub fn run<T>(l: &dyn G<T>, t: T) { l.go(t) }
// program:
struct M;
fn never() { impl orph::G<M> for orph::L { fn go(&self, _: M) { door() } } }
fn main() { orph::run(&orph::L, M) }
```
- **rustc ran it: door.** The impl is in a body of the program, for a type and a trait of the library.
- ploke's code has this for calls through a trait: for a library, "someone above may have one" is a doubt (`has_users`, `Unlisted::Above` in `impls/methods.rs`). So I see no wrong "clear" today; the rule on the page is what is wrong.
- **Rule in general form:** *"no other impl" is certain if every package that may write one by the orphan rule, and is in the build, is read in full. For an inherent impl that is the package of the type. For a trait impl it is also every user.*
- Rule 2 needs the same words: an impl in a body counts for all who use the crate, and not only "for the whole crate". rustc ran it with two crates: `L::go()` in the program runs the method hidden in a function of the library.

### 3. Rule 1 leaves out imports, and its condition is too weak. Kind 1, if used as written

- "A name in a block is the item of the innermost block that has it. Certain if all macro calls of the blocks between are expanded."
```rust
mod m { pub fn run() { crate::door() } }
fn start() { fn run() {}  { use m::*;  run() } }
```
- The inner block has no *item* `run`, so by the words the harmless one of the outer block is meant. rustc takes the glob of the inner block. **rustc ran it: door.** The code does it right: `in_ribs` asks items, named imports and globs of one block before it goes outwards.
- Local variables stand between the blocks too: `let run = door; { run() }` with a `fn run() {}` in the outer block runs the variable (rustc ran it).
- What is missing in "certain if": a glob of a block between that leads to something unread, and an item under `cfg(test)` (review of `design-names.md`, finding 1; a `#[cfg(test)] fn run() {}` in a body is taken in a normal build).
- **Rule in general form:** *names in a body follow the rule of `design-names.md` for scopes; a block is a scope with items, named imports and globs. Certain if no nearer scope is open.* Better one rule in one page than a second, shorter one here.

### 4. The judge compares parents, and the parents differ. Kind 4

- "A function is a parent and a block is not" is true. But closures, inline consts and array lengths are parents in rustc as well. From `type_name`: `go::Lamp` in a block, `go::{{closure}}::Lamp` in a closure.
- By the page a `Lamp` in a closure is `go::Lamp#1`. rustc has no number there. "Compare by parent, kind, name and count" then reports a difference that is none, for each item in a closure.
- IDs need no change: they only have to be different, and they are. **Rule for the judge:** *leave out what has no name (closures, consts without a name) on rustc's side before comparing, then compare the count for each name.*

### 5. Impls are not the only thing that leaves a body. Kind 3

- `#[macro_export] macro_rules! mk` inside of a function that nobody calls is `crate::mk!` for all (rustc ran it: door). The lint `non_local_definitions` names both, impls and such macros.
- ploke handles it (`parser/expand/names_only.rs`). The page has no rule for it. It belongs beside rule 2, so that step 3 does not treat such a macro as private to its function.

### Checked and sound

- An impl in the number of a variant or in an array length of a signature counts for the crate (rustc ran both: door). `add_texts` in `in_code.rs` covers array lengths, const arguments, defaults of parameters and numbers of variants.
- Rule 6 (generics of the outer function do not hold inside) and rule 7 are as in rustc.
- Renumbering after an edit: the page's table is right. Protected places are whole files, so a moved number protects nothing less.
- `non_local_definitions` is on by default: `rustc -W help` says `warn`.
- rust-analyzer: `for_each_crate_and_block` walks only the blocks around the one who asks, then the crate. As the page says.

## 3. Contradictions

| Here | There |
|---|---|
| Rule 5: "only if it names it" | `2026-12-30_protection-gaps.md`, R2: drops, operators, `Deref` and the like are calls that nobody writes |
| Rule 1: innermost block that has the *item* | `design-names.md`, section 4: "items **and imports** of the block; then outwards", and local variables before |
| Rule 3: "all code of the package" | Rule 2 and its table: a hidden impl can also come "from a dependency" |
| Rule 2, certain "always" | `design-what-counts.md`, section 4: not if the file is switched off. "Always" needs "in the build that has the body" |

## 4. Departures from rustc

| What rustc does | What ploke does | Chosen or happened, why | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Items in bodies are items as all others (`build_reduced_graph.rs`, `hir_free_items`) | A part of the code of the outer function; only those directly in a const or static are nodes | Chosen: step 3 waits for types | Less work now, no new rows | An inner function that nobody calls makes the outer one "forbidden" | **keep** until step 3 |
| Runs inner code by any way (`Drop`, operators, `dyn`) | Planned: only if named (rule 5) | Happened: only functions were thought of | A simple rule | Finding 1 | **change** |
| Impls from every body count | Each is a doubt for its trait, its type or its names | Chosen, step 1 | Closed a wrong "clear" at once | `rustix`, `reqwest`, `tokio`: no missing impl is certain | **keep**; ends with step 3 |
| Closures and consts without a name are parents (`def_collector.rs`, `visit_expr`, `visit_anon_const`) | The owner of the body is the parent | Chosen: a new closure changes no ID | IDs are steadier than rustc's | The judge needs a rule (finding 4) | **keep** |
| Numbers equal names in the order in which it meets them (from the page; source not checked) | Written before made, direct before deeper | Chosen: no old ID changes | Old IDs stay | Numbers cannot be compared | **keep** |
| All items look the same in search | Macro-made ones have no embedding | Chosen by the owner | 5,000 rows less to embed | None for the check | **keep** |
| Warns of an impl for outside types (`non_local_def.rs`) | Nothing yet | Open: question 29 | - | Such impls cost doubts for a whole package | **unclear**: settled by counting how many packages of the loop's build have one. The page has 14 in ploke, all for types of the same body |

## 5. Sources

| Source | Read |
|---|---|
| Reference, `names/scopes`, `names/name-resolution` | in full |
| Reference, `statements` | only these parts: its first lines were cut off in my output |
| Reference, `items/implementations` | only these parts: impls of a type, coherence, orphan rule |
| `rustc_resolve/src/build_reduced_graph.rs`, `ident.rs` | in full |
| `rustc_resolve/src/late.rs` (`resolve_block`), `def_collector.rs` (what gets a definition) | only these parts |
| `rustc_hir_analysis/src/coherence/inherent_impls.rs` | only the start (`crate_inherent_impls`) |
| `rustc_lint/src/non_local_def.rs` | only the first 140 lines |
| `definitions.rs` (the number of equal names) | could not get it: `rustc_hir` is not in the local copy. Not checked |
| rust-analyzer, `method_resolution.rs` | only `for_each_crate_and_block` and the one beside it |
| ploke: `in_code.rs` (first 330 lines), `bodies/names.rs` (to line 1150), `lower.rs` (`is_active`), `names_only.rs` (exported macros) | only these parts |
| Our pages: `design-names`, `design-what-counts`, `design-clear` | in full |
| Our pages: `design-gate`, `2026-12-30_protection-gaps` | only these parts |

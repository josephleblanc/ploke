# Macro expansion: the design that is built

2026-12-29, for task 4. By a sub-agent that did not see [my first design](design-macro-expansion.md), taken in its place. That one keeps the owner's agreements ("Higher target"), which hold unchanged.

**Why this one.** Mine left open how positions survive, and expanded in passes, so which macro a name means could depend on the pass. Here a file's calls are expanded in source order, so the scope at a call is always known. Each token says where it comes from, and the type of an
item's text decides whether it can be edited. Both designs keep the parallel parsing of files and the loop in `parse_package`.

**Checked by me:** the four faults it found in today's code (F133 to F136 in [findings.md](findings.md)). Everything marked [K] or [A] below is not checked, and each step has to do that first.

**For the owner** (nothing waits for it until step 7): in `pin_project! { struct X { #[pin] a: A } }` the macro restates the struct without `#[pin]`. The design calls such a struct made, so only the whole call can be edited, not the struct alone. That is the strict choice.

---


2026-12-29. Read only: nothing was built or run. Code read at `3026221b6` in `/home/dev/ploke/target/measure/tree`.
Paths are relative to `crates/ingest/syn_parser/src` unless they start with `crates/`. **[V]** = read in the code or on disk,
**[K]** = knowledge of rustc, Cargo or rust-analyzer that I did not check here (no compiler source on this disk), **[A]** = assumption or estimate.

**What I saw of the existing solution.** Not `design-macro-expansion.md`, not the branch. But `compilation-model.md`, which I was told to read,
describes the experiment (a loop over files, re-parsing on each pass, no hygiene, percentages found), and `decisions.md`, which I opened beside it,
has a suggestion with "treat each result as a small file". So the idea "loop until nothing new, a result is like a file" is not independently mine.
The file that stays open, the text-with-a-table, the rule for editable text, and the storage are.

## The design in seven ideas

1. **A file is parsed alone, then stays open until its calls are expanded.** Expansion sits in `parse_package`, between parsing and merging.
2. **An expansion is a text with a table**: real Rust text, plus for each token where it came from. It is plain data, so any thread can work on it, and `syn` parses the text like a small file.
3. **Within a file, calls are expanded in source order.** Then the macros in scope at a call are known, not guessed, and numbers of repeated impls do not depend on how threads ran.
4. **`Written` or `Made` is the type of an item's text.** Only `Written` can become an edit. A made item has no span to misuse.
5. **A made item gets the ID it would have if its text stood in place of the call.** No ID of a written item changes.
6. **Everything that makes items is a definition reached by one name lookup**: `macro_rules!`, built-in derives, modelled derives, `thread_local!`. A procedural macro is found too, and is then a named gap.
7. **A dependency goes through the same loop**, asked for its macros and not for its nodes.

## 1. Where expansion happens

**rustc [K]:** expansion, `cfg`, loading of `mod` files and name resolution run in one loop, on one thread. A call is resolved, expanded, and its result is added to the
names at once. A call whose name is not decided yet goes back in the queue. The loop is needed because an expansion can make names, `mod` lines and macros.
**rust-analyzer [K]:** the same fixed point for each crate, over a summary of each file ("item tree"). An expansion is a virtual file with a map of spans. Bodies are expanded only when asked. All of it is
memoised, which is what costs its memory.
**What fits ploke:** the loop, since the reason for it is Rust itself. The virtual file. Not the single thread, not the memo tables.

**Here:** `parse_package` (`parser/visitor/mod.rs:1313`) is already such a loop [V]: parse a round in parallel, collect the files that `mod` lines name, repeat. Expansion adds a second reason for another round.

```rust
/// A parsed file whose calls are not all expanded. Plain data, may move between threads.
struct OpenFile {
    text: Arc<str>,          // kept only while open, and only if there are calls or definitions
    state: VisitorState,     // the graph so far, and the counters for repeated impls
    entries: Vec<Entry>,     // in source order
    next: usize,             // the first entry that is not done
}
enum Entry {
    Define(MacroNodeId, Range<u32>, Builds),
    Call(Call),              // path, argument, `Site`
    Mod { id: ModuleNodeId, macro_use: bool, body: ModBody },
    Use(MacroImport),
}
/// What the visitor must know to go on at a call: module path, scopes, `cfg`s, owner.
struct Site { module_path: Vec<String>, scopes: Vec<PrimaryNodeId>, cfgs: Vec<String>, owner: MacroCallOwner }
/// Why a file stopped.
enum Stop { End, Module(FileId), Name(PendingName), Package(PackageKey) }
```

1. Parse all files in parallel, as today. The visitor makes the nodes of written items and the entries. The syntax tree is dropped. A file without entries is closed.
2. One thread walks from each target root along the `mod` lines and gives each file the macros in scope at its `mod` line.
3. In parallel, each file with a known start goes on from `next`: expand, parse the text, visit it with the state of the site, handle calls in the result depth first. It stops at `Stop`.
4. Repeat 2 and 3 while any file moves. Then what still waits for a name becomes a gap, in order, and the file goes on.
5. Derives last, all in parallel: they define no macros, so nothing waits for them.
6. Close: each file is a `ParsedCodeGraph`, as today. Merging, `ModuleFiles::find`, linking and the check for shared IDs do not change. A made `mod name;` is an ordinary declaration with a `Contains` from its owner, which is what `ModuleFiles` follows [V, `resolve/module_files.rs:75-90,130`].

Files that no walk reaches are never expanded. They are pruned later as today, and give no false errors.

**Alternatives that lose**

| | Why it is attractive | Why it loses |
|---|---|---|
| A. Expand inside the worker while the file is visited | One pass | The macros in scope come from the parent file, up to its `mod` line. tokio's `lib.rs` has `#[macro_use] mod macros;` for all other files. The worker cannot know them without reading other files |
| B. After merging, on the finished graph with `ModuleTree` | The name resolver of `resolve/` exists | Merging, tree and pruning run before the `mod` lines are known, so all three run again for each round. `Self`, scopes and counters have to be rebuilt from the graph. It does work to throw it away |
| C. Expand to source text for the whole crate, then parse that (`cargo expand`) | The parser would not change | Every file is parsed twice, every span of every item has to be mapped back, and the IDs of written impls shift, since made ones come between them |
| D. Keep the calls and expand when asked (rust-analyzer) | Cheapest at rest | A rule drawn on the graph and a scan over it need the items to be there. Good for bodies, see step 12 |

## 2. Scope: from a name to one definition

Two lookups, as in rustc [K]:

**Textual scope** is an immutable list, shared by `Arc`. A definition puts one entry in front. `mod name { }` and `mod name;` start with the list at that point. After the module the list is the old one, or with `#[macro_use]` the one at the module's end.
Because of idea 3 the list is always complete at the call being expanded. No "undetermined" state, no speculation. The price: a parent waits for a `#[macro_use]` child, and a child waits until its `mod` line is passed.

**Path scope** is needed for `a::m!`, for `use`, and when the textual list has no such name. A small table for each module, macro namespace only: `#[macro_export]` at the crate root, `use` with names, renames and globs, `extern crate`.
Order for a single name: textual list, the module, names from `#[macro_use] extern crate` (edition 2015 style, allowed in all), the standard prelude, built-ins [K].
`use m;` or `pub(crate) use m;` of a plain `macro_rules!` keeps the textual list of the `use` line, so it finds the definition that stands there.

An answer from path scope can change if a later expansion adds a `use`. So after the loop every path answer is looked up once more. A different answer is the gap `ChangedMeaning`. rustc reports the same case as an ambiguity [K]. Nothing is redone.

```rust
enum Definition {
    Rules(Arc<Rules>),                             // key: PackageKey + MacroNodeId
    BuiltIn(BuiltIn),                              // Debug, Clone, cfg_select, thread_local, include, ..
    Procedural { package: PackageKey, name: String, kind: ProcMacroKind },
}
fn resolve(&self, name: &MacroPath, at: &Position) -> Result<Definition, Gap>;   // or `Wait` inside the loop
```

- **`$crate`** is a token with the package in it (section 3). It survives through any number of nested calls, so `$crate::__inner!` is looked up in the crate that defined the macro.
- **Editions.** Two different ones: the *definition's* edition decides what `$e:expr` and `$p:pat` accept and which words are keywords in its own tokens. The *calling package's* edition decides the parser of the result (`syn1` for 2015 [V, `visitor/mod.rs:838`]). In rustc each token carries its edition [K]; here only the definition does. A 2015 macro that makes `Box<Trait>` in a 2021 crate would fail to parse: a named gap.
- **Macros that define macros:** the made text is visited like any other, so it yields `Entry::Define`. Nested `$` in a transcriber is copied when no such variable is bound [K].
- **`#[cfg(test)]` is always kept** (ADR-021), so a name can have a test and a normal definition at once. Each definition and call has `Builds { normal, test }`. A call that exists in a normal build sees only definitions of a normal build. Only a call that exists in tests alone sees the others. Without this, `#[cfg(test)] macro_rules! m` would win over the real one.
- **One file in two targets:** the graph has one set of nodes for it [V, `module_files.rs`, "the first path counts"]. The first mount decides. If a second one leads to another definition, that is a gap `SharedFile` that names both. *(Replaced on 2026-12-30: each `mod` line has its own nodes, [design](design-shared-files.md).)*

## 3. Positions

### The text with a table

```rust
/// A piece of Rust text with one entry for each token. What a call takes and what it makes.
pub struct Tokens { text: String, table: Vec<Token> }     // 16 bytes for each token
struct Token {
    at: u32,            // place in `text`
    len_or_end: u32,    // length, or for an opening bracket the index of its closing one
    origin: Origin,     // u32
    kind: TokenKind,    // ident, lifetime, literal, punctuation (+ joint), open, close, `$crate`
    package: u16,       // for `$crate`
}
enum Origin { Written(u32 /* byte in the file that has the outermost call */), Made }
```

- **One file is enough.** Arguments of a call come from the file of the outermost call, however deep the nesting. Tokens from a definition are `Made`, also if it is in the same file. To say *where* a made item comes from, the call and the definition are enough.
- **No `proc_macro2::Span` crosses a step.** They are numbers into a map of the current thread [V, `proc-macro2-1.0.106/src/fallback.rs`, `SOURCE_MAP`]. A worker lexes a text, copies kinds and byte offsets into `Tokens`, and is done with the spans.
- **Transcribing writes text and table together.** The text goes to `syn`. The spans that `syn` reports are offsets in this text, and a binary search in the table leads to the origin.
- **No invisible groups.** An `$e:expr` that is an operator expression is written with parentheses, and the bracket tokens carry a flag "one expression". So the text means what the macro means, can be shown to a person, and a nested macro still sees one opaque fragment. A type gets them only if it has a `+` at the top (`dyn A + B`), since the graph has a type of its own for parentheses (`ParenType`).
- **A result that begins with calls is not turned into items first.** `cfg_if!`, `bitflags!` and `pin_project!` pass the rest on to themselves. A leading `path ! { .. }` is taken off the table directly. No other item starts that way, so `syn` sees each piece of text once.

ploke-mbe today keeps names and literals as `String` without positions and joins no punctuation [V, `crates/ingest/ploke-mbe/src/ir.rs`, `parse.rs`], and no crate uses it [V]. Its types are replaced, its place in the workspace stays. It knows tokens and rules, not files.

### The type that prevents a wrong edit

> **As built (2026-12-29):** the type is called `ItemSpan`, the field is still `span`, and there is no `EditTarget`. `EmbeddingData` goes on meaning "the text of this item is in a file"; a row without a span cannot become one, and the error (`DbError::MadeByMacro`) says why. That is the same protection with one type less, and `ploke-eval` did not have to change. Made items get a type of their own in step 7.

```rust
/// Bytes of a file that are the text of one item. No public constructor.
pub struct SourceSpan { start: u32, end: u32 }
pub enum ItemText {
    Written(SourceSpan),
    Made { call: MacroCallId, start: u32, end: u32 },     // in the text of the expansion
}
```

Every node has `text: ItemText` in place of `span: (usize, usize)`. The compiler then lists every use: about 50 places in the visitors and 43 files in all [V, by grep]. One function, `VisitorState::text_of(attributes, tokens)`, makes the value. For a plain file it is always `Written`.
`WriteSnippetData` (now `start_byte`, `end_byte` as plain numbers [V, `crates/ploke-core/src/io_types.rs:176`]) is made from an `EditTarget`, and that only from a `Written` row.

### When is an item in a call `Written`?

Take the item's tokens, without leading attributes that the macro put in front. It is `Written` if

1. they are equal, one for one, to the tokens of **one unbroken piece of the call**;
2. every token that has an origin has exactly that place in the piece, and the name is one of them;
3. no other active item uses the piece.

- `cfg_rt! { pub fn spawn() {} }`: `$item` is an unbroken piece, `#[cfg(..)]` is in front. `Written`, and the made attribute is still among the node's attributes and `cfg`s.
- `$(#[$a:meta])* $vis struct $name { .. }`: the word `struct` and the brackets come from the definition, but they are the same words in the same places. `Written`.
- syn's `ast_struct! { pub struct X #full { .. } }` drops `#full` [V]; pin-project-lite drops `#[pin]` [K]. The item is not a piece of the call. `Made`.
- **Partly written:** each node decides for itself. `impl Handle { $($body)* }`: the impl is `Made`, its methods are `Written`. For a written impl with a call inside, the impl is `Written` and the made methods are `Made`.
- `$item` twice under two active conditions: both `Made`, since one edit would change two items.

A `Made` item is not a dead end: the refusal says where the call is and which macro it is. The call is a node with a text of its own, `Written` if it stands in a file, and can be edited as a whole.

## 4. What is stored

| | |
|---|---|
| item tables | `span: [Int; 2]?`: null if made. Readers that forget get an error, not a wrong place: `snippet_context_nodes` already requires a list [V, `crates/ploke-db/src/database.rs:69-73`] |
| `macro_call` | `id =>` path as written, kind (item, derive, attribute), `module_id`, `owner_id`, `outer_call?`, `span?`, `macro_id?`, `macro_package?`, `macro_path`, `cfgs`, `tracking_hash`, `made_text?` |
| `item_of_call` | `item_id => call_id, start?, end?`. A row for *every* item that came through a call, written ones too. This is the grouping |
| `macro_gap` | `call_id => cause, detail`. A call has either items (or is known to make none) or a row here |

- **Shown:** a written item from its file, as now. A made one from `made_text`, with "made by `primitive_impl!` at `src/x.rs:40`". `made_text` is stored only if some item in it is `Made`, so tokio's wrappers cost no text.
  `EmbeddingData` gets the same two cases, so that keyword search and embeddings read made items without touching a file.
- **Protection:** "nothing may edit this function" has to mean, for a made function, *its call and its macro's definition*. `item_of_call` and `macro_id` give both. Without the link to the definition the rule has a hole: changing a macro changes functions far away.
- **Rescan:** the crate is parsed again and rows are compared [V, `ploke-transform/src/transform/replace_crate.rs:1-7`], so made items need nothing special there.
  **But one thing breaks today:** outdated embeddings are found by "removed items and every item in a changed file" [V, `crates/ploke-db/src/store_crate.rs:80-88`]. If a macro in `a.rs` changes, made items in `b.rs` change and `b.rs` does not. They would keep old embeddings without a word. It has to be decided by the item's `tracking_hash`. That comes before any made item is stored.
- **`InputsHash`** covers the package's files and manifests [V, `discovery/mod.rs:239-250`]. It must also cover what was read of dependencies: name and version for the registry, the files for path dependencies.

## 5. Node IDs

An ID is made from namespace, file, module path, parent, kind, name and `cfg`s [V, `crates/ploke-core/src/lib.rs:214`]. A made item is visited with the `Site` of its call, so all of these are what they would be if the text stood there. The call is not part of the ID.

- **Same item written plainly or in a wrapper:** same ID if the `cfg`s are the same.
- **Two calls, same name, different `cfg`s:** the `cfg`s of the call and those the macro adds are in the scope of the visitor, so they are in the ID. Only for `cfg(test)` can both be active.
- **Two calls, same name, same `cfg`s:** rustc rejects that crate. Here `check_unique` names both items [V, `parser/graph/unique.rs:44`].
- **Impls, `const _`, repeated `use` and `macro_rules!`** get a number after the first [V, `visitor/state.rs:66-84`]. The counters live in `VisitorState`, which stays with the open file. Written items are counted first, in the first pass, so **none of their IDs change**. Made ones follow in the order of the calls. rustc counts in order of expansion too [K]; only the "written first" is ours, and the reason is stable IDs.
  An inserted call changes numbers only of later made impls with the same header, `cfg`s and scope.
- **Calls** get an ID by the same rule with a new `ItemKind::MacroCall` at the end of the enum (the discriminant is hashed). A nested call has the outer call as parent. A new kind of node, not a change to existing ones.

**A conflict I cannot solve here:** the namespace of a crate is made from its name only, `_version` is ignored on purpose [V, `discovery/single_crate.rs:733-736`]. Two locked versions of one package (ploke's own lock file has `bitflags` 1.3.2 and 2.11.1, `syn` 1.0.109 and 2.0.100) would share all IDs once dependencies are stored. For macros it does not matter: the key is `PackageKey { name, version, source }`. For task 5 the owner has to decide.

## 6. Macros of dependencies

```rust
pub struct PackageKey { name: String, version: Version, source: Source }   // Registry, Git(rev), Path
/// What a package offers to others by name. Grown by later work into the full package.
pub struct PackageMacros { key: PackageKey, edition: Edition, names: MacroNames, rules: HashMap<MacroNodeId, Arc<Rules>> }
/// Shared by all packages of one run, and kept by the app between runs.
pub struct Packages { cargo_home: PathBuf, known: RwLock<HashMap<PackageKey, Arc<PackageMacros>>> }
```

**Finding.** Name in the source → entry of the manifest → package and version in the nearest `Cargo.lock` upward → folder.
Registry: `$CARGO_HOME/registry/src/*/name-version`. Git: the checkout with that revision. Path: as given. Without a lock file, or if the locked version is not on disk (common for a published package looked at alone), the highest version on disk that the manifest accepts; the row says which version was read and that it was not the locked one.
Missing today [V]: `DependencySpec` has no `package = "…"` (renames are lost, `single_crate.rs:84-116`), and only `dependencies` and `dev-dependencies` are looked at (`parsed_graph.rs:226`), not those of a `target.'cfg'`. Accepting a version needs a comparison of `^`, `~`, `=`; `semver` is not a direct dependency of any crate under `crates/` [V], so it is a small type of our own, or the owner allows a package that is in the lock file anyway.

**Reading.** The same loop with `Want::Macros` in place of `Want::Graph`: entries are made, nodes are not. Task 5 changes the argument, not the code. It is lazy in two ways: a package is read when a name leads to it, and a file only if it can matter (its text has `macro_rules` or `macro_export`, or a path goes through its module). `windows` alone takes 2.2 GB to parse in full (RUN.md), so this is needed.
Calls inside the dependency are expanded only if the name is not found without them. tokio needs it: `select!` is in a file named inside `cfg_macros! { .. }`.

**Features of the dependency.** `bitflags` has two definitions of `__impl_external_bitflags_serde`, under `feature = "serde"` and under `not(..)` [V, `bitflags-2.11.1/src/external.rs:130,167`]. So:
one candidate → it is that one, since the caller compiles; more than one → the features that the package under study asks for, followed through the manifests in the lock file. This is computed only when needed. If it still leaves two, the gap `Ambiguous` names both.
`#[cfg]` in what a macro *makes* is checked against the calling package, as in rustc [K].

**Not on disk:** the gap `SourceNotOnDisk(PackageKey)`, with "`cargo fetch` provides it". ploke does not download. **std** is on disk only with the component `rust-src`. Of its macros, `thread_local!` is the one that makes items, and it leads to `pub macro` items (macros 2.0) chosen by std's own platform `cfg`s [V, `library/std/src/thread/local.rs:151,356`, `sys/thread_local/*.rs`]. So it is a rule in ploke: one `const NAME: LocalKey<T>` for each `static`, which is how rustc lists it for tokio [V, `tests/rustc_items/tokio-1.52.3.txt:24`].

**Cache.** Registry packages never change, so `Packages` stays in memory in the app and the next scan reads nothing. No file format now: task 5 stores packages in the database, and a second format would be thrown away.

## 7. Derives

A derive is a call whose argument is the item. Its definition returns `Tokens`, all `Made`, which go the same way as any expansion. Methods get no body (`body: None`): ploke knows which method there is, not what it says. The visitor reads derives after `cfg_attr` was added, as rustc does.

**Built-in** (`Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default`): the header has the item's parameters without defaults, a bound `T: Trait` for each type parameter, the item's `where`, and a bound for field types that start with a parameter, such as `T::Item` [K]. Methods by a fixed list.
The reference lists contain `TrivialClone` for types that derive `Clone` [V, `rayon-core-1.13.0.txt:129`]. That is an internal trait of one compiler version. I would list it in the comparison as a named difference, not make it.

**Is it the real one?** Not by its last word. `Serialize` goes through the lookup of section 2: `use serde::Serialize` → package `serde` → `pub use serde_derive::{Deserialize, Serialize}` [V, `serde-1.0.228/src/lib.rs:279`] → package `serde_derive`, a derive by `#[proc_macro_derive(Serialize)]`.
The rule is chosen by *that* pair: `("serde_derive", "Serialize")`, `("serde_derive", "Deserialize")`, `("thiserror-impl", "Error")`. `rkyv::Serialize` or a crate's own `Debug` derive ends elsewhere and is a gap `ProceduralMacro { package, name }`. thiserror's `pub use thiserror_impl::*` [V] works by the same lookup.
Now ploke stores the *function's* name for a procedural macro [V, `code_visitor.rs:877-930`]; the entry for a derive needs the name in the attribute.

**Attributes** are read into a closed enum for each package. One that is not in it gives the gap `DeriveAttribute`, not a guess. From serde_derive's own list [V, `internals/attr.rs`]:

| Attribute | Effect on what is made |
|---|---|
| `remote = "X"` | no trait impl, but `impl Def { fn serialize }` [V, `ser.rs:29-36`] |
| `bound` on type, variant or field | replaces the bounds that are worked out |
| `skip*`, `with`, `serialize_with`, `deserialize_with`, `PhantomData` | the field adds no bound [V for the filter and `PhantomData`, `bound.rs:92-140`] |
| `default`, `borrow`, `from`, `try_from`, `into` | other bounds or lifetimes |
| `rename*`, `tag`, `content`, `untagged`, `transparent`, `alias`, `flatten`, `crate`, `expecting`, … | same impl; listed so that they are known |

thiserror: `impl Error`, `impl Display` if there is `#[error]`, one `impl From<F>` for each `#[from]`.
**A departure:** serde writes its impl inside `const _: () = { .. }`. I place it in the module of the type: the block has nothing else, and an impl belongs to its type and trait wherever it stands. The comparison has to know this.
**Attribute macros** (`#[tokio::main]`, `#[async_trait]`) replace the item. The item stays as written, and the call is recorded with its gap. Today this happens only for `extern` blocks [V, `code_visitor.rs:953-962`]; elsewhere it is a quiet gap.

### When the rules for a macro count (built 2027-01-01)

`KnownMacro` and `ModelledDerive` say what a macro makes, without running it. That was compared with rustc for one source of the macro. A name and a version alone do not say that it is this source, and a macro that is taken for another one gives a wrong "clear".

**From crates.io.** A version there never changes, so name and version are enough if four things hold (`Packages::is_compared`):

1. The package is a finished download of crates.io, and not a guess.
2. So is each package that it needs, through any number of others, by the lock file. A `[patch]` can put another `syn` below `clap_derive`; the lock file then has no source for it, or the one of a repository. `[replace]` counts the same.
3. No settings of Cargo put a folder in the place of a registry (`[source.x] directory = ".."`), and none say `paths` or `include`.
4. Each feature that the build gives to the package, or to one that it needs, is known to change nothing (`is_same_with` in `ploke-mbe/src/known.rs`). `tests/rustc/features.sh` shows it: rustc expands the same uses with and without them. `deserialize_in_place` of `serde_derive` writes a method more, and `deprecated`, `raw-deprecated` and `unstable-v5` of `clap_derive` change the text, so these are unknown, as is every feature that nobody has tried. What the tests of another member ask for counts too, for all code.

Otherwise the macro can make anything. Until 2027-01-01 the derives of `serde` and `thiserror` were expanded by name and version alone: a folder with `serde_derive 1.0.228` in its manifest was enough (programs `taken_name_*` in `tests/rustc_reach/hidden.txt`, two of six were wrongly clear).

**From the workspace.** `ExpectedData`, `GenerateNodeInfo` and `CozoRow` are code of ploke, which a loop edits, and their version stays 0.1.0. So their rules (`ploke-mbe/src/modelled/own.rs`) are tied to a hash in `ModelledDerive::SOURCES`. It is over

- the path and the text of each file in the folder of the package, but for `target`. A link gives no hash;
- its edition, which can stand in the manifest of the workspace;
- name, version and checksum of each package that it needs, by the lock file. One that is not from crates.io gives no hash, so a macro that needs another package of the workspace has no rules.

After any change there, also of a comment, what the macro makes is open at once, and the test `the_own_macros_have_the_source_that_was_compared` fails and says what to do. Then somebody has to read the change, follow it in the rules, take each new way through the macro in `ploke-mbe/tests/rustc/own.rs`, have rustc expand that (`make.sh`), and write the new hash. Two things are not in the hash, and have to be looked at before a line is added: the package reads nothing outside of its folder and no variable, and it has no features. Those of `syn` and the other packages that it needs count as above.

The rules give all that the macro writes: the second struct (`ExpectedLamp`, `LampInfo`), the impls of the built-in derives for it, and the impls for the item and for `Vec<Item>`. Code in the functions is not read, as for `serde`. `#[derive(Debug, Clone, PartialEq)]` in what a macro writes means what it means beside the item; if that is not the derive of `std`, the macro stays open. An `impl` that the user writes into an attribute is open too, for `serde` and `thiserror` as well (`MacroCall::leaves_out_impl`).

**A function under `instrument`** is for its callers what is written: the macro changes the code in the braces and nothing else (`KnownMacro::keeps_signature`, compared word for word with what rustc has after it). That holds for a function or method only, and only if no other attribute macro stands on it or around it. Its own code stays unknown, as the macro adds calls that depend on who listens to `tracing`.

**What a line leaves open.** A known derive makes impls of traits for its own item. So the item has no other method without a trait, no `Drop`, and its fields are those that are written (`Impls::can_implement`). Whether it has a trait stays open for each trait, not only for those in `traits`: the macro writes a path such as `clap::Parser`, and where it is used that can be `pub use crate::Glow as Parser`. A known attribute adds no item to an impl or trait. `async_trait` writes another signature, so what such a method gives back is open, and which method is called is not.

**In the database** a package is stored with what the macro made then. So an edit of the macro, or of the lock file, makes its users outdated (`Database::crates_with_other_macros`).

The lock file and the features of packages that are no members count for each member (`CrateContext::inputs_hash`), also for who uses nothing of what changed: which part of them matters to whom is not worked out. When one member is stored, `Database::store_member` asks all others whether their inputs are others now, and stores those too. Asking costs nothing that can be measured beside the 5.3 s of an edit in `ploke-db`; reading all 30 members of ploke after a change of the lock file takes 27 to 36 s, once. The process that had indexed the workspace before (3.4 GB) got to 6.0 GB. Until 2027-01-01 they stayed as they were until somebody asked for them, and a feature that another member turned on for a package was not noticed at all.

**Not chosen:** a line by hand without a hash, since it would be wrong after the next edit. Running the macro, which is question 23 of the owner. Reading the code of the macro to see what it can make: what `quote!` gets is known at run time only, and a wrong "cannot make an impl" would be a wrong "clear".

**Open:** the same derives on an item inside a function, which count as a macro that can make anything. ploke does not use them there.

### Where A5, A6 and A7 stand (2027-01-01)

The three boxes are about macros that ploke does not run: what they make (A5), the names that can come from them (A6), and the impls (A7). The rule for all three: what such a macro could make is open, and a known one leaves open only what its line says.

| Box | Done | Left |
|---|---|---|
| A5 | Eight macros are known: `Parser`, `Args`, `Subcommand`, `ValueEnum`, `tokio::main`, `tokio::test`, `async_trait`, `instrument`. Three derives of ploke and those of `serde` and `thiserror` are made. Each counts only for the source and the features that were compared | Procedural macros are not run (question 23 of the owner). The code of a function under an attribute macro is open. So are these derives on an item in a function, and any other version. The lines were compared with `syn` 2.0.119 and not again for the version in the lock file |
| A6 | An item that is not made hides what a glob brings in, in its module only; an import by name stays. The same holds for a lost build script and a guessed version | `#![cfg_attr(x, macro_use)]` inside the file of a module is not seen, and `cfg_attr(x, macro_export)` only in part, if `x` is not known |
| A7 | A macro that is not known can add an impl for each type and trait that it can reach, and then no method, `Drop` or `Deref` of these is certain | Nothing says "this macro makes no impl" but a line by hand. For outside packages the records say `macro?`, as for `read-fonts` and `proptest` |

**Numbers**, for the workspace of ploke after `cargo check --workspace --tests`. Of 24,427 macro calls outside of function bodies, 23,222 are expanded. Of the other 1,205, the eight known macros have 1,201. The last 4 are `thread_local!` (2, read without a record of `std`), `lazy_static!` (1, not found) and `proc_macro_error` (1).

Complete method calls fell from 85.3% to 71.7% when unknown macros began to count, which is what the numbers before had hidden. With the known macros and the own derives they are 91.3% of 249,988. In 220 of the others a macro that can make the name is the first cause.

## 8. Matching, errors and limits

**Matching as rustc does it [K]:** all positions of a rule are followed together, not greedily and without going back. If only a fragment can go on, it is parsed; if two could, that is an error; if a fragment fails to parse, the whole call fails and later rules are not tried. A greedy matcher would take another rule than rustc in some cases, without a word. So the first token test of each fragment ("can this start an expression") has to be rustc's too.

**Fragments** are parsed by `syn` on a stream over the rest of the argument, and the tokens it used are counted. The stream is built once for each call, so a list of 1,000 expressions costs 1,000 steps, not a million.
`tt`, `ident`, `lifetime` and `literal` are read from the table without `syn`. A `tt` takes joined punctuation as one (`=>`, `::`, `..=`), where `proc_macro2` has two or three tokens.

| Case | Treatment |
|---|---|
| `expr` in edition 2024 | also `_` and `const { }`. `expr_2021`: without them |
| `pat` | from 2021 with `\|` at the top; before, and as `pat_param`, without |
| `$x:ident` | any word but `_`, keywords too, raw names allowed (corrected: this row said "not a keyword", which rustc does not do) |
| nested repetition | bindings are a tree. Two lists of different length in one repetition: an error |
| `${count(..)}`, `macro` 2.0 | unstable: gap `UnsupportedSyntax` |
| hygiene | names of items are not hygienic for `macro_rules!`, so nothing is needed for items. Locals, labels are: `Origin` says which side a name is from, which the call graph can use |
| `syn` cannot read a fragment or a result | gap `Unparsable`, with the text and the place |
| recursion | 128, or the crate's `#![recursion_limit]`, as in rustc |
| size | rustc has no limit; ploke stops at 2 million tokens for one outermost call, with a gap [A for the number] |

```rust
enum Gap { NotFound, Ambiguous{..}, ChangedMeaning{..}, SharedFile{..}, NoRule{..}, TwoWays{..}, Unparsable{..}, UnsupportedSyntax{..}, TooDeep, TooLarge,
           SourceNotOnDisk(PackageKey), ProceduralMacro{..}, DeriveAttribute{..}, BuildScript{..}, Include(PathBuf) }
```
`Gap::is_fault()` is true for the first row: in a crate that compiles, these are ploke's own mistakes. At the end of the work none of them may occur on the 12 crates, and the last row is what remains. A gap never fails the package; it is a row, and `cargo xtask unresolved` lists it. `Cause::MaybeFromMacro { module }` then names the gaps instead of "some call here".
A definition is compiled when it is first called. A faulty macro that nobody calls gives no error, as it does no harm.

## 9. Cost

- **Expanding is cheap.** `syn` 2.0.100: 1.67 MB of source, 89 ms on 4 threads for reading, parsing and visiting (`decisions.md`), so at most about 0.21 µs of processor time per byte. On the 12 crates 4,578 + 1,380 items are missing. At 300 bytes each [A] that is 1.8 MB, or 0.4 s in all, against about 3 s for their sources [A, from 14 MB]. tokio's calls hold real code that is skipped now; if that is a third of it, reading it costs about 60 ms on 4 threads.
- **The new items are not cheap, and that is right.** 7,701 → about 13,600 items: rows, linking and storing grow with them. `syn` goes from 1,558 to 3,600 items, so expect its indexing (474 ms) to about double. Compare cost *per item*, or the first report will read as a regression.
- **Files behind wrappers cost no more parsing.** Discovery parses every file under `src` now and drops the unreached ones later [V, `build_parse_inputs`, `prune`]. They only stop being dropped.
- **Peak:** the text of open files (tokio 3.4 MB, `syn` 1.7, libc 4.6), and for each thread the table of one call, about five times its text. Paid back by `proc_macro2::extra::invalidate_current_thread_spans()` after each text: today each thread keeps a copy of every file it ever parsed plus a line table [V, `fallback.rs:464-481`], and the threads live as long as the program [V, `visitor/mod.rs:1255`]. No crate here calls it [V]. This is worth doing on its own. It is safe because a file's spans are not used after `parse_input` returns [V: errors are turned into line and column there].
- **At rest:** the rows of the new items; text of made items, about 1 MB for `syn` [A]; definitions of the dependencies in use, well under 1 MB for the usual `cfg-if`, `bitflags`, `pin-project-lite`, `serde` [A]. rust-analyzer needs 835 MB for `syn` (`performance.md`); ploke's database has 39 MB now and should stay below 100.
- **Rounds:** depth of the module tree plus `#[macro_use]` waits. Only open files take part. A single file with most calls is the limit, as the slowest file is today.
- **With the edit?** No, with the crate, as parsing is now. But the inputs of an open file are now explicit (text, macros in scope, path answers), which is what a later cache by file needs.

> **As built (2026-12-29), steps 5 and 6** in `syn_parser/src/parser/expand/`. Different from the text above:
> - `Entry` has no index into a list; the entries are a stack, so what a call makes comes next without a second rule.
> - The gap `SharedFile` is an outcome of its own, `ExpandedForFirstMount`: the items are there, and only another target, or a second `mod` line for the same file, would have others. It does not occur in the 1,237 packages. *(Gone since 2026-12-30: each `mod` line has a reading of its own, so there is no further walk either, except in dependencies that are read for their macros only.)*
> - Each `mod` line that leads to a file has its own `Walk` through it, with its own macros in scope. The first one expands the calls. A further one passes the same steps again without expanding, gives its own macros on to the files below, and says where a call would mean something else.
> - "No undetermined state" holds with two exceptions, both with the outcome `ExpandedUnsure` (0 calls in all packages): a `#[macro_use]` file that ploke does not find can define a macro of a name that also has a definition above; and a definition under an attribute macro such as `#[rustversion::since(..)]` may not be there. What such a call defines is not sure either. A call that is not expanded cannot hide a definition from above: rustc refuses that as ambiguous (E0659).
> - A further walk for which a call means something else skips what the call makes, with its `mod` lines, and those calls are marked too. So its macros are the ones that this target really has, apart from what it would have made instead.
> - Two files that wait for the macros of each other, which is valid if each target takes one of the `mod` lines out, end with the gap `Circular`.
> - `Builds` is there as designed. In between, one flag "only in tests" stood for it, which cannot say `#[cfg(not(test))]`.
> - An item is `Written` only if it is whole: if the macro cut off docs, an attribute or `pub` in front, it is `Made`. Two items with shared bytes are both `Made`; a part of an item, such as a method of an impl, does not count as a second item.
> - The recursion limit is the largest one of all targets of the package, since a file of two targets is expanded once.
> - What a call in an impl, a trait, an `extern` block or the block of a const makes is put into an empty item of that kind before it is checked, because all checks take a file. The visitor has one function for the items of an impl and one for those of a trait, for written and made ones.
> - `#[rename_item::rename(..)] mod foo` in a macro of `atspi-common` makes the same module twice. The second one is recorded as a call of that attribute macro, with the gap that its output is not known. This holds for every item with a name, also in an impl, a trait or an `extern` block. An attribute macro on a call is recorded in place of the call.

> **As built, steps 7 to 9.** Different from the text above:
> - `macro_call` has no `module_id`, `tracking_hash` or kind: calls have an owner, and only calls of the form `name!` are in it, besides the attribute macros on them. `macro_gap` has the columns `cause`, `package` and `detail`.
> - What a name means is asked in the order of rustc: the block or module, its globs, `#[macro_use]` from outside, the list of dependencies. A name that is only there in tests, or only in some builds, gives an answer for each. An attribute or derive is never meant by `name!`.
> - `local_inner_macros` is a mark on the tokens: a `name!` that such a macro writes is `$crate::name!`, one that its caller gave is not.
> - A file waits for a name that nothing gives yet. When nothing else goes on, those names are given up first that no call of another waiting file contains. So the order of the files does not matter, unless files wait for each other.
> - A dependency is read in up to three ways, and each further one only if it can give the name:
>   1. with its own macros expanded, and only those calls that can make a module, a macro or a `use`. Its `use` lines already lead to other packages;
>   2. with the macros of other packages too, if the name is in such a call or in a macro that it reaches;
>   3. with all features, if a file of it declares the name at all.
>
>   "Can make" is read from the words of the macro and all it mentions, without parsing. It can say yes wrongly, which costs time. It can say no wrongly only if a macro is called by a name that another macro makes; the call that needs it then has the gap `NotInPackage`.
> - `Ambiguous` is not a gap. The features asked for decide, as Cargo adds them up for this package alone. Something else in a build can ask for more.
> - A name that nothing gives is that of the prelude (`println!`, `derive(Debug)`, `#[test]`), unless something that is not read goes before the prelude without a word. Three things do: a `use` that says the name and leads to a package or module that is not known in full, `#[macro_use] extern crate` of such a package, and for `name!` a file with `#[macro_use]` that is not found. Then the name is a gap (`Names::before_prelude`, `Scope::is_open`). A `use package::*` that is not read needs no gap, and neither does a macro of the own package that is not expanded: if such a one defines the name, rustc refuses the program (`maybe_push_ambiguity` in `rustc_resolve/src/ident.rs`: `GlobVsOuter`, `MoreExpandedVsOuter`, E0659).
> - `[patch]` in a manifest is only looked at where the lock file is not enough to find a package. What it does to the rules for a macro is in section 7.

## 10. Order of work

Each step: the test fails first, then all 1,240 packages parse as before or the difference is explained.

| | Step | Test that fails first | Against rustc | Named gap it leaves |
|---|---|---|---|---|
| 1 | Release spans after each file. Outdated embeddings by `tracking_hash` | An item changes in a file that does not (rows by hand) and loses its embedding; memory at rest | – | – |
| 2 | `ItemText` in all nodes, null `span`, `EditTarget` | An edit of a row without a span is refused with a reason | same rows as before for all packages | – |
| 3 | `Tokens`: lexing and back | Every downloaded file: text and tokens are equal to `proc_macro2`'s | – | – |
| 4 | `Rules`: match and transcribe | Hand-written calls for each fragment, nesting, wrong rule order | outputs from rustc for the same small file (`-Zunpretty=expanded`) | – |
| 5 | The loop: calls in modules, textual scope, `#[macro_use]`, nested calls, `mod` in calls | A two-file fixture with a wrapper and a `mod` inside it; IDs of written items unchanged; `cfg_rt! { fn }` is `Written`, `ast_struct!` is `Made` | 12 crates: reqwest almost complete, `syn` most | path scope, impl and trait positions, dependencies |
| 6 | Calls in impls, traits, `extern` blocks, blocks of consts | One fixture row for each owner | itertools, petgraph, indexmap | path scope, dependencies |
| 7 | Store and show: `macro_call`, `item_of_call`, `macro_gap`; keyword search and embeddings of made items | From a made method to its call and all its siblings; a rescan equals a fresh index after the macro changed | – | – |
| 8 | Path scope, `use`, `macro_export`, renames | Each form once, and a name that must *not* be found | 12 crates: no `NotFound` for local macros | dependencies |
| 9 | `Packages`: lock file, folders, features; then `cfg-if`, `bitflags`, `pin-project-lite` | A path dependency with `$crate`, a rename, two versions, a missing folder | rustix, hyper, tokio: **no `macro_rules!` among the causes** | procedural macros, build scripts |
| 10 | Built-in derives; `thread_local!` | A generic type with `T::Item` in a field | the 1,380 derived items | procedural macros |
| 11 | serde and thiserror; attribute macros recorded | One type for each attribute of the table; `rkyv`-like name clash | expanded output of small fixtures, since the comparison does not look inside `const _` [V] | other procedural macros by name |
| 12 | Calls in types (`type Byte = byte!();`), then in bodies when the call graph needs them | the ignored case in `fixture_lamps` | – | expression positions, recorded and resolved but not expanded |

After step 5 the most visible crates are whole. Step 9 meets the owner's target. For a call in a type, the item around it waits as one entry and is visited once the call is replaced. Its text stays the written one.
**The reference must grow with this:** `compare-rustc` counts by last names of trait and type. A made impl with a wrong generic argument passes. A second test should compare the made text with rustc's expanded text, token by token, for calls in the fixtures.

> **As built (2026-12-30), step 12, first half: calls in types**, in `parser/expand/types.rs` and `parser/visitor/type_calls.rs`.
> - An item with calls in its types waits behind them (`Entry::Visit`) and is visited once, from its written text. Only where the visitor meets a call, it takes the type that the call made. So places, hashes and bodies are the written ones.
> - Not done: visiting at once and putting the types in later. Every type around a call, the impl and all in it would need a new ID in nodes and relations.
> - The number that tells equal impls or `const _` apart is taken when the file is opened, so waiting changes no ID. The name of an impl has the made type: 287 impls in 13 of 938 packages, with what is in them, got the ID that they have with the type written out.
> - `macro_call` has `place` ("Items" or "Type") and `type_id`, the type that the call made. `owner_id` is then the narrowest item that has the type. A result that is no type is the gap `Type`.
> - Derives read the item with the made types.
> - Still text: calls in expressions, also in the length of an array (`[A; count!(a b)]`, 12 signatures of `itertools`), and calls in types inside function bodies.
> - Not known until its turn: a `use`, `mod` or exported macro in the block of a `const` whose own type is a call. A call that needs it has the gap `NotFound`.
> - 938 packages: 4,354 calls expanded, 130 not. 125 of these were `Token!` in `syn` 1, whose definition comes through `include!("await.rs")`; since `include!` is read, they are expanded too (measured for `syn` 1 alone).
> - Cost: a procedural macro package that only had `Token![..]` in types now needs `syn` for it: +124 to 365 ms in 18 packages, such as `zbus_macros` from 29 to 235 ms. Median of 12 runs, before and after: `itertools` 168 and 166 ms, `syn` 632 and 643, `tokio` 673 and 664.

## 11. The choices, questioned

| Choice | Thrown away? | Grows with | Goes around something? | Harder later |
|---|---|---|---|---|
| Open files in `parse_package` | No: each text is parsed once | the crate, as now | No, it extends the loop that is there | A cache by file must also keep the macros in scope |
| Strict source order in a file | No | calls | No | One huge file is not split over threads |
| `Tokens` as text and table | A muncher copies its rest at each step, as rustc does | text made | It does avoid `proc_macro2` spans, because they cannot leave a thread | – |
| `ItemText` in every node | No | – | No: it replaces the pair of numbers that lets a wrong edit happen | Each new reader of a text handles two cases, which is the point |
| Own small lookup for macro names | Some logic is there twice: `ModuleNames` needs the finished tree | names | Partly. A check on all packages that both agree in the macro namespace, once the tree exists | Two places for a rule of Rust |
| `made_text` in the database | No | made items | – | – |
| Features only when two definitions compete | No | rarely used | It relies on "the caller compiles" | Task 5 needs the full answer for each package; the function is the same |
| Modelled derives | No | – | Yes, on purpose: procedural macros are not run | Must follow serde and thiserror. The row should name the version read |
| `Want::Macros` | A dependency read now is read again in task 5 | dependencies in use | No | – |

## Where the requirements conflict

1. **"Files are parsed alone" and "macros are expanded".** Which macro a call means depends on other files and their order. Parsing stays alone and parallel; expanding cannot. The serial part is a walk over names.
2. **"Stays editable" and "never write to a place that is not the item's own text".** They meet only where the call repeats the item word for word. In 50 calls of `pin_project!` the struct reads like ordinary code and is `Made`, because `#[pin]` is dropped. I chose the strict side: the call is editable, not the struct. *A question for the owner.*
3. **Edits by byte range go around the type.** `Edit::Splice` and `Edit::Patch` name bytes or text and no item [V, `crates/ploke-tui/src/rag/utils.rs:45-71`]. A rule on the graph must look up which items, calls and definitions a range touches. The tables allow it; it is not part of this design.
4. **IDs parked, and one package in two versions** (section 5).
5. **"Every item of rustc" and "no derived bodies, no compiler internals".** `TrivialClone` and serde's `const _` are differences to list, not to copy.
6. **`cfg(test)` always on** has no counterpart in rustc, where a crate is built one way. `Builds` is the smallest rule I found that keeps both.

## What I am least sure of

- That `syn` 2.0.100 reads every fragment rustc accepts. Step 4 will show it early.
- How often strict order makes files wait. If deep `#[macro_use]` chains are slow, the walk can start children earlier; the results stay the same.
- The 300 bytes for each made item, and the share of tokio inside calls: guesses, to be measured in step 5.
- Rule 1 for `Written` is about today's text. After an edit the call can still fail to match. The scan after the edit shows that; expanding once before writing would show it earlier.

# What a member asked of the others: design

2026-12-31, lane `calls`. Only a design: nothing of it is built. It has to be read by the orchestrator first, and rule 12 of [`MERGE.md`](MERGE.md) asks for a second design by an agent that does not know this one. That is still missing.

## The problem

`signatures` has one hash for all that others can see of a member. A new `pub fn` in `syn_parser` changes it, so the 18 other members that use `syn_parser` are read and stored again. Measured on `df0863c4d` with 26 packages read, release build, 4 cores:

| Edit in `syn_parser` | Members stored again | Of these with other rows |
|---|---|---|
| new `pub fn` | 18 | 0 |
| new `impl PathNormalize for String` | 18 | 0 |
| other result type of `try_run_phases_and_merge` | 18 | 1 (`xtask`, 4 bodies) |

The two rows of `typed_with` that change each time are not counted.

**Where the time goes** (new `pub fn`, 58 to 60 s, at most 3.4 GB):

| | `syn_parser` | The 18 others |
|---|---|---|
| Read files | 0.9 s | 10.3 s |
| Types of all | 2.3 s | 23 s |
| Make and compare rows | 2.6 s | 10.5 s |
| Link | 4.2 s | 3.0 s |
| **Together** | **10 s** | **47 s** |

Of the 23 s, about 7 are for collecting the impls: `Impls::new` and `read_headers` go over the headers of all used members again for each member. About 1.3 s are names, links and signatures. The rest is the code itself.

So three edits of three kinds cost about 47 s for at most one member that really differs. Without the others about 10 s are left, and 4 of these are the link stage.

## What others do

**rustc** (`rustc_middle/src/dep_graph/graph.rs`)
- Each query records what it reads (`read_index`, :520) while it runs as a task (`with_task`, :381). Nobody writes down by hand what was asked.
- In the next session `try_mark_green` (:916) and `try_mark_previous_green` (:950) go over the recorded reads. If all are green, the result is taken from disk. If one is not known yet, that query runs, and its new result is compared with the old one by fingerprint. If they are the same, it is green although its own inputs changed. **There the change stops spreading.**
- The questions are small: `type_of`, `fn_sig`, `inherent_impls`, `trait_impls_of`, `associated_item_def_ids`, `module_children` (`rustc_middle/src/queries.rs`). `trait_impls_of` is all impls of a trait, also if only one was chosen.
- `incremental_verify_ich` (`rustc_middle/src/verify_ich.rs`:14) computes a result again and compares it with the stored fingerprint. It finds a read that was forgotten.
- Between crates: a query about another crate rests on the hash of that whole crate, and then stops at the first equal result. (From memory: `rustc_metadata` is not in our copy of the source.) Cargo starts rustc for all crates above.

**rust-analyzer** uses the library `salsa`, which does the same without sessions (`src/function/maybe_changed_after.rs`).
- `shallow_verify_memo` looks only at the revision. `deep_verify_memo` goes over the inputs, in the order in which they were read.
- A result that is computed again and is equal keeps its old revision ("backdated"), so its users stay valid.
- Its rule for editing: "typing inside a function's body never invalidates global derived data". ploke has that already: an edit in a body does not change `signatures`.

Both: **record at the place where something is read, record the question and not only the item that was found, and stop at an equal answer.**

## Proposed: parts of a member, and which of them each user asked for

Two tables. Lists are kept as one value for each pair, since Cozo needs some 150 bytes for a row ([measured](design-store-cost.md)).

    signature_parts { namespace => parts: [(key, hash)] }
    asked           { namespace, package_id => keys: [(key, hash of the answer)] }

`typed_with` goes away: `asked` has the same key and says more.

### The keys

| Key | The answer | Example of a change |
|---|---|---|
| `Name(module, name, namespace)` | where it leads, or nothing | a new `pub fn` |
| `Item(id)` | its header, fields, variants, bounds, type behind an alias | another result type |
| `Method(name)` | which traits and types of the member have a method, constant or type of this name | a new method in an `impl` |
| `Impls(trait, type)` | the impls of the trait whose header can be about the type, as `ByType::about` finds them | `impl PathNormalize for String` |
| `Traits(module)` | the traits that `use module::*` brings into scope | a new `pub trait` |
| `Rest` | all that has no key of its own: features, edition, settings, files that were not read, macros, impls in bodies, hidden types, `const fn` | a new feature |

Everybody asks for `Rest`.

### Three rules

1. **Each row of a member is in exactly one part**, and in `Rest` if no rule names it. A table that somebody adds later then makes users outdated too often and never too seldom. `sign.rs` has that direction already.
2. **Asking for a part is asking for what it rests on.** The header `impl Shape for crate::Lamp` in S can lead to a type of T, by `pub use t::Lamp`. If T changes, the text of S does not, but its meaning does. So the lowered header keeps the keys that it asked of T, and whoever asks for it gets them too.
3. **An empty answer is an answer.** `Name(.., "brand_new")` is recorded when it leads to nothing.

### What happens after an edit

1. Read and store `syn_parser` with its new parts, as today.
2. For each user, compare the answers in `asked` with the new parts. No file is read for that.
3. All equal: write the new hashes, done. One differs: read and store the member, as today.

The user is a member and not a single body. A body would be finer, but the member has to be read and resolved for it anyway, and in the only case with a difference that was one member of 18. It also makes the caches in `Impls` harmless: an answer that a second body takes from the cache was recorded with the first.

### Cost

Not measured, only counted from the text of ploke:
- **Parts:** at most about 56,000, for 31,800 items, 4,100 impls and 20,600 derives. With 32 bytes each: 1.8 MB.
- **Asked:** the 25 packages have together 104,000 different words. A name is asked of several members, about six if all are asked. With 32 bytes each: at most 20 MB, if every word were asked everywhere. Names that are found in the package itself are not asked, so it should be far less. **To be measured before the tables are built**, by counting in memory.
- **Rows:** 26 for the parts, and one in `asked` for each pair of user and used member, as many as `typed_with` has.
- **History:** a list that changes is stored again as a whole. Each edit of a signature would leave a copy of up to some 100 KB for a large member. The tables say only what is true now, so they should have no history, like `crate_ids`.
- **Memory while storing:** 7 other members are read in place of 25, so the peak has to fall. By how much is open.
- **First index:** recording costs time in each lookup. Open.

## What could be forgotten

A forgotten question means: the member stays as it was, and a call that leads somewhere else now is still stored as before. For a deny list that is a wrong "clear". So each place where one member looks into another:

| Question | Why it is easy to forget |
|---|---|
| A name that a glob import does **not** have | A new `pub fn` or type in S comes before a name of the prelude. The old answer is found without S |
| All candidates for an `impl`, not only the one that fits | A second impl makes a type open that was certain with one |
| Each step of `Deref` | `x.name()` asks for the name and for `Deref` at each type on the way |
| Methods of a trait that no `use` names | They come by a bound, by `dyn Trait` or by a trait above |
| `Send` and `Sync` | They depend on private fields, and on types in other members |
| The way of a path through a third member | `t::Lamp` ends in S, but T can change where it leads |
| Meaning of a header of S that depends on T | rule 2 |
| Hidden types (`-> impl Trait`), `const fn`, macros, impls in bodies | They depend on code and not on a header: `Rest` |
| Features, edition, settings | `Rest`. Reading again for macros and features has its own way today and keeps it |
| A member that is new or gone | The list of used members itself has to be compared |
| "Nothing known" for a member that could not be read | It has to differ from every answer |

**How a forgotten one is prevented**
- `Impls`, `Links`, `Scopes` and `Elsewhere` get the other members only as `Asked<Member>`. Its fields are private, and each function that returns something writes the key first. So code that looks without recording does not compile.
- What goes over all entries of a table asks for `All(table)`, a key that changes with each part of that kind. Today `Impls::new` copies all tables of all members, so without this step everything would be asked. **This is the largest part of the work.**

**How it is found if it happens**
- `xtask` gets a check that makes a list of edits, stores each one both ways, and compares all rows. The three edits above are the first ones. The others come from this table, one for each line.
- The same check over the real commits of ploke: store commit after commit both ways.
- Any difference fails. That is `incremental_verify_ich` for ploke.

The check shows only what its edits touch. So a rest of risk stays that today's way does not have.

## Alternatives

### 1. Names in the text, as Zinc does for Scala

Keep for each member the set of words in its text, and a hash for each name of the used member. A member is stored again if a name that changed is among its words. (Zinc calls this name hashing. From memory, not looked up.)

- **For it:** no lookup has to be recorded, so none can be forgotten.
- Counted for the three edits: 0, 5 and 3 members are read again. (For the impl the words were `normalize` and `PathNormalize`.)
- **Why it loses:** much of what the code asks has no word in it: `?`, `for`, operators, `Deref`, `Drop`, and the choice between two impls. So each changed impl would have to count for all members, and a new `#[derive(Clone)]` is one. And a type in the result of a function has no word in the user either, so changed names have to be passed on through all headers that name them. Then a new field in `ParsedCodeGraph` counts for nearly everyone.
- It stays useful as a second opinion for `Name` and `Method`: a name that is in the text and that nobody asked for deserves a look.

### 2. Everything again, but at the same time

`read_together` goes over the members one after the other, and `store_all` too. On 4 cores the 47 s could become 15 to 20 s (an estimate). The impls of a library could also be collected once and shared, up to 7 s.

- **For it:** no new table, no new question, and **no answer can be stale**. It makes the first index faster too (50 to 54 s), which the table does not.
- **Why it does not replace the table:** it does the work that gives nothing faster, but still does it, and the time grows with the workspace. All 26 members stay in memory, probably with a higher peak, and the machines are small.
- **Why it should come first:** it is smaller, and it is without risk. It also says how much the table still gains.

### 3. One hash for each item in place of one for the member, without questions

`signature_parts` alone, and a user is outdated if a part changes that one of its rows leads to. It needs no recording, since the links are stored.

**It loses because it is wrong:** stored links say what was found and never what was looked for in vain. A new `pub fn`, a new impl and a second candidate are not seen.

### 4. All of ploke as queries, as in rustc

The complete answer, down to single bodies and with the files as input. It replaces the order of the whole pipeline. For the gain of 47 s in one step that is far too much now. The keys above are the same questions, so nothing here stands in the way of it later.

## Proposal

1. **First alternative 2**: members at the same time, and the impls of a library once. Then measure again.
2. **Then count the questions in memory**, without a table: how many keys, and for the three edits how many members remain. If it is more than two or three of 18, the keys are too coarse and the design has to change.
3. **Only then the tables**, with the check from the first commit on, and both ways stored and compared in the tests until the orchestrator says otherwise.

## Open

- The second design, by an agent that does not know this one.
- Whether `ParsedCodeGraph` and `Member` can be shared between threads as they are. Not looked at.
- How finely `Impls(trait, type)` can cut when the type is not known at that moment. It then asks for all impls of the trait, and for `Clone` or `From` that is nearly every member.
- `std` and other libraries: a new version changes `Rest` today. That is seldom, so it can stay.

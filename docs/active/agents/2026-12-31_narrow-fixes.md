# Narrow fixes: a record

The owner asked for this on 2026-12-31. Agents tend to repair the case in front of them as an exception, where the rule behind it was wrong. This list keeps each time that was found, so that we can learn what changes it. A reviewer that did not write the code
looks at new commits from every 3,000 changed lines. Wren checks each verdict before it is written here.

**Log pointers** are files and line numbers in the Claude Code logs of the machine `ploke-agent` (`~/.claude/projects/-home-dev-ploke/`, sub-agents under `<session>/subagents/`). Excerpts are in `~/.local/share/ploke-ops/narrow-fixes/logs/`. The logs hold private things
and never go into Git.

## Share

| Review | Commits with a verdict | Narrow | Suspected | Too general |
|---|---|---|---|---|
| 2026-12-31 01:46, commits since 30 Dec 21:00 UTC | 35 of 51 | 10 (29%) | 4 | 0 |
| 2026-12-31 02:46, most of them repairs of what the first review found | 17 of 21, 2 of them measuring tools | 3 (18%) as a whole, 7 more in one part; four of the 7 are one repair on four branches | 0 | 0 |
| 2026-12-31 03:45, most of them after the order of 02:58 or its first form at 02:50 | 13 of 21; the others are 4 measuring tools, 1 comment, 3 that change no answer | 0 as a whole, 5 in one part, 1 of them repaired before the review | 0 | 0 |
| 2026-12-31 06:48, 29 commits, two unfinished ones not read | 19 of 27; the others are 7 tools, tests and a format line, and 1 left open on purpose | 0 as a whole, 3 in one part | 0 | 0 |
| 2026-12-31 07:45, 10 commits, five unfinished ones not read | 5 of 5 | 0 as a whole, 2 in one part | 0 | 0 |
| 2027-01-01 11:10, review 1 of tonight: the 19 commits of `59074b1e7..local/night` that are not documents only, 11 with a rule and 8 tools, tests and a lock file; a reviewer that wrote none of it | 11 of 11 | 0 as a whole, 1 in one part, which only leaves something open; 2 design pages not kept true | 1 | 0 |

**After the order of 01:26** fewer repairs are narrow as a whole, but most leave out one part of the rule, and the numbers are too small to say that the order helped. Repaired since the first review: cases 1, 2, 3, 5, 7 and 8; 4 and 6 only for the form that was shown.

**After the order of 02:58:** the four repairs that followed it cover the whole rule, and each message says what is left out. It is only four, and the entries came with two programs at the same time, so this does not prove that the order helped. Repaired since the second review: cases 9 (by `08a96937e`), 10 (`9ac7846e4`), 11 (`130388da2`) and 12 (`b1d604683`).

**Review 1 of 1 Jan** read each commit for its rule and its sides, ran rustc 1.101.0 on 19 programs and ploke on 13 of them, for the sides that the tests of the commits leave out, and found no wrong "clear". What it found: one rule with two kinds of which one is built (26), pages that the commits did not change (27), a judge that a page asks for and nobody built (28), and one test that was made narrower (29). Eight of the eleven messages have no list of sides, though the order of 08:00 asks for it.

Four of the ten are one repair, made on four branches that did not know of each other. This is the baseline: all ten were written before 01:26 UTC, when each sub-agent was told to name the wrong rule, repair that, and look for the same mistake elsewhere.

## How each was checked

"rustc" in the last column: the program was compiled with rustc 1.101 and rustc gives the answer named here. "Read": our code was read and gives another answer by its text. Nobody has run ploke on these programs yet; that is the first step of each repair.

## Cases

| # | Commit | Feature | The overly specific solution | The rule | Log | Checked |
|---|---|---|---|---|---|---|
| 1 | `0bff481c1` | types that are not written | After the only impl was chosen, its conditions are checked, but only for impls "for any type". Made for `for x in &mut map`. | One impl with unproven conditions may be taken only if the list of impls is complete. rustc takes it unchecked because it knows all impls (`candidate_from_obligation_no_cache`). | `agent-a13a12fe852e0b136` 7004-7097, 7263-7308 | rustc |
| 2 | `e96edaa20`, `cab7904e8`, `a9b750699`, `43f6a5444` | `x[i]` where an unread macro could make an `Index` | Four different lists of index types for which the hidden impl is ignored. | rustc stops at the first type that may have an `Index`, and converts the index only then (`try_index_step`, `check_expr_index`). A type may be passed only if no hidden impl can fit anything the index converts to. | `agent-a13a12fe852e0b136` 6763-6858; `agent-a2ea0686d2fded945` 11805-12009; `agent-a7471674e70608d47` 7235-7505; `agent-a71097cefebe2cdba` 12652-12753 | rustc, two programs |
| 3 | `1647535eb` | the type of a number used as an index | The walk goes on when the answer is "perhaps" or "several". | The same as in 2: stop at the first type that may have an `Index`. | `agent-a13a12fe852e0b136` 5806, 5929-5967 | rustc, read |
| 4 | `5fe1ce5a2` | bounds in generic code | Two bounds with different values are found ambiguous only if the question has no unknown. Otherwise the first wins. | Two different bounds that fit are ambiguous, with unknowns above all (`push_candidate`). | `agent-ac059e8dcdc706b22` 1051-1201 | rustc, read |
| 5 | `f9d0a6c2e` | methods through a trait of another package | Only bounds of that package's traits are searched for our types. A bound of `Iterator` is not. | The trait can use each type that any bound names. | `agent-ac059e8dcdc706b22` 1842-1875 | rustc, read |
| 6 | `17c29d839` | macros named through `core::` | Two package names stand for `core` and `alloc`. | An optional dependency that no feature turns on is not there. | `agent-ac059e8dcdc706b22` 1945-2275 | read, Cargo's side not checked |
| 7 | `3155658d8` | the value of a block | An item after the last statement takes its value away, but a `use` does not. | Only the last statement of a block is its value (`lower_stmts`). | `agent-a13a12fe852e0b136` 6166-6200 | rustc. Repaired by `38b59e3e0` |
| 8 | `f89ceb295` (Wren) | the deny list | If any feature of a package is off, every line of the list about that package that leads to nothing is only told, and is no error. | An error, unless the item is behind a feature that is off. A misspelt line about `tokio` passes today. This loosened a check without asking the owner. | main log `81e7638f` 42782-42875 | read |
| 9 | `972685e70` | the value of an associated type | Two bounds are found ambiguous only if both say `Out = ..`. The second try at case 4. | If the trait goal is ambiguous, its projection is too (`assemble_candidates_from_impls`, `project.rs`). | `agent-ac059e8dcdc706b22` 3617-3821; its test of the type was taken out at 02:13 | rustc takes the program; our side read. Can say "no such method" |
| 10 | `e310fbe58` | macros named through `core::` | Optional dependencies are right now, those only for tests are not. The second try at case 6. | `[dev-dependencies]` do not exist for a library built without its tests. | the same log, 02:02 to 02:26 | read; Cargo's side is the agent's own run |
| 11 | `41853abd9` | hidden impls inside of functions | A macro of `std` that is not expanded counts as harmless, `include!` too. | `include!` puts the file in the place of the call (`expand_include`). | see case 8 of the first review's file | rustc takes the program; our side read |
| 12 | `e5d7f4972` | whether another package can have an impl | The order of the packages was made the same in each run. The answer still depends on which has the lower number, so on their names. | The type's package can have it only if it depends on the trait's package (orphan rule). | `agent-a2ea0686d2fded945`, 01:40 | read. Can give a wrong "there is none" |
| 13 | `e3bfe7577`, `f4ed52822`, `bbbd58af2`, `e67a6a0af` | `x[i]` | Which types are never converted is a list by hand. The rest of the rule from case 2 is right now. | By the kind of the type (`Coerce::coerce`). | the lanes of case 2 | rustc takes the program; leaves things open only |
| 14 | `9cdd598be` | `Pool::go()` without a known release of Rust | Own items come before traits only for paths into another package. | They always do (`method/probe.rs`). | `agent-a71097cefebe2cdba`, 02:08 | rustc takes the program; leaves things open only |
| 15 | `8e9694635` | names from `use far::*` | Whether a package has a name is asked without the namespace. | Names are looked up in one namespace (`visit_scopes`). | `agent-a71097cefebe2cdba`, 02:24 | rustc takes the program; leaves things open only |
| 16 | `f71132a21` | which members are read again after an edit | The fingerprint of what others can see is a list by hand. The edition is missing, and two paths of this machine are in it. | Everything that another member can see counts, and nothing else. rustc has the edition in the metadata. | `agent-a71097cefebe2cdba`; excerpts in `logs/` | rustc; our side read. Old answers stay certain |
| 17 | `e33479be2` | items under an attribute macro | Structs, enums, `use`, macros and more are not trusted as written, type aliases are. | Nothing in such an item is certain, whatever its kind (`rustc_expand/src/expand.rs`). | `agent-a67c3ef2df6a3d51a` | rustc; our side read. Can give a wrong "clear" |
| 18 | `ebbe3060b` | macro calls in tokens | Each word before `!` counts as a macro, so `if !x` does too. | A reserved word is no path of a macro (`parser/path.rs`). | `agent-a2ea0686d2fded945` | rustc takes the program; leaves things open only |
| 19 | `3772c79a5` | types that only the build script decides | Only the two types of an impl's header are looked at, not its bounds and associated types. | Its own rule, rustc has none: the name is that type wherever the impl names it. | `agent-a71097cefebe2cdba` | rustc takes the program; leaves things open only |
| 20 | `1070f02e8` (unfinished) | derived code under an attribute macro | A macro on a module around the type was not asked. | As in 17. | `agent-a67c3ef2df6a3d51a` | Repaired by `a1e5cbeec` |
| 21 | `97b9c2e61` | items under an attribute macro | A macro on a method can add items only if the method stands in an impl. For a trait nothing is recorded. An earlier form (`1b76e5c64`) had both. | A macro can give a trait more items, as it can an impl (`AstFragmentKind::TraitItems`, `rustc_expand`). | `agent-a67c3ef2df6a3d51a` 6723-7577 | rustc runs the macro's method; our side read. **Wrong "clear"**, blocks the merge. Not repaired yet |
| 22 | `a89f7fb8b` | `x[i]` | It waits for an open `i`, but not for an open `x`. The message claims both. | What an operator gives is a new unknown, whichever side is open (`try_index_step`, `lookup_method_for_operator`). | `agent-a13a12fe852e0b136` 7849-8204 | rustc says `&char`; our side read. Leaves things open only. Not repaired yet |
| 23 | `59b50d5cb` | macro calls in tokens | Reserved words before `!` are no macro any more, but the name of a label still is one: `break 'a !x`. The second try at case 18. | A lifetime is one token and never part of a path (`rustc_lexer`, `parse_expr_break`). | `agent-a2ea0686d2fded945` 14164-14277 | rustc takes the program; our side read. Leaves things open only. Not repaired yet |
| 24 | `6f738a164` | whether a type is `Send` | An impl whose trait or type is open counts only if it is `unsafe`. | Only a positive impl needs `unsafe`, `impl !Send` never has it (`check_item`, `rustc_hir_analysis/src/coherence/unsafety.rs`). | `agent-ac059e8dcdc706b22` 5456-6589 | rustc judged the program; our side read. **Wrong certain "yes"**, only with a nightly feature. Not repaired yet |
| 25 | `5bf06eeeb` | what stays known without a release of `std` | A field counts only if `x` itself is a struct, not through `&`. Methods of a bound and of `dyn` do not count. | A step through `&` is built in (`rustc_hir_analysis/src/autoderef.rs`), and both kinds of methods are inherent candidates (`method/probe.rs`). | `agent-a71097cefebe2cdba` 14065, 15087-15212 | rustc and our side read. Leaves things open only. Not repaired yet |
| 26 | `c4e37ddbd` | whose code `f()` runs | `tree.rs` takes a call of a value to the code that it holds for a closure only (`CodeOf::Closure`). A function of the same code that is called through a variable, `let f = safe; f()`, stays the gap `function-value`, though `value_calls` knows that it is that function: its own test says `{fn(u8) -> u8}` for `let own = go; own(1)` | A function item and a closure each have a type of their own, and a call of the value leads to that one ([design-closures](2026-12-27_project-survey/design-closures.md): "a call through a variable still leads to one function") | review of 1 Jan | rustc takes the program; ploke run: `can't tell`, `function-value`. Leaves open only, since the name `safe` as a value already leads to `safe`. The message names no side, and [design-calls-through-values](2026-12-27_project-survey/design-calls-through-values.md) still says of G2 "Not built" |
| 27 | `886b599f8` | the pages of the designs | The rule was changed in `design-inference.md` (R3 waits for both types) and not in [design-unwritten-calls](2026-12-27_project-survey/design-unwritten-calls.md), whose row 2 says "as known at this place" and "nothing runs, also if it is known later", the rule that the commit says is wrong. In [design-inference](2026-12-27_project-survey/design-inference.md) section 3 says withheld "is a mark on the variable" and section 7 "not a mark" | A page says what the code does, in each place where it says it | review of 1 Jan | read |
| 28 | since `59074b1e7`, not in the commits of this review | the judge of the small programs | `--programs` judges each program by the verdict of `start` alone. Which functions rustc compiles into it stands in `*_ran.txt`, and only `what_start_reaches` reads it (`cases.txt`, in `ploke-db`) | [design-check-reach](2026-12-27_project-survey/design-check-reach.md): as soon as the check uses the types, "each program has to be judged by the call graph as well: what the call that opens the door leads to must contain the function that rustc runs, or have a gap with its cause. A list of reasons alone is not enough then" | review of 1 Jan | read. A wrong link with the right verdict is not seen; the 95 programs of `hidden.txt` are judged by the verdict only |
| 29 | `177f64949` | the test of calls into a file of no build | The helper `calls` leaves the gaps of `UseKind::Drop` out of the gaps that it compares, where the two drop gaps could have been expected | A test that lists what is open lists all of it, or is named for what it lists | review of 1 Jan | read. Suspected |

Cases 1 to 5 can give a wrong type or a wrong target. In 5, a call to our own function looks like a call to another package, which matters for the deny list. Case 6 leaves something open that could be known.

**Suspected, sent to the lanes to look at:** `04515290b` (a list of macros of `std` by hand, though the general rule exists on another branch), `6cb07fbcd` (repaired for `impl Cup`, not for `impl Shape for &Cup`), `41853abd9` (two macros of `tokio` by name).

## What they have in common

1. The right rule was often said in the log and then narrowed. In cases 1, 2, 5 and 6 the missing word is there.
2. A number or a red test drew the line, in two cases within half a minute.
3. The new test has only the form of the report.
4. One rule lives in several places. Who repairs one does not see the others: "how far does an index go" is in three places.
5. Branches repair the same fault without knowing it: `Index` four times, "the trait of an impl is in scope" three times.
6. **The second try repairs the form that the review had shown** (cases 9 and 10), and leaves out another one that was on the screen, without saying so (also 12 to 14). The review had given one program for each case.
7. **A list by hand where the rule is "everything"** (cases 13, 16, 17, 18, 19). What is not in the list is passed over silently, often by `_ => continue`. Nobody sees the gap when it is written, so a note in the commit message cannot help.
8. **One side of a rule with two sides** (cases 21 to 23 and 24, 25, also 9 and 10): impl but not trait, `i` but not `x`, words but not labels. Only the side that was done has a test, so nothing shows that the other is missing. In cases 24 and 25 the author had written the missing side down, once in an analysis and once in a test, and lost it before the commit: in a summary of the conversation, and when the test was cut.

Points 4 and 5 come from how the code and the work are divided, so no instruction to an agent repairs them.

## What was changed, and when

| When (UTC) | Change |
|---|---|
| 2026-12-31 01:26 | Order to all sub-agents: name rustc's rule that was wrong, repair that rule, look for other places |
| 2026-12-31 01:27 | Recurring review |
| 2026-12-31 02:58 | A repair that leaves out a part of the rule says so in its commit message, with the program that shows it. Entries of a review go to the lanes with the rule first and two programs of different form |
| 2026-12-31 03:50 | Where the rule is "everything", the `match` has no `_` and a struct is taken apart without `..`, so that a new kind does not compile until somebody has decided |
| 2026-12-31 06:52 | Before a repair, write down every kind or side that the rule names (impl and trait, left and right, word and label), and give each one a test, also those that should already work |
| 2026-12-31 08:00 | That list of sides stands in the commit message, each with the name of its test or the words "stays open". So it outlives a summary and a shortened test |

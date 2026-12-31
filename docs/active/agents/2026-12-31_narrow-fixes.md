# Narrow fixes: a record

The owner asked for this on 2026-12-31. Agents tend to repair the case in front of them as an exception, where the rule behind it was wrong. This list keeps each time that was found, so that we can learn what changes it. A reviewer that did not write the code
looks at new commits from every 3,000 changed lines. Wren checks each verdict before it is written here.

**Log pointers** are files and line numbers in the Claude Code logs of the machine `ploke-agent` (`~/.claude/projects/-home-dev-ploke/`, sub-agents under `<session>/subagents/`). Excerpts are in `~/.local/share/ploke-ops/narrow-fixes/logs/`. The logs hold private things
and never go into Git.

## Share

| Review | Commits with a verdict | Narrow | Suspected | Too general |
|---|---|---|---|---|
| 2026-12-31 01:46, commits since 30 Dec 21:00 UTC | 35 of 51 | 10 (29%) | 4 | 0 |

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

Cases 1 to 5 can give a wrong type or a wrong target. In 5, a call to our own function looks like a call to another package, which matters for the deny list. Case 6 leaves something open that could be known.

**Suspected, sent to the lanes to look at:** `04515290b` (a list of macros of `std` by hand, though the general rule exists on another branch), `6cb07fbcd` (repaired for `impl Cup`, not for `impl Shape for &Cup`), `41853abd9` (two macros of `tokio` by name).

## What they have in common

1. The right rule was often said in the log and then narrowed. In cases 1, 2, 5 and 6 the missing word is there.
2. A number or a red test drew the line, in two cases within half a minute.
3. The new test has only the form of the report.
4. One rule lives in several places. Who repairs one does not see the others: "how far does an index go" is in three places.
5. Branches repair the same fault without knowing it: `Index` four times, "the trait of an impl is in scope" three times.

Points 4 and 5 come from how the code and the work are divided, so no instruction to an agent repairs them.

## What was changed, and when

| When (UTC) | Change |
|---|---|
| 2026-12-31 01:26 | Order to all sub-agents: name rustc's rule that was wrong, repair that rule, look for other places |
| 2026-12-31 01:27 | Recurring review |

# Work order for Wren

**Active since 2026-12-29.** Branch `wren/run`, machine `ploke-agent`. The owner asked for the same task set as [RUN.md](RUN.md), done with sub-agents that have their own machines, to compare the two ways of working later.

Read [RUN.md](RUN.md) as well as this file at the start of every session, after every context summary, and before choosing a task. Its direction, queue, checks, "for each task", stop conditions and limits hold here.
This file adds what differs. Where RUN.md says branch `nomon/pipeline-tests`, read `wren/run`.

## Ground rules of the comparison

- Start: `69c448be0`, where that work order began. Do not pull, merge or read `origin/nomon/*` from here on.
- Known to me before the start, so not independent: the summary of nomon's design for task 2 (rules by type, real values in place of counts, a small crate for tables), its log up to `e562981f0`, and findings F111 to F116.
  Designs are therefore proposed by sub-agents that have seen none of it. A finding of nomon's is used only once it is found or proved here.
- Record for each task: start and end, sub-agents used, what was tried and dropped, rework.

## From the owner, sharper than in RUN.md

- What was wrong with the first unattended run was a poor solution, not that work was chosen without asking. Too much caution is a fault too: the list should grow.
- A design that limits later improvement is bad even if it is fast.
- Do not flatten details to make a decision easy. Functions, structs and methods differ.
- Understand a flaky test; do not let it lie. Before changing an old test's expectation, find out why it was written.
- Tests share read-only databases; do not make one per test, and make no embeddings per test.
- New reading or writing of files in the pipeline: show the tradeoff.
- Reports: give the total for one action of a user first, then the parts. Before and after, not the present state. Plain, exact words. No praise and no apology.

## Orchestration

- I plan, brief, review, merge and look after the machines. Sub-agents build and test.
- **Parallel only where the parts do not depend on each other**, and each file has one owner at a time. At most 4 sub-agents that build at once, until `vwt stats` shows room for more.
- A sub-agent that changes code commits on a branch `wren/<task>-<part>` in its own worktree and does not push. I read the whole diff, run the affected suites on the merged result, and merge.
- Each brief says: goal, what is known, files owned, exact test command, what counts as done, and the rules of RUN.md that apply. For a design, the problem without my solution.
- Warm the build cache after a merge that changes a crate many others use (skill `build-machines`). Test databases are made on the base machine, so every copy has them.
- After every two tasks, a new sub-agent reviews the diff, as RUN.md says.
- Push `wren/run` after each merged part.

## State

| Task | State |
|---|---|
| 0 Test data on the base machine, baseline of the suites | in progress |
| 1 Measure | design |
| 2 Tests along the pipeline | design |
| 3 Typed type IDs | review (reading only) |

## Log

- 2026-12-29 08:55: Branch made from `69c448be0`, with one commit of mine on where builds run. Three sub-agents started: design for task 1, design for task 2, review for task 3. They only read, and depend on nothing of each other.

# Old documents: proposed removal

There are about 2,000 Markdown files, 1,502 of them in `docs/`.
Everything stays in git history. No code reads the files in batch 1: the tests that mention
`docs/archive` create their own copy. 24 other documents link into it.

**Status, 2026-12-27.** [design-history.md](design-history.md) now indexes past designs and lists what must stay.

- **Removed (30 files):** test output, implementation logs and status snapshots from August to December 2025, in
  `plans/agent-system-plan`, `plans/agentic-system-plan` and `reports`. Nothing outside the archive cited them.
  To read one: `git show f42443079:<path>`.
- **Owner decides:** `docs/archive/todos`, `docs/archive/plans/todos` and `docs/archive/misc`. They hold personal
  notes, some not about ploke.
- **Not reviewed:** `docs/archive/agents/2026-04` (191 files).
- **Keep:** everything under "Do not delete yet" in the index. That replaces batch 1b below.

`docs/archive` is in `.gitignore`, so other checkouts may hold files that were never committed.

| Batch | Files | Proposal |
|---|---:|---|
| 1a. `.orchestrator.archive*` (2 folders) | 67 | Remove: worker logs and boards from May |
| 1b. `docs/archive`, except the design folders | about 500 | Remove: finished plans, todos and agent notes |
| 1c. `docs/archive/{design,design_decisions,architecture}` | about 35 | **Owner decides**: early design reasoning, 2025 |
| 2. `docs/active/agents`, `docs/reports`, `docs/analysis`, `docs/active/{plans,todo,reports,issues}` | about 650 | Review by folder. Keep run reviews: they are the evidence that the loop worked |
| 3. Bug notes (`docs/active/bugs`, `docs/bugs`) | 119 | Check each against the code first |
| 4. `crates/*/docs` | about 400 | Review with each crate |

Keep: evalnomicon, `docs/design/adrs`, `docs/design/known_limitations`, `docs/testing`,
`docs/active/archaeology` (cited by code), and this survey.

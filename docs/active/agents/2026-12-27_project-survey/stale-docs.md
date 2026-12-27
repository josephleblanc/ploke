# Old documents: proposed removal

There are about 2,000 Markdown files, 1,502 of them in `docs/`. Nothing has been removed yet.
Everything stays in git history. No code reads the files in batch 1: the tests that mention
`docs/archive` create their own copy. 24 other documents link into it.

**On hold, 2026-12-27.** Batch 1b was described wrongly: it also holds design reasoning, such as the macro
expansion notes and the `cfg` options. An index of past designs (`design-history.md`) comes first.
`docs/archive` is also in `.gitignore`, so other checkouts may hold files that were never committed.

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

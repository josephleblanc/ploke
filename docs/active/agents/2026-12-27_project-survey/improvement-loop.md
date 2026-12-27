# How the improvement loop runs today

From reading code on 2026-12-27; nothing was run. A sub-agent traced the code; claims marked †
were also checked by me. Paths are under `crates/ploke-eval/src/cli/`, and `P/` means `prototype1_state/`.

## Has it ever worked?

Yes, by its own records. The V29 review (2026-07-19) reports three generations and two live
handoffs to a successor †. It calls this proof of loop control, not proof that every edit helped.
V36 (2026-07-31), the last documented run, stopped in generation 0.
The campaign data is not on this machine, and nothing shows that the current branch still works live.

## One engine

All live commands (`prototype1-state`, `-continue`, `-step`, `walk start`, `walk step`, and a
spawned successor) use `advance_controlled` (`P/driver/control.rs:1894`) and `P/live_edges.rs`.

| Steps | What happens | Needs |
|---|---|---|
| setup | Campaign, profile, database, identity commit. Does the work the docs give to R0 to R2a | git |
| R3 to R5 | Load the parent, check its checkout or the sealed History head, record the start | git, History |
| R5 to R6 | Generation 0: baseline evaluation. Later: reuse the selected child's results | model, embeddings |
| R6 to R8 | Policy and budget, then generate patches and publish the child plan | model |
| R8 to R10 | Schedule and strategy | |
| R10 to R11 | Build children, run them, compare, select | cargo, model, optional benchmark tools |
| R11 to R13 | Report, then stop (R13a), hand off (R13b) or hold for recovery (R13c) | git, cargo |
| R13 to R14 | Final report | |

Handoff order: install the artifact in the checkout, build, seal History, start the successor.
The checkout changes before the seal, so a failure between them needs recovery.

Live sessions never start from R0, R1 or R2a. R14b is reachable only in continuous mode.

## Claims in evalnomicon and the doc comments

| Claim | In the code |
|---|---|
| One ruling Crown per lineage | Types inside a process, a file lock between processes |
| History is sealed, hash-checked, append-only | Types and run-time checks. Appending has no lock of its own |
| Successor must match the sealed head | Checked at run time |
| Generation 0 needs an empty History | Checked at run time, local store only |
| A child plan goes only to its parent | Types and run-time checks |
| A child cannot promote itself | Checked at run time |
| `crates/ploke-eval` cannot change | Checked by hash. Crates it depends on can be edited |
| Only tool descriptions can change | **Contradicted** †. Almost the whole workspace can, except `ploke-eval`, Cargo files and a few folders (`P/backend/mod.rs:36`, `:935`). `edit-surface.md` in evalnomicon says only that the surface is bounded |
| The checked parent agrees with campaign and scheduler | **Contradicted** †. `Parent::check` discards both and checks git identity (`P/parent.rs:614`) |
| Successor is a direct child | **Not always**. Historical candidates are allowed unless the strategy is `generation-local` |
| Scheduler files are not authority | Mostly. The node cap counts editable `node.json` files |
| A History block records a whole epoch | Docs only. It is written at handoff, so a stopped generation leaves no block |
| Late evidence enters through Ingress | Docs only |
| `Parent<Ruling>` exists | Docs only |

## Dead or abandoned (found by text search; confirm with the compiler)

- `P/authority.rs` and `P/workspace.rs`: untouched since April, past their "REMOVE BY" dates, used
  only by each other.
- `P/run/core.rs`: the old mutator, now test only.
- The legacy controller (`cli_facing.rs:5978`), the `deterministic-tui-tools` generator, and `loop prototype1`, which always errors.
- `typestate/database.rs` and `protocol/procedures.rs`: `todo!()` bodies.

Keep `P/journal.rs`: its "not wired" note is wrong. The `P/walk/mod.rs` header is also out of date.

## Smallest live proof, when there is a key

One ripgrep task, 2 generations, 1 child, at most 3 nodes, `strategy = "generation-local"`, step mode, benchmark
harness off. Pass: R13b is recorded, one sealed block exists, and the successor reaches R5.
One child may be rejected, so 3 children with 5 or more nodes is more likely to reach handoff.
These settings have not been tried.

- Use a separate clean checkout: setup and handoff commit to it.
- An OpenRouter key covers chat and embeddings by default. Google credentials alone do not cover embeddings.
- It compiles `ploke-eval` at least three times, which is slow on this machine.
- Before this run, fix F48, so that a missing record cannot look like success.

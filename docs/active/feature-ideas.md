# Feature Ideas

Ideas for features that are non-trivial to implement, briefly described.

## Features

### Recover from immutable-surface write attempts

When a model attempts to edit a protected path such as `Cargo.toml`, the write
preflight must continue to deny the tool call before execution. This invariant is
intentional: long Prototype 1 loops need a small, explicit mutable surface so a
candidate cannot accidentally or intentionally change dependency/configuration
authority.

The failure should still be recoverable when the workspace remains clean. Instead
of letting one denied protected-path edit become an automatic `completed_without_edit`,
the headless/eval loop should be able to spend a small recovery budget and send a
stronger correction back to the model:

- the attempted path is immutable for this run;
- manifest/config edits are not valid candidate patches;
- the model must choose an allowed source-code edit or explicitly report that no
  mutable-surface solution exists;
- repeated attempts against the same protected path should still fail fast.

Initial scope:

1. Add a single protected-write recovery retry for Prototype 1 headless/eval
   attempts when the terminal outcome is no-edit and the last material failure is
   a write-policy denial.
2. Keep the existing tool preflight strict; do not relax `Cargo.toml`,
   `Cargo.lock`, `.cargo/`, `.ploke/`, `crates/ploke-eval`, or other protected
   surfaces.
3. Gate the recovery by cleanliness and budget: only retry if the workspace is
   clean and provider/tool budgets remain.

### Search mutable surface

Add a tool or query mode that searches only paths inside the mutable surface.
This can start coarse-grained: point the model at crates/files that are writable
under the active `SurfacePolicy`, excluding protected roots and protected
filenames.

This should use the same policy data as write preflight, not a separate allowlist,
so the guidance cannot drift from enforcement. Possible shapes:

- `search_writable_surface { query, top_k }`
- `list_writable_surface { max_entries, kind }`
- `request_code_context { ..., surface_filter: "writable_only" }`

The immediate recovery use case is a model trying to mutate `Cargo.toml`. After
the denial, the recovery prompt can direct the model to search the writable
surface for an alternate implementation change instead of retrying the manifest
edit.

### Replay/live-branch debugger value

The recent live tool-loop checkpoint demonstrates why replayability matters. A
Direct-Google run attempted a protected `Cargo.toml` edit, received a structured
tool denial, and then terminated with prose instead of finding an allowed source
edit. With durable tool-loop checkpoints, we can:

1. inspect the exact provider response, tool request, denial payload, and terminal
   response;
2. change the recovery language or mutable-surface search tool in the current
   workspace;
3. replay the same checkpoint through the updated tool handling; and
4. branch into a new live continuation to see whether the model trajectory changes
   toward a valid patch or exposes a different blocker.

That turns a one-off live failure into a reproducible debugger fixture for the
hybrid provider/tool loop.

## Someday, maybe

Larger ideas that nobody has planned yet. Kept so that they are not lost, and so that work done now does not rule them out.

### Agent traces and edits as nodes in the code graph

From the owner, 2026-12-31. Link what an agent did to the code it did it to: this tool call read this function, this edit changed
that method, this item was in the context at that time. Together with the history of the code (Cozo's `Validity`) and precise types
and calls, that is a dataset for questions that a text diff cannot answer, up to "a really granular, precise measure of the agent
coding style":

- Was a repair made where the decision is taken, or downstream of it?
- What did the agent read before the edit? Did it open the definition and the callers?
- Does the same condition show up at several callers of one function?
- Does the same function need another repair soon after? Does an instruction change any of this?

**There already:** the tables `conversation_turn`, `tool_call` and `code_edit_proposal` (`crates/ploke-db/src/observability.rs`), all with
history. **Missing:** links from them to code items.

**Hard parts:**

- A renamed or moved item is a new item today, so its history breaks there.
- Whether a repair was good is a judgement and not in the graph. Labelled examples: the reviews of narrow fixes (since 2026-12-31).
- Without types and calls that can be trusted, patterns in the graph mean little. So the graph comes first.

### Import the logs of agents that do not work through ploke

Claude Code writes each session and each sub-agent to a JSONL file (`~/.claude/projects/<project>/`), with every edit (old and new
text), every file read, every command and the time. With the commits of the same time, the states of the code in between could
be rebuilt, read into the graph and linked as above, so the dataset need not wait until agents work inside ploke.

- **Edits by shell command** (`sed`, `perl`, scripts) are only in the log as a command. The result has to come from the next commit or
  the next read of the file.
- **A state between two edits often does not compile.** ploke expects code that does, so perhaps only commits get types and calls.
- **Logs hold private things** (paths, names, perhaps keys). They stay out of Git, and an import needs a filter.
- **Keep the logs.** Those of the work since 2026-12-29 are about 1 GB, on a machine that will be deleted. Save them whole, not only excerpts.

## Shelved

### Structured immutable-surface blocked outcome

A richer outcome such as `BlockedByImmutableSurface { path, intended_change,
rationale }` would be useful evidence, but it is larger than the immediate
recovery slice. Defer until protected-write recovery and mutable-surface search
are proven.

# Repository Guidelines

Behavioral guidelines to reduce common LLM coding mistakes. Merge with project-specific instructions as needed.

**Tradeoff:** These guidelines bias toward caution over speed. For trivial tasks, use judgment.

## Rust version
We are using rust version 2024 in all crates.

## Shared Agent Documents
- When the user asks you to create a new document, you should use the `docs/active/agents` directory, unless directed otherwise.
- Shared agent documents are in `docs/active/agents`
- See `docs/active/agents/readme.md` for naming conventions of files and directories, and further details.
- Current type-resolution handoff docs are indexed at `docs/active/agents/2026-05-10_tt-expr-core_type-resolution-handoff/README.md`; check these before resuming `typed_type_graph` or import/type-resolution work on this branch.

## 1. Think Before Coding

**Don't assume. Don't hide confusion. Surface tradeoffs.**

Before implementing:
- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them - don't pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what's confusing. Ask.

## 2. Simplicity First

**Minimum code that solves the problem. Nothing speculative.**

- No features beyond what was asked.
- No abstractions for single-use code.
- No "flexibility" or "configurability" that wasn't requested.
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

Ask yourself: "Would a senior engineer say this is overcomplicated?" If yes, simplify.

## 3. Surgical Changes

**Touch only what you must. Clean up only your own mess.**

When editing existing code:
- Don't "improve" adjacent code, comments, or formatting.
- Don't refactor things that aren't broken. Code that your change replaces is no such thing: see "Is it there already?".
- Match existing style, even if you'd do it differently.
- If you notice unrelated dead code, mention it - don't delete it.

When your changes create orphans:
- Remove imports/variables/functions that YOUR changes made unused.
- Don't remove pre-existing dead code unless asked.

The test: Every changed line should trace directly to the user's request.

### Is it there already?

Before you add a function or a type, search for code that already answers the same question. Search by what it reads and returns, not only by its name.
- Say in your report what you found, and whether you extend it, replace it, or add another one, and why.
- If you replace it, move its callers and delete it. That is part of the task and not a refactoring.
- If it looks odd or double, look for its reason first (`git log` of the file).

## 4. Goal-Driven Execution

**Define success criteria. Loop until verified.**

Transform tasks into verifiable goals:
- "Add validation" → "Write tests for invalid inputs, then make them pass"
- "Fix the bug" → "Write a test that reproduces it, then make it pass"
- "Refactor X" → "Ensure tests pass before and after"

For multi-step tasks, state a brief plan:
```
1. [Step] → verify: [check]
2. [Step] → verify: [check]
3. [Step] → verify: [check]
```

Strong success criteria let you loop independently. Weak criteria ("make it work") require constant clarification.

---

**These guidelines are working if:** fewer unnecessary changes in diffs, fewer rewrites due to overcomplication, and clarifying questions come before implementation rather than after mistakes.

## Reading Logs
When the user asks you to "check the logs", "read the logs", "look into the logs", or similar:
- use `jq` for `.json` logs
  - make one initial query to see the shape, if the log structure is unfamiliar
  - in follow-up queries, prefer to limit output lines, and focus on the highest-signal log elements
- do not directly check/read/look into `.sqlite` logs or backup databases
- use `rg` for logs of other file types

## Correctness Guardrails
- Do not relax internal correctness, consistency, validation, schema, or import semantics without explicit user approval first.
- If a possible fix would make the system more permissive, tolerate previously invalid states, silently skip expected data, or weaken invariants, stop and ask before implementing it.
- When presenting such a proposal, describe the tradeoff plainly: what invariant would be weakened, what failures would stop surfacing, and what safer alternatives exist.

## Cozo Queries
- Before writing or changing a CozoScript query, read [docs/dependency_details/cozo/time-travel-in-ploke.md](docs/dependency_details/cozo/time-travel-in-ploke.md). Our tables keep history, so a missing `@ 'NOW'` returns deleted rows, and `not *table{.. @ 'NOW'}` panics.

## Backup Fixtures
- Treat backup fixture databases under `tests/backup_dbs/` as schema-coupled fixtures, not as long-term compatibility targets by default.
- When schema changes add, remove, or rename stored relations, prefer regenerating backup fixtures or adding an explicit migration path rather than loosening import behavior.
- Do not make backup import paths silently tolerate missing relations, extra relations, or schema drift unless the user explicitly approves that change.
- If tests fail because a backup fixture predates the current schema, first propose regenerating the fixture backups and only propose permissive loading or migration tooling as explicit alternatives.
- Before changing backup fixtures or tests that depend on them, check [docs/testing/BACKUP_DB_FIXTURES.md](docs/testing/BACKUP_DB_FIXTURES.md) for the current registry, fixture consumers, and regeneration instructions.
- If the fixture review date in [docs/testing/BACKUP_DB_FIXTURES.md](docs/testing/BACKUP_DB_FIXTURES.md) is more than 7 days old, remind the user and ask whether they want to start a fixture review now before making more backup-fixture changes.

## Test Execution
- Run tests yourself. Give a whole suite or another long run to a sub-agent only if you have independent work to do meanwhile.
- Keep long output out of the conversation, but never filter so that a failure disappears: `rg E0` shows only compiler errors, and a failed test then looks like a passed one. For a large run, write the output to a file and print the lines with `FAILED`, `panicked`, `error` and `test result`.

### Fail-until-impl (strict tests)
- Do not use tautological assertions (`is_ok() || is_err()`, match arms that accept both outcomes with no further checks).
- For behavior tests that require real output, do not add `Err` branches that pass on placeholder or "not yet implemented" messages; assert success with `expect`/`unwrap` on `Ok` and real invariants, or use intentional negative tests with `assert!(result.is_err())` plus concrete error expectations.
- Prefer exercising production entrypoints (`Command::execute`, executor paths) rather than failing only inside the test with `todo!()`.
- Until implementation exists, failure may be a panic from `todo!()` in the code under test or an `expect` on `Ok` that is not yet satisfied; do not paper over that with stub-tolerant matches.

## Project Structure & Module Organization
This is a Rust workspace. User-facing application code is in `crates/ploke-tui`, the workspace default member. Supporting crates live under `crates/`, including ingest/parsing crates in `crates/ingest/`, graph and records crates such as `crates/ploke-tree` and `crates/ploke-records`, and internal tooling in `crates/ploke-eval` and `crates/ploke-protocol`. Procedural macros are under `proc_macros/`. Integration fixtures, malformed crates, backup DBs, and workspace test inputs live under `tests/`, `fixtures/`, and `fixture_test_crate/`. Durable design notes and active work records are in `docs/`; static images are in `assets/`.

## Build, Test, and Development Commands
- `cargo build` builds the default member, currently `ploke-tui`.
- `cargo run -p ploke-tui` runs the terminal UI locally.
- `cargo check --workspace --message-format=short` checks all workspace crates quickly.
- `cargo test --workspace --no-fail-fast` runs the full workspace test suite.
- `cargo test -p ploke-tui` runs focused TUI tests.
- `cargo xtask verify-fixtures` verifies required local test assets before costly fixture-backed tests.
- `cargo fmt --all` formats all Rust code.
- `cargo clippy --all-targets -- -D warnings 2>&1 | tail -n 40`

## Coding Style & Naming Conventions
Use Rust 2024 with the workspace Rust version from `Cargo.toml`. Follow standard Rust naming: `snake_case` for functions/modules, `PascalCase` for types and traits, and `SCREAMING_SNAKE_CASE` for constants. Prefer typed boundaries, structured errors, and focused modules that match existing crate layout. Run `cargo fmt --all` before handing off code.

Hard variable/field naming rule: do not name variables or fields with more than three semantic parts. Three is an upper bound, not a goal. If a proposed name needs four or more parts, encode the relationship structurally with a typed carrier, nested field, enum variant, or typestate parameter instead of flattening it into a descriptive name. Prefer shapes like `Runtime<Successor> { id }`, `Selection { chosen }`, or `SelectedChild { node }` over names like `selected_candidate_membership_id` or `selected_child_node_id`.

## Testing Guidelines
Place unit tests beside the code they cover and integration tests under each crate’s `tests/` directory. Fixture-backed tests should declare their asset requirements through `xtask` when practical. Gate live provider or network tests behind existing feature flags such as `live_api_tests` or explicit ignored tests, and document required environment variables in the test or nearby README.

## Commit & Pull Request Guidelines
Recent history uses short imperative subjects and occasional Conventional Commit prefixes, for example `Fix headless TUI timeout-after-apply admission`, `test: add live google harness coverage`, and `docs: log workflow order incident`. Keep commits scoped and describe behavior, not just files. PRs should include a concise summary, linked issue or task when relevant, test evidence with exact commands, and screenshots or recordings for visible UI changes.

## Agent-Specific Instructions
Follow the most specific `AGENTS.md` in scope; for example, work inside `crates/ploke-tui` must also follow `crates/ploke-tui/AGENTS.md`. Do not edit generated fixtures, backup DBs, or active run artifacts unless the task explicitly asks for it.

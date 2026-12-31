# Working on ploke

## What it is for

ploke reads Rust code into a graph of items, types and calls, stored in Cozo. Agents use the graph to find code. In time a loop of agents will change ploke itself, unattended, for many generations. A deny list of low-level functions, such as starting processes or writing to disk, will be checked against
the graph before a changed ploke is compiled.

So a wrong link is worse than a missing one, and a missing one still counts: a call we cannot resolve may reach anything. Nobody uses ploke yet. Large rework is cheap now, and old databases need no care.

## rustc is the reference

For what an answer should be, follow stable rustc and Cargo. Read their source or manual before designing or repairing; do not guess. ploke may compute the answer in another way: files are parsed in parallel on purpose.

Code that does not compile is out of scope for now.

## Changes

The right size of a repair is the smallest change that repairs the rule that was wrong, not the reported case. A condition that rustc does not have is a sign of an exception. For a wrong or missing answer in names, types, impls or calls, use the skill `fix-wrong-answer`.

Leave code alone that has nothing to do with the task. Mention what you find there.

Make mistakes impossible through types and errors, not through checks that callers must remember. No "unknown" nodes, no silent defaults, no dropped values.

Before you build something larger than a small repair, write down two real alternatives and why this one. Ask what work is thrown away, and whether the cost follows the size of the edit or of the whole crate.

Names of variables and fields have at most three parts. Where a fourth is needed, use a type or a nested field: `Selection { chosen }`, not `selected_candidate_membership_id`.

## Ask the owner first

- before anything that makes a check, an import or the schema accept more than today. Say which invariant gets weaker, which failures would no longer show, and what the safer way is;
- before changing how IDs are made, or how a rescan finds what changed;
- before a new dependency, a live model call, or deleting tests, documents or data that you did not make;
- when two readings of the task lead to clearly different work.

Decide the rest yourself and say what you decided.

## Tests

- A failing test first, then the repair. Add a second case of another form than the reported one.
- Assert values, not counts, and never accept both `Ok` and `Err`. A test that expects an error names the error.
- Use the functions the app uses, not only helpers of the test.
- Unit tests stand beside the code, integration tests in the one test program of the crate. Live tests are behind `live_api_tests`.
- Compare failures with the known ones by name, not by number.

## Building

- `cargo test -p <crate>` for one crate. For several crates, name all of them in one command.
- `cargo check --workspace --all-targets --message-format=short` before you hand over, and `cargo fmt --all`.
- If you filter the output of tests, keep the lines with `FAILED`, `panicked`, `error` and `test result`.
- Leave incremental compilation on. If the disk gets full, run `cargo xtask clean-target`. It keeps what is in use. Do not run `cargo clean`: building the libraries again takes far longer.
- Give a long run to a sub-agent if you have other work meanwhile.

## Database and fixtures

- Before writing a CozoScript query, read `docs/dependency_details/cozo/time-travel-in-ploke.md`. Tables keep history: without `@ 'NOW'` a query returns deleted rows, and `not *table{.. @ 'NOW'}` panics.
- Databases under `tests/backup_dbs/` belong to one schema. After a change of the schema make them again, as `docs/testing/BACKUP_DB_FIXTURES.md` says. Never make the import accept an old one.
- Do not edit fixtures or files of a run by hand, and do not open `.sqlite` logs.

## Documents

New documents go to `docs/active/agents`, named as its `readme.md` says. Many older documents were written in a hurry and are wrong in places: check a claim against the code before you rely on it.

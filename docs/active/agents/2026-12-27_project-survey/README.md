# Project survey

Started 2026-12-27 on branch `nomon/project-survey`, from `feature/ploke-loop` at `8d91f2074`.

Goal: replace unreliable documentation with a short set of documents that describe
what the project does today, then use them to set priorities.

- [TASKS.md](TASKS.md): task list and progress log. Start here.
- [status.md](status.md): what works today, by area.
- [crate-map.md](crate-map.md): how the crates depend on each other.
- [test-baseline.md](test-baseline.md): what passes, what fails and why.
- [parser-corpus.md](parser-corpus.md): parser results on 936 published crates.
- [findings.md](findings.md): problems found along the way, with evidence.

## Rules for this survey

- Code and command output are evidence. Existing docs are claims to check.
- The evalnomicon book and the `prototype1_state` doc comments are the best record
  of intent. They are still checked against code before being repeated as fact.
- Bugs are logged, not fixed, until priorities are agreed.
- No live model calls. Anything that needs one is marked untested.

## Status words

| Status | Meaning |
|---|---|
| works | Ran it, or its tests exercise the real path and pass |
| partly works | Works with named gaps |
| broken | Ran it and it fails |
| untested | Not exercised yet, or needs a live model |
| unused | Nothing reaches it from a binary or another crate |

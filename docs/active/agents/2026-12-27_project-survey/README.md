# Project survey

Started 2026-12-27 on branch `nomon/project-survey`, from `feature/ploke-loop` at `8d91f2074`.

Goal: replace unreliable documentation with a short set of documents that describe
what the project does today, then use them to set priorities.

- [working-definition.md](working-definition.md): what `syn_parser` and the code graph are for (draft for the owner).
- [TASKS.md](TASKS.md): task list and progress log. Start here.
- [status.md](status.md): what works today, by area.
- [crate-map.md](crate-map.md): how the crates depend on each other.
- [test-baseline.md](test-baseline.md): what passes, what fails and why.
- [parser-corpus.md](parser-corpus.md): parser results on 936 published crates.
- [rustc-comparison.md](rustc-comparison.md): which items ploke has and lacks compared with rustc, for 12 crates, and why.
- [merge-values.md](merge-values.md): which values the tests compare at each stage, and how signatures and links differ from rustc.
- [merge-reach.md](merge-reach.md): what the answers about links between packages cost in tools and search.
- [merge-seams.md](merge-seams.md): do the merged parts work together, and what stable rustc refuses that ploke accepted.
- [ingestion.md](ingestion.md): guide to ingestion and the data model: how it works, the rules, what depends on them, what was deliberate. Read before changing them.
- [item-identity.md](item-identity.md): how items are identified, owned, stored and looked up (for the owner to check).
- [compilation-model.md](compilation-model.md): why targets, `cfg` and macros are one problem.
- [ingestion-design.md](ingestion-design.md): proposal for how ingestion should decide what exists (for the owner).
- [decisions.md](decisions.md): the ingestion questions being discussed with the owner, one at a time.
- [test-triage.md](test-triage.md): what to do with the disabled `syn_parser` tests.
- [eval-storage.md](eval-storage.md): what `ploke-eval` stores and who reads it.
- [improvement-loop.md](improvement-loop.md): how the loop runs, and which design claims hold.
- [ui-performance.md](ui-performance.md): why the UIs are slow.
- [priorities.md](priorities.md): proposed order of work.
- [design-macro-expansion.md](design-macro-expansion.md), [design-call-graph.md](design-call-graph.md), [design-parser-as-checker.md](design-parser-as-checker.md):
  proposals of 2026-12-28, not built, each with questions for the owner
- [test-targets.md](test-targets.md): how tests, examples and benches are indexed. Built on 2026-12-28; the questions for the owner are open.
- [design-history.md](design-history.md): what was decided, tried and dropped, with sources. Read before proposing a design.
- [stale-docs.md](stale-docs.md): old documents proposed for removal.
- [findings.md](findings.md): problems found along the way, with evidence.

## Rules for this survey

- Code and command output are evidence. Existing docs are claims to check.
- The evalnomicon book and the `prototype1_state` doc comments are the best record
  of intent. They are still checked against code before being repeated as fact.
- Bugs are logged, not fixed, until priorities are agreed. F23 was fixed by agreement.
- No live model calls. Anything that needs one is marked untested.

## Status words

| Status | Meaning |
|---|---|
| works | Ran it, or its tests exercise the real path and pass |
| partly works | Works with named gaps |
| broken | Ran it and it fails |
| untested | Not exercised yet, or needs a live model |
| unused | Nothing reaches it from a binary or another crate |

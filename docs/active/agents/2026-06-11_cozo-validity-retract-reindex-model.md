# Cozo Validity / Retract / Reindex Mental Model (DRAFT)

- **Date:** 2026-06-11
- **Branch:** `feat/embedding-key-tracking-hash` (HEAD `6f1bf388`)
- **Status:** DRAFT mental-model / review. Each claim is tagged **[VERIFIED]** (proved by code read + executed probe/test in this worktree) or **[INFERRED]** (consistent with evidence but not directly reproduced).
- **Related:**
  - bug report `docs/active/bugs/2026-06-11-cozo-reindex-validity-after-embed-retract.md`
  - walkthrough `docs/active/agents/2026-06-02_prototype1-state-loop-walkthrough/README.md`
  - fix commits in HEAD: `79923b63`, `8e448db4`, `04c0d254`

## UPDATE 2026-06-11 (late) — panic REPRODUCED on the real snapshot path; cache-plan trigger [VERIFIED]

The owner was right: the prior "fix present in HEAD, can't reproduce" conclusion was a
**green-on-the-wrong-path** result. The final live gate
(`p1-contentkey-gate-final-20260611-224900`, log `ploke_eval_20260611_225019_990212.log`)
hit `Expected Uuid, found Validity { ... retracted: ... }` at HEAD `6f1bf388` **with all
fix commits present**, during the **post-patch reindex** ("Starting indexing with 34
unembedded nodes", `indexer/mod.rs:563`) over a **restored cached starting-db snapshot**
(`~/.ploke-eval/cache/starting-dbs/a5f6eb16…sqlite`, codestral set, created Jun 8).

**Deterministic reproduction (real path):**
`crates/ploke-db/src/multi_embedding/db_ext.rs::snapshot_retract_reindex_finalization_no_validity_panic`
restores that snapshot and calls the production `Database::get_rel_with_cursor` per primary
node type. **Only `Function` errors** with the exact signature; all other types pass. The
retracted-row timestamp in the panic (`Reverse(1780977062383164)` ≈ Jun 8) is **baked into
the snapshot**, not produced by the test's retract.

**The real trigger is a cozo query-plan-cache effect, not a missing `@ 'NOW'`:**
- Running the *byte-identical* `get_rel_with_cursor` script + params via `run_script`
  **once** returns OK (64 rows). Running the **same text a second time** in the same
  process returns the Validity error. (Proven: an in-function re-exec of the identical
  script returns OK immediately before the real run returns ERR.)
- A hand-built copy of the same query with *different whitespace* always passes — different
  script text ⇒ fresh plan-cache key ⇒ compiled fresh ⇒ OK.
- So: the **first** compilation of a given script text plans correctly; a **cached** plan
  for the same text, over temporal data containing retracted rows, can route a `Validity`
  key column into a `Uuid` output slot. The live loop calls `get_rel_with_cursor`
  repeatedly (`next_batch`), so it hits the cached (bad) plan — which is why fresh-parse and
  isolated single-shot probes never reproduced it.

**Relationship between the two errors:** the `Cannot find requested stored relation
'node_content_key'` error and the Validity panic are **independent and sequential**, not
masking the same fault. On a pre-content-key snapshot, a reindex that runs *before* any
re-parse hits the missing-relation error first (dense-seed-on-restore). In the live loop the
post-patch **re-parse creates+populates `node_content_key`** (via `insert_node_content_key`)
*before* the reindex, so the missing-relation error never surfaces and the Validity panic
fires instead. The gate's log shows exactly this: no missing-relation error, Validity panic
during post-patch reindex.

**Consequence:** the committed value-binding fix (§7) is correct and necessary but **not
sufficient** — it did not cover the shape that still trips on `function`.

### FINAL VERIFIED ROOT CAUSE (corrects the cache hypothesis above) [VERIFIED]

Deeper bisection (column-level inspection of the returned rows, not just Ok/Err of
`run_script`) showed the cozo query **succeeds**; the `Expected Uuid, found Validity` error is
raised by **`QueryResult::to_embedding_nodes()`** (`crates/ploke-db/src/result/mod.rs`) when
`row.get::<Uuid>(...)` reads a column that cozo filled with a `Validity`. The offending column
is **`content_key`** (col 7), and the leaked `Validity` timestamps match the **`function`
relation's retracted `at`** rows.

`get_rel_with_cursor` carried `content_key` as an output column of the big temporal join, with
two batch rules: one binding `content_key @ 'NOW'` from `node_content_key`, and one defaulting
`content_key = null` for nodes with no key. Over snapshot history with retracted rows, cozo
coerces a `Validity` into that `content_key` column — and it does so for **every** row when
`node_content_key` is empty/sparse (the stale-snapshot + dense-seed-on-restore case the gate
hit). Neither moving temporal reads into derived `live_*` rules nor swapping the `null` literal
for a nil-UUID sentinel removed the leak: the `content_key` column of *that join* is
intrinsically poisoned. The plan-sensitivity observed earlier (1st-run OK / 2nd-run ERR,
whitespace-dependent) was a symptom of this same coercion under different cozo query plans.

**This is why only `Function` failed in the replay:** `function` is the relation whose
retracted-row history was rich enough for cozo to route its `at` into `content_key`; other
primary relations did not (on this snapshot).

### THE FIX (verified fail-before → pass-after on the real snapshot path) [VERIFIED]

1. **Remove `content_key` from the `get_rel_with_cursor` join entirely.** The batch query now
   returns 8 columns (no `content_key`), built only from derived `live_module` / `live_file_mod`
   / `needs_embedding` rules (each binds a value under `@ 'NOW'`, projecting no `at`).
2. **Fetch content keys in a separate, simple single-relation query**
   (`?[node_id, content_key] := *node_content_key { node_id, content_key @ 'NOW' }`) and merge
   them onto the `EmbeddingData` rows in Rust. A simple single-relation `value @ 'NOW'` read is
   the blessed pattern (same shape as `vector @ 'NOW'`) and does not coerce. A **missing**
   `node_content_key` relation is propagated as an error (non-permissive), not swallowed.
3. **Fix B (restore guard):** `Database::create_new_backup_default` / `create_new_backup` now
   call `ensure_node_content_key_relation` so a snapshot predating the relation cannot hard-crash
   the dense-seed reindex. Restored nodes simply have no known content key until a re-parse
   populates it (embed fresh; no silent skipping).

Evidence: `snapshot_retract_reindex_finalization_no_validity_panic` over the gate's real
snapshot (`a5f6eb16…sqlite`) **fails-before** (`Expected Uuid, found Validity { … retracted }`
on `get_rel_with_cursor(Function)`) and **passes-after** the fix, across an 8× stress loop over
all primary node types. Content-key reuse regression test
`reindex_after_retract_recomputes_changed_reuses_unchanged` still passes; full `ploke-db` lib
suite (105 tests) green.

## 0. TL;DR (true root cause)

The panic `Expected Uuid, found Validity { retracted: true }` came from re-index /
finalization Cozo queries that matched a **temporal embedding relation binding only
its *key* columns** (`node_id`, `embedding_set_id`) **and never binding a *value*
column** (`vector`), e.g.

```
has_embedding[id] := *embed_rel { node_id: id, embedding_set_id: set_id @ 'NOW' }
```

When such a relation has retracted rows, the safe access pattern is to **bind a value
column under `@ 'NOW'`** (`vector @ 'NOW'`). The committed fix does exactly that and,
for negated atoms (cozo forbids `@ 'NOW'` on a value field inside a negated stored
atom), derives a `has_live_embedding[id] := *embed_rel{ node_id: id, vector @ 'NOW' }`
rule and negates that instead. This is a **correctness hardening**, not a permissive
relaxation: it makes the queries read only *live* rows and excludes retracted ones.

**Honest caveat (important):** I could **not** reproduce the exact
`Expected Uuid, found Validity` panic in any unit/integration/probe harness on
*fresh-parse* data — not even by restoring the original buggy `has_embedding`
binding. The panic is **data-shape dependent on the snapshot-loaded SQLite temporal
history** that the real loop restores (see §6). So the model below is corroborated by
the fix, the commit messages, the stat-bug repro, and Cozo semantics probes, but the
*exact panic* is only decisively provable on the live snapshot path.

## 1. What the prototype1 loop does (Phase 1) [VERIFIED by walkthrough read]

A live `ploke-eval loop prototype1-state` run is a state-transition system over
self-editing artifacts. End to end:

1. **Setup/admission:** a campaign + run-profile (model/provider/route) is admitted;
   a parent-identity commit witnesses the run.
2. **Baseline eval:** for each benchmark instance, restore a starting code-graph DB
   (from a cached SQLite snapshot), run the agent turn (RAG context → LLM → tool calls
   → patch), and produce eval artifacts.
3. **Patch / self-edit:** the model edits files; the loop applies the edit.
4. **Scan-for-change → retract → re-parse → re-index:** the edited file's old graph
   rows and embeddings are retracted, the file is re-parsed, new node rows are
   asserted, and the embedding index is brought back up to date (the **finalization /
   re-index** step). Content-key reuse lets unchanged content reuse cached vectors.
5. **Protocol / adjudication / closure:** tool-call segmentation + reviews + MBE/oracle
   evidence gate whether a transition is admitted; closure-state tracks progress.

The crash lived in step 4's re-index finalization queries.

## 2. Cozo temporal / Validity semantics (cozo 0.7.6) [VERIFIED by probe]

Probe: `crates/ploke-db/src/multi_embedding/db_ext.rs::probe_cozo_validity_match_without_now`
(temporary scaffolding; reverted from committed code). Relation
`probe_rel { id: Uuid, at: Validity => name: String }`, one live row + one
asserted-then-retracted row.

- A **bare match without `@ 'NOW'`** returns **both** asserted and retracted historical
  rows and does **not** raise a type error: `?[id] := *probe_rel{ id }` → 2 rows
  (incl. retracted). **[VERIFIED]** — so "missing `@ 'NOW'`" by itself is not the
  panic; it just over-returns history.
- `@ 'NOW'` performs a time-travel scan and returns only the row live at NOW:
  `?[id,name] := *probe_rel{ id, name @ 'NOW' }` → 1 row. **[VERIFIED]**
- `@ 'NOW'` on a value column with the key also bound works fine even with retracted
  rows present. **[VERIFIED]**
- On a faithful 2-key embedding shape
  `emb_probe { node_id: Uuid, embedding_set_id: Int, at: Validity => vector: <F32;4> }`
  with a retracted row, **all** of these returned correct results with **no panic** in
  isolation: key-only `@ 'NOW'`, two-keys-with-`@`-on-second-key (the original crash
  shape), and value-bound `@ 'NOW'`. **[VERIFIED]** This is why isolated repros are
  insufficient.

**Model:** Validity is part of the relation key. A match projects the columns you
name; `@ 'NOW'` anchors the temporal scan. The Validity→Uuid coercion happens when the
query's column projection lets a `Validity` value land in a slot the downstream rule
treats as a `Uuid`. In simple data the planner avoids this; under the snapshot's
accumulated multi-version history it does not (§6, **[INFERRED]**).

## 3. Schema / shape of the relations [VERIFIED by code read]

- **Embedding vector relation** (per active set, name like `embedding_<hash>`):
  keys `[node_id: Uuid, embedding_set_id: Int, at: Validity]`, value `vector: <F32; N>`.
  Confirmed by `set_embeddings_rule`: `*{rel}{ node_id, embedding_set_id, vector @ 'NOW' }`.
- **`node_content_key`** (`crates/ingest/ploke-transform/src/schema/meta.rs`):
  keys `[node_id: Uuid, at: Validity]`, value `content_key: Uuid`. Temporal; written by
  `insert_node_content_key` when a parser supplies a key.
- **Primary node relations** (`function`, `struct`, ...): key `[id: Uuid, at: Validity]`
  plus value columns (`name`, `tracking_hash`, `span`, ...). Temporal.

Bindings are **named** (`{ node_id: id, ... }`), so column *order* in the script does
not matter; what matters is **which columns are bound** and **which carries `@ 'NOW'`**.
The earlier "reorder fields" fix (`79923b63`) was therefore not the real lever; the
real lever is **binding a value column** (`8e448db4`/`04c0d254`).

## 4. Retraction contract [VERIFIED by code read]

- `retract_embedded_files(file_mod_id, node_ty)` (`ploke-db/src/database.rs`): writes
  `at = 'RETRACT'` rows into the embedding vector relation for embedded primary nodes
  under the file module. Post-state: the relation contains both the old `ASSERT` rows
  and the new `RETRACT` rows; a `@ 'NOW'` value-bound match sees neither (row is dead).
- `retract_file_descendants`: retracts primary node rows + embeddings + BM25 meta for a
  changed file's descendants. **Does not** retract `node_content_key` rows — old
  content-key rows for replaced node ids remain (orphaned but harmless; content-key
  reuse is keyed by content, and finalization reads `content_key @ 'NOW'` by node id).
- Net: after a real edit cycle the embedding relation legitimately contains retracted
  rows, which is exactly the condition the finalization queries must tolerate.

## 5. Reindex orchestration / which query crashed [VERIFIED for path; INFERRED for trigger]

Post-patch path (real loop): edit → `rescan_for_changes` → `scan_for_change_target`
→ `retract_file_descendants` → `transform_parsed_graph` (re-assert new rows) →
`retract_embedded_files` → emit `ReIndex` → `IndexerTask::index_workspace`
→ `next_batch` (`get_rel_with_cursor`) / finalization stat queries
(`count_complete_embeddings`, `count_unembedded_nonfiles`, `count_pending_embeddings`).

The crash log placed the panic at `indexing.rs:200` during this finalization. The
queries there bound the temporal embedding relation by `node_id` only (no `vector`),
matching the root-cause shape in §0.

## 6. Why fresh-parse repros don't crash (the gap) [INFERRED]

Fresh-parse fixtures (`setup_db_full_multi_embedding`) build an in-memory DB with at
most one assert (+ optional one retract) per row. The real loop **restores a SQLite
snapshot** (`load_cached_starting_db` → `create_new_backup_default`) carrying the full
temporal history of prior re-parse/re-embed cycles — potentially many interleaved
assert/retract versions per `node_id`. The Validity→Uuid coercion appears to require
that richer multi-version history. This matches the owner's observation that every
prior proof "passed while not exercising the real failing path."

## 7. The fix (already in HEAD) [VERIFIED present + tested]

Three commits, all ancestors of HEAD `6f1bf388`:

- `79923b63` — reordered field bindings + moved `@ 'NOW'` (necessary scaffolding, not
  the real lever; named bindings make order irrelevant).
- `8e448db4` — **bind `vector @ 'NOW'`** in `has_embedding` (read-side fix).
- `04c0d254` — **whole-class fix**: every finalization/anti-join query now reads only
  live embeddings. For negated atoms it derives
  `has_live_embedding[id] := *embed_rel{ node_id: id, vector @ 'NOW' }` and negates the
  derived rule (cozo rejects `@ 'NOW'` on a value field inside a negated stored atom).
  Also fixes `count_complete_embeddings` in `database.rs`
  (`embedded_node[id] := desc[id], *embed_rel{ node_id: id, vector @ 'NOW' }`).

**Guardrail check:** the fix is stricter, not more permissive — it excludes retracted
rows from "embedded" counts and re-marks retracted nodes as pending. No invariant was
weakened.

## 8. Reproduction evidence (Phase 3) [VERIFIED]

Real-path gate test
`crates/ingest/ploke-embed/src/indexer/unit_tests.rs::reindex_after_retract_recomputes_changed_reuses_unchanged`
drives the genuine indexer + `retract_embedded_files` + finalization stat queries.

- **Pass-after (HEAD):** test passes (`1 passed`).
- **Fail-before (pre-fix `db_ext.rs`+`database.rs` from `671881a0`):** test **fails**
  at `cold seed should record complete embeddings` — `count_complete_embeddings`
  returns **0** because the pre-fix stat query bound `node_id` without `vector`. This
  reproduces the **stat-reports-0 half** of the regression on the real path.
- **Could not reproduce the exact panic:** restoring only the original buggy
  `has_embedding` binding (`{ node_id: id, embedding_set_id: set_id @ 'NOW' }`) in
  `get_rel_with_cursor` still **passed** on fresh-parse fixture data. The
  `Expected Uuid, found Validity` signature needs snapshot data (§6).

## 9. Live validation (Phase 5) [VERIFIED]

- **Live OpenRouter content-key e2e** `live_content_keyed_embedding_reuse_end_to_end`
  (`--features live_api_tests --ignored`, real provider) **passed**, including
  **Criterion 4: retract(3→0) + reindex(→3) completed with no Cozo Validity panic**,
  plus cross-worktree cache reuse, single-embed-on-edit, and dense retrieval. This
  exercises the real production indexer + content cache + `retract_embedded_files` +
  finalization stat path against the live embedding provider. Binary/test built at HEAD.

## 10. NEW BLOCKER — snapshot schema drift on `node_content_key` [VERIFIED]

A deterministic historical replay over a **real cached starting-db snapshot**
(`crates/ploke-db/src/multi_embedding/db_ext.rs::snapshot_retract_reindex_finalization_no_validity_panic`,
env-gated on `PLOKE_REPLAY_SNAPSHOT`) surfaced a different, currently-live failure:

```
Error: Cannot find requested stored relation 'node_content_key'
```

Cause: **every cached snapshot under `~/.ploke-eval/cache/starting-dbs/` predates the
`node_content_key` relation** (newest `.sqlite` is Jun 9; the content-key feature is
newer on this branch). `ensure_node_content_key_relation` is called **only** from
`insert_node_content_key` (fresh parse/transform). The restore + dense-seed path
(`create_new_backup_default` → `run_cache_aware_workspace_index` → `get_rel_with_cursor`,
which references `*node_content_key`) **never creates the relation**, so the fixed
finalization query fails on a stale snapshot.

Impact: this **blocks the requested dense-seed live loop**
(`PLOKE_EVAL_HEADLESS_DENSE_SEED=1`) on any pre-content-key snapshot, and is the more
likely current failure surface than the original Validity panic. It is independent of
the Validity fix.

**Guardrail decision required (do not fix silently — AGENTS.md backup-fixture rules):**
- Option A (preferred per AGENTS.md): regenerate the starting-db snapshots on this
  branch so they contain `node_content_key`.
- Option B (explicit migration): ensure an empty `node_content_key` relation on restore
  (non-permissive: restored nodes simply have no known content key → embed fresh).
- Option C (rejected): make the finalization query tolerate the missing relation —
  this weakens behavior and is disallowed without explicit approval.

## 11. Status / open items

- Model: built and corroborated. The **value-binding** invariant is the true fix class
  and is in HEAD.
- Exact `Expected Uuid, found Validity` panic: **not reproducible** in any
  fresh-parse/synthetic/real-snapshot harness available here (snapshots predate the
  content-key schema, and fresh-parse data does not trigger the planner coercion even
  with the original buggy binding). The Validity fix is sound hardening regardless.
- Fresh dense-seed live loop: **blocked** by §10 snapshot drift pending owner decision.
- The abandoned campaign `p1-contentkey-gate-final-20260611-224900` "loaded cached
  starting db snapshot and **skipped reindexing**", so it does **not** itself prove the
  panic; preserved as evidence only.

## 12. Test artifacts / cleanup

- Kept (committed): `snapshot_retract_reindex_finalization_no_validity_panic`
  (`#[ignore]`, env-gated historical replay over a real snapshot).
- Temporary `probe_*` scaffolding tests added to `db_ext.rs` during this investigation were reverted;
their findings are captured in §2. Do not re-commit them.

## 13. 2026-06-12 — REAL-PATH live re-run: Validity FIXED, but a NEW Cozo panic surfaces [VERIFIED]

Ran a fresh, cost-bounded prototype1 loop **through the real gate path** that the
abandoned `p1-contentkey-gate-final-20260611-224900` campaign used:

- Campaign `p1-contentkey-fix-verify-20260612`, instance `BurntSushi__ripgrep-2295`,
  model `google/gemini-3.5-flash` via OpenRouter; binary built at HEAD (with the
  content-key decoupling + Fix B commits).
- `PLOKE_EVAL_HEADLESS_DENSE_SEED=1 PLOKE_EVAL_HEADLESS_DENSE_RAG=hybrid`.
- Confirmed the loop **took the restore path** (not fresh parse):
  `runner phase: restoring cached starting db snapshot snapshot=.../starting-dbs/a5f6eb16…`,
  `cached starting db present, skipping indexing`,
  `workspace already fully embedded; dense seed content cache is ready`.

### What happened (fail-before, real path)

1. The original **`Expected Uuid, found Validity { retracted: true }`** panic **did NOT
   occur** — `rg` of the full run log shows **zero** occurrences. The content-key
   decoupling fix (§"THE FIX") holds on the real restore path. **Validity panic: FIXED.**
2. A **different** Cozo panic surfaced during the post-patch reindex, on **worker
   threads**, then poisoned the in-memory store:

   ```
   thread '<unnamed>' panicked at cozo-0.7.6/src/query/ra.rs:728:37:
   index out of bounds: the len is 3 but the index is 3
   thread 'tokio-rt-worker' / 'main' panicked at cozo-0.7.6/src/storage/mem.rs:53:42:
   called `Result::unwrap()` on an `Err` value: PoisonError { .. }
   ```

   `ra.rs:728` is `ReorderRA::iter` (`old[*i]` where a reorder index of 3 exceeds a
   3-element tuple). The 3-column relation is **`live_file_mod[owner_id, file_path,
   namespace]`** in the `get_rel_with_cursor` join. This is a Cozo 0.7.6 query-planner
   **column-reorder/arity** bug — same *class* as the Validity coercion (planner
   mishandling a complex join over temporal history), different *symptom*. The
   `mem.rs:53` `PoisonError`s are downstream of the worker-thread panic, not independent.

### Relationship between the two errors (per mandate)

- `Cannot find requested stored relation 'node_content_key'` (§10) and the
  `ReorderRA` panic are **independent**. Fix B (`ensure_node_content_key_relation` on
  restore) means the missing-relation error no longer precedes/masks anything: the
  restore now provisions `node_content_key`, the reindex proceeds, and *then* the
  planner reorder panic fires. So Fix B was necessary but **not sufficient**.

### Why the existing replay test is GREEN ON THE WRONG PATH (again)

`snapshot_retract_reindex_finalization_no_validity_panic` restores the **same**
`a5f6eb16` snapshot and stresses `get_rel_with_cursor` 8× per type — and **passes**.
The difference vs the live path: the test **retracts only**; it never **re-parses**.
The live loop, before reindex, runs `apply_semantic_edit` which **re-ingests the edited
file(s)** (two edits in this run: `efc2e880…`, `75387aea…`; `Non-unique node id`
warnings from `app_state/database.rs:1704`). Each re-parse asserts **new function node
ids + new `Contains` syntax_edges** and additional temporal `module`/`file_mod`
versions. That accumulated multi-version temporal history expands the recursive
`ancestor` set and changes the join plan — which is what trips `ReorderRA`. A
retract-only replay cannot create that state, and re-asserting `module`/`file_mod` rows
in a unit test does **not** reproduce it either, because the derived `live_*` rules read
`@ 'NOW'` (latest version only) and dedupe the doubled rows.

**Conclusion:** a faithful deterministic repro must drive the **production re-parse +
merge** path (ploke-tui `app_state::database` update / ploke-embed indexer re-ingest)
over a restored snapshot, then run reindex — it cannot live as a pure ploke-db unit
test over the snapshot alone.

### Honest goal status

- **NOT achieved.** The real-path live loop is **not green**: it panics in the
  post-patch reindex (`ReorderRA`) and poisons the store.
- Verified gains this turn: (a) the Validity panic is gone on the real restore path;
  (b) Fix B is exercised on the real path; (c) the true remaining blocker is a *distinct*
  Cozo planner reorder bug, with a precise trigger localized.

### Next step (for the fix iteration)

1. Build a faithful integration repro: restore `a5f6eb16` → drive the production
   re-parse/merge of an edited file (real `apply_semantic_edit`/indexer path, not a
   ploke-db `:put` simulation) → run reindex → assert no `ReorderRA`/Poison panic.
   Capture a `RUST_BACKTRACE=full` worker-thread backtrace to confirm the exact rule.
2. Fix by **rewriting `get_rel_with_cursor` to avoid the planner reorder path** — most
   likely by eliminating the recursive-`ancestor` × multi-column `live_file_mod` join
   shape that Cozo 0.7.6 mis-reorders (e.g. resolve module→file_path/namespace via a
   pre-materialized single-relation lookup, mirroring the content-key decoupling), WITHOUT
   weakening correctness (AGENTS.md guardrails). Do **not** make queries tolerate missing
   data.
3. Prove fail-before/pass-after on the integration repro, then re-run the bounded
   dense-seed prototype1 loop and require a no-panic post-patch reindex before claiming
   the goal.

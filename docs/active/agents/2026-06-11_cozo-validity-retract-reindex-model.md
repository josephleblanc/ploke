# Cozo Validity / Retract / Reindex Mental Model (DRAFT)

- **Date:** 2026-06-11
- **Branch:** `feat/embedding-key-tracking-hash` (HEAD `6f1bf388`)
- **Status:** DRAFT mental-model / review. Each claim is tagged **[VERIFIED]** (proved by code read + executed probe/test in this worktree) or **[INFERRED]** (consistent with evidence but not directly reproduced).
- **Related:**
  - bug report `docs/active/bugs/2026-06-11-cozo-reindex-validity-after-embed-retract.md`
  - walkthrough `docs/active/agents/2026-06-02_prototype1-state-loop-walkthrough/README.md`
  - fix commits in HEAD: `79923b63`, `8e448db4`, `04c0d254`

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

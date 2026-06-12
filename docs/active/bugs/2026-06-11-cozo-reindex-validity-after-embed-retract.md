# Cozo re-index panic after embed retract (content-key gate)

## Blocker

Merge gate campaign `p1-contentkey-gate-20260611-151529` failed during post-patch re-index.

## Broken contract

`get_rel_with_cursor` / `get_pending_test` must query pending embed nodes after file edits retract embeddings and `node_content_key` rows without Cozo binding retracted validity as `Uuid`.

## Evidence

- Log: `~/.ploke-eval/logs/ploke_eval_20260611_151710_757044.log`
- After `retract_embedded_files` on patched `dir.rs`, indexer error:
  `Expected Uuid, found Validity { retracted: true }`
- Starting-db snapshot bypass skipped initial cache-aware indexing; no `content_embed_cache.cozo.sqlite` on that path.

## Disposition

**Abandon-and-restart** — campaign `p1-contentkey-gate-20260611-151529` is stop-use for loop progress. Artifacts preserved under `~/.ploke-eval/campaigns/` and worktree `~/.ploke-eval/worktrees/p1-contentkey-gate-20260611-151529`.

Zombie attempt `run-1781216231745-structured-current-policy-ed4bd769` left in Running; superseded by fresh gate after fix.

## Fix

- Filter temporal embed / `node_content_key` bindings with `@ 'NOW'` on the terminal bound field in `get_rel_with_cursor`.
- Dense seed: open content cache and run cache-aware index hook when loading cached starting-db snapshot with `PLOKE_EVAL_HEADLESS_DENSE_SEED=1`.

## Verification

- `cargo test -p ploke-db --lib db_ext`
- Regression: `get_rel_with_cursor_ignores_retracted_node_content_key`

## Findings appended 2026-06-11 (model + replay session)

See full model: `docs/active/agents/2026-06-11_cozo-validity-retract-reindex-model.md`.

- **True root cause / fix class (VERIFIED):** finalization/anti-join queries matched the
  temporal embedding relation binding only key columns (`node_id`, `embedding_set_id`)
  with no value column; retracted rows surfaced `Validity` into the `Uuid` slot. Fix
  (already in HEAD `6f1bf388`, commits `8e448db4`/`04c0d254`) binds `vector @ 'NOW'` and
  derives `has_live_embedding` for negated atoms. Stricter, not permissive.
- **Real-path repro (VERIFIED):** `reindex_after_retract_recomputes_changed_reuses_unchanged`
  fails pre-fix (`count_complete_embeddings` returns 0), passes at HEAD.
- **Live (VERIFIED):** `live_content_keyed_embedding_reuse_end_to_end`
  (`--features live_api_tests --ignored`) passes incl. retract→reindex with no Validity panic.
- **Exact panic NOT reproducible** in any harness here (fresh-parse data does not trigger
  the planner coercion even with the original buggy binding; cached snapshots predate the
  content-key schema).
- **NEW BLOCKER (VERIFIED):** restoring any current cached starting-db snapshot (all predate
  `node_content_key`) and running the fixed finalization fails with
  `Cannot find requested stored relation 'node_content_key'`. `ensure_node_content_key_relation`
  runs only during fresh parse, never on the restore/dense-seed path. This blocks the
  dense-seed (`PLOKE_EVAL_HEADLESS_DENSE_SEED=1`) live loop. Needs owner decision:
  regenerate snapshots (preferred) or ensure-on-restore migration; not a permissive query change.

## Campaign abandonment (this session)

- `p1-contentkey-gate-final-20260611-224900` marked abandoned for loop progress (eval
  status "missing", run loaded a stale snapshot and "skipped reindexing"; does not itself
  prove the Validity panic). Artifacts preserved under `~/.ploke-eval/campaigns/` and
  `~/.ploke-eval/instances/prototype1/`. No `target/` in that campaign dir to `cargo clean`.

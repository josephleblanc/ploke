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

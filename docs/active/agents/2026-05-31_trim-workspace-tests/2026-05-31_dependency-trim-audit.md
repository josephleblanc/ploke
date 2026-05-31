# 2026-05-31 Dependency Trim Audit, Corrected

This document replaces the earlier subagent-synthesized dependency-trim report. Treat the earlier mini-reports and scratch summaries as raw notes, not advice.

The previous report was too confident in a few places. Some recommendations would break if applied directly, especially around `ploke-tui`'s test harness and feature defaults. This corrected report separates verified facts, plausible refactors, and things that must not be done blindly.

Goal: create comfortable headroom for the full workspace test path, especially on a 10 GiB Daytona worker, without hiding real coverage or breaking important crate contracts.

## What Was Verified This Pass

This pass used non-build verification:

- `cargo metadata --format-version 1 --no-deps` for actual workspace package names.
- manifest inspection for dependency declarations and feature defaults.
- source inspection for places where feature/dependency changes would break.
- existing local measurement docs for disk/RSS numbers.

I did not run fresh `cargo check`/`cargo test` probes in this pass. A previous compile-check attempt was denied, so any item that needs compilation is marked as requiring a targeted check before implementation.

Evidence files from this pass:

- `.scratch/dependency-trim/workspace-packages.txt`
- `.scratch/dependency-trim/corrected-report-evidence.txt`

Important measured baseline from earlier local runs:

| Gate | Profile/env | Result |
| --- | --- | --- |
| `cargo test --workspace --locked -- --test-threads=1` | current profile | passed; `target/` 23.76 GiB; peak sampled RSS 11.98 GiB |
| same full test | `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_{TEST,DEV}_DEBUG=0`, `CARGO_PROFILE_{TEST,DEV}_STRIP=symbols` | passed; `target/` 9.54 GiB; peak sampled RSS 6.97 GiB |
| `cargo test --workspace --locked --no-run -j 2` | same reduced profile | passed; `target/` 5.31 GiB; peak sampled RSS 4.21 GiB |

Conclusion: profile/env settings already bought a large reduction, but 9.54 GiB is not comfortable on a 10 GiB Daytona worker. We need graph reduction or gate splitting.

## Corrected Package Names

Workspace package names verified by `cargo metadata` include:

- `ploke-common`, not `common`
- `syn_parser`
- `ploke-mbe`
- `ploke-transform`
- `ploke-db`
- `ploke-embed`
- `ploke-rag`
- `ploke-llm`
- `ploke-tui`
- `ploke-eval`
- `ploke-egui`
- `ploke-tree-egui`
- `ploke-ty-mcp`
- `xtask`

Any runbook command should use these exact package names and should be checked with a cheap `--no-run` before being trusted.

## Things Not To Do Blindly

### Do not just remove `test_harness` from `ploke-tui` defaults

Earlier advice made this sound easy. It is not.

Verified source facts:

- `crates/ploke-tui/Cargo.toml` has:
  - `default = ["tool_contracts", "test_harness", "ploke-llm-refactor"]`
  - `ploke-test-utils = { path = "../test-utils" }` as a normal dependency
- `crates/ploke-tui/src/lib.rs` unconditionally exposes:
  - `pub mod test_utils;`
  - `pub use test_utils::mock;`
  - `pub mod test_harness;`
- `crates/ploke-tui/src/test_harness.rs` has top-level imports of `ploke_test_utils` before feature-gated items:
  - `use ploke_test_utils::{FIXTURE_NODES_CANONICAL, fresh_backup_fixture_db};`
- `crates/ploke-tui/src/llm/manager/session.rs` uses `ploke_test_utils::workspace_root` in non-test-looking code.

So this is not a manifest-only change. First split or move the always-needed pieces, then gate the harness module, then make `ploke-test-utils` optional, then remove the default feature.

### Do not globally flip `reqwest` to `default-features = false` in one pass

It is plausible and probably useful, but it is compatibility-sensitive.

Current direct users include `ploke-embed`, `ploke-llm`, `ploke-protocol`, `ploke-tui`, `ploke-eval`, and `xtask`. Some use blocking, some JSON, some rustls. A global change can alter TLS behavior, HTTP/2 behavior, charset handling, or provider compatibility.

Correct approach: one crate or one shared workspace declaration at a time, with provider/network tests that actually exercise the path.

### Do not change `ploke-protocol` default features casually

`crates/ploke-protocol/Cargo.toml` currently has:

```toml
default = ["llm"]
llm = ["dep:ploke-llm", "dep:reqwest", "dep:tokio"]
record-types = []
```

Making `llm` opt-in may be good architecture, but it changes default semantics. It needs a downstream audit first.

### Do not treat Cozo removal as a dependency cleanup PR

Cozo is not incidental. It is woven through DB, transform, parser conversions, eval, TUI, test-utils, and xtask. There are boundary leaks worth fixing, but replacing or removing Cozo is a design project.

### Do not trust split-gate command sketches without a `--no-run` check

The concept is good. The exact package groups must be verified. One earlier command used `common` instead of `ploke-common`.

## Safest Path To Comfortable Headroom

There are two separate goals:

1. Make exact `cargo test --workspace` fit comfortably.
2. Preserve equivalent coverage on Daytona without requiring one huge target dir.

Goal 2 is much easier and safer. Goal 1 requires real graph refactors.

Recommended strategy: use gate splitting immediately for Daytona reliability, while implementing graph reductions that eventually make exact `--workspace` less fragile.

## Phase 0: Keep The Profile/Env Reduction As Baseline

Use these for every constrained worker build unless debugging symbols are explicitly needed:

```sh
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_PROFILE_DEV_STRIP=symbols
```

For no-run compile gates on Daytona, start with:

```sh
cargo test --workspace --locked --no-run -j 2
```

If RAM, not disk, is the blocker, retry with `-j 1`. If disk is the blocker, dependency/gate changes matter more than job count.

Also monitor:

```sh
df -h .
du -sh target
```

Do not do repeated variant reruns in one 10 GiB sandbox without cleaning or changing target dirs.

## Phase 1: Split The Daytona Gate Before Major Refactors

This does not reduce exact `--workspace` size, but it creates operational headroom quickly. It also tells us which product group is driving disk/RAM.

Candidate groups, using verified package names:

```sh
# Core/parser/transform group.
cargo test -p ploke-core -p ploke-error -p ploke-common -p syn_parser -p ploke-mbe -p ploke-transform --locked

# DB/RAG/embed group.
cargo test -p ploke-db -p ploke-embed -p ploke-rag --locked

# TUI/LLM group.
cargo test -p ploke-llm -p ploke-tui --locked

# Eval/xtask group.
cargo test -p ploke-eval -p xtask --locked

# GUI group.
cargo test -p ploke-egui -p ploke-tree-egui --locked

# MCP group.
cargo test -p ploke-ty-mcp --locked
```

Before adopting those commands, run each as `--no-run` under the reduced profile and record target size/RSS. If a group fails because an integration target depends on another package, adjust the group rather than assuming the sketch is correct.

If one local target dir still grows too much across groups, use separate `CARGO_TARGET_DIR`s or clean between groups. That trades time for disk fit, which is acceptable on constrained Daytona workers.

## Phase 2: High-Impact Graph Reductions

These are the changes most likely to make exact `--workspace` smaller.

### 1. Split the local embedding backend from default `ploke-embed`

Verified facts:

- `crates/ingest/ploke-embed/Cargo.toml` directly depends on:
  - `candle-core`
  - `candle-transformers`
  - `candle-nn`
  - `hf-hub`
  - `tokenizers`
- `crates/ingest/ploke-embed/src/local/mod.rs` imports all of those local-model crates at top level.
- `crates/ingest/ploke-embed/src/indexer/mod.rs` exposes:
  - `EmbeddingSource::Local(LocalEmbedder)`
  - `EmbeddingSource::HuggingFace(HuggingFaceBackend)`
- `crates/ingest/ploke-embed/src/error.rs` has `From<candle_core::Error>`, `From<hf_hub::api::tokio::ApiError>`, and `From<tokenizers::Error>` conversions.
- `ploke-embed` is pulled by `ploke-rag`, `ploke-tui`, `ploke-eval`, and `xtask`.

This is likely the best real dependency payoff, but it is not a quick manifest edit.

Safe refactor shape:

1. Introduce a lightweight always-on embedding core inside `ploke-embed`:
   - config/types
   - deterministic/mock embedding processor
   - provider-neutral errors
   - DB/indexer interfaces that do not mention Candle/HF/tokenizers
2. Move `LocalEmbedder`, Candle code, HF model loading, tokenizer setup, and their error conversions behind a feature such as `local-model`, or into a new crate such as `ploke-embed-local`.
3. Make default tests use mock/deterministic embeddings unless they explicitly test local model behavior.
4. Add a separate local-model gate:
   - `cargo test -p ploke-embed --features local-model --locked`

Expected payoff: high.

Risk: high. Public enum variants and errors currently expose the heavy backend.

### 2. Decide the fate of `ploke-tree-egui`

Verified facts:

- `ploke-egui` uses `eframe = 0.34`, `egui = 0.34`.
- `ploke-tree-egui` uses `eframe = 0.33`, `egui = 0.33`.
- Both are workspace members, so exact `cargo test --workspace` compiles both.

Safe options:

1. If `ploke-tree-egui` is still useful, align it to `egui/eframe 0.34` and test it.
2. If it is historical/demo prior art, move it out of the constrained workspace gate or remove it from workspace membership.
3. Keep active frontend work on `ploke-egui`.

Expected payoff: high for full workspace shape because duplicate GUI/windowing/accessibility stacks are broad.

Risk:

- Version alignment risk is medium.
- Excluding/removing from workspace is low technically but changes what `--workspace` means.

### 3. Break `ploke-records -> ploke-tui` via `tool-contracts`

Verified facts from `crates/ploke-records/Cargo.toml`:

```toml
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
ploke-tui = { path = "../ploke-tui", default-features = false, features = ["tool_contracts"], optional = true }

[features]
default = []
tool-contracts = ["dep:ploke-tui"]
```

This means a records/schema crate can pull TUI code for tool contracts.

Safer design:

- Extract tool contract types/schemas into a small crate, e.g. `ploke-tool-contracts`, or into a small `ploke-protocol` feature that does not depend on TUI.
- Make `ploke-records` depend on that small surface instead of `ploke-tui`.

Expected payoff: high for graph shape and architecture.

Risk: moderate. Need serialization compatibility checks.

### 4. Feature-gate Google ADC/live auth in `ploke-llm`

Verified facts:

- `crates/ploke-llm/Cargo.toml` has `google-cloud-auth = "1.10"` as a normal dependency.
- `crates/ploke-llm/src/router_only/google/mod.rs` imports `google_cloud_auth::credentials::{AccessTokenCredentials, Builder as GoogleAuthBuilder}` at top level.
- That module has route/model behavior and live auth behavior in the same compile path.

Safe refactor shape:

1. Keep pure Google route/model IDs and request serialization available without ADC.
2. Put ADC token acquisition and live direct Google calls behind a feature such as `google-adc` or `live-google`.
3. Compile live Google tests with that feature explicitly.

Expected payoff: medium-high. It can remove `google-cloud-auth` and its extra `reqwest@0.13` stack from default builds.

Risk: moderate. Google route tests and live tests must be separated cleanly.

### 5. Move Cozo-specific representation downward, do not replace Cozo yet

Verified facts:

- `cozo::DataValue` appears in `xtask`, `ploke-test-utils`, `ploke-core` conversions, `ploke-eval`, embedding tests, and likely parser/DB/TUI paths.
- `ploke-core` gates some conversions behind `#[cfg(feature = "cozo")]`, which is good.
- The broader graph still exposes Cozo representation above storage boundaries.

Safe first steps:

- Do not replace Cozo.
- Move parser/TUI/eval APIs toward typed rows/DTOs where practical.
- Keep `DataValue` construction/parsing in `ploke-db` or transform/storage adapters.
- Add tests around typed projection equivalence before removing old paths.

Expected payoff: high over time, low immediate payoff.

Risk: high if attempted broadly.

## Phase 3: Medium-Safe Hygiene Work

These are worth doing, but should not be expected to create the whole Daytona headroom by themselves.

### Version/workspace alignment

Manifest drift verified:

- `cargo_metadata`: `ploke-tui` uses `0.18`; `xtask` uses `0.22`.
- `toml`: workspace is `0.9`; `ploke-ty-mcp` and `xtask` use `0.8`.
- `dirs`: most use `6.0`; `ploke-ty-mcp` uses `5`.
- `criterion`: `syn_parser`/`ploke-transform` use `0.5`; `ploke-db`/`ploke-tui`/`ploke-rag` use `0.7`.
- `thiserror`: workspace is `2`; `ploke-db` uses `1.0`.

Safe approach:

- One dependency family per PR.
- Run targeted package checks/tests after each.
- Do not claim this will solve Daytona alone.

### `ploke-embed` debug default

Verified facts:

- `ploke-embed` has `default = ["debug"]`.
- Source search found `#[cfg(feature = "debug")]` use only in integration-test debug printing files.

Likely safe, but still requires:

```sh
cargo check -p ploke-embed --no-default-features --locked
cargo test -p ploke-embed --no-default-features --locked
```

Do not merge without those checks.

### `tokio = full`

Verified fact:

- root workspace has `tokio = { version = "1.44.1", features = ["full"] }`.

This is real bloat, but likely not the first meaningful disk win compared with Candle/HF, GUI, Cozo, and Google auth.

Safe approach:

- Inventory feature usage by crate.
- Narrow workspace baseline only after heavier roots are split.
- Let crates opt into `fs`, `io-util`, `process`, `net`, or `signal` explicitly.

## Suggested Implementation Order

### PR 0: Correct the Daytona command discipline

- Keep reduced profile/env settings.
- Add disk/RSS logging around every gate.
- Use `-j 2` for no-run compile gates.
- Avoid repeated reruns in one 10 GiB target dir without clean/separate target dirs.

### PR 1: Verify and adopt split gates for Daytona

- Run each candidate package group with `--no-run` under reduced profile.
- Record target size and RSS.
- Adjust group membership until each group is meaningful and fits.
- This gives operational headroom before risky dependency surgery.

### PR 2: Decide/remove/quarantine `ploke-tree-egui`

- If it is still wanted, align to `egui/eframe 0.34`.
- If not, take it out of constrained `--workspace`/Daytona coverage.
- This attacks a large duplicated GUI stack.

### PR 3: Split tool contracts out of TUI

- Extract small contract crate or protocol feature.
- Remove `ploke-records -> ploke-tui` dependency path.
- Verify records/eval/tree serialization compatibility.

### PR 4: Restructure TUI test harness safely

Order matters:

1. Move non-test `workspace_root`-style helpers out of `ploke-test-utils` or isolate a small helper crate.
2. Gate `pub mod test_harness` behind `#[cfg(feature = "test_harness")]`.
3. Split `test_utils::mock` from feature-gated harness helpers.
4. Make `ploke-test-utils` optional or dev-only where possible.
5. Only then remove `test_harness` from default features.

### PR 5: Split local embedding backend

This is probably the biggest real dependency reduction, but it needs design and tests.

- Keep default `ploke-embed` light.
- Move Candle/HF/tokenizers to `local-model` feature or a sibling crate.
- Make local-model tests explicit.

### PR 6: Feature-gate Google live auth

- Keep Google route/config types lightweight.
- Gate ADC token acquisition and direct live calls.
- Run live Google tests explicitly with the feature.

### PR 7: Hygiene batch

- `cargo_metadata`, `toml`, `dirs`, `criterion`, `thiserror`, `tempfile` cleanup.
- `ploke-embed` debug default, after targeted checks.
- `reqwest` defaults only after provider-specific testing.

## What I Would Not Prioritize First

- Replacing Cozo outright.
- Narrowing Tokio first.
- Channel crate consolidation first.
- Criterion alignment as if it solves the full target size.
- Global reqwest TLS/default changes without live/provider tests.

These may be worthwhile, but they are not the clearest path to comfortable Daytona headroom.

## Practical Bottom Line

For safe headroom soon:

1. Keep the reduced profile/env settings.
2. Split Daytona gates by product group and measure them.
3. Remove or quarantine stale GUI workspace members if acceptable.
4. Break obvious graph back-edges: `ploke-records -> ploke-tui`, normal TUI dependence on broad test-utils.
5. Split Candle/HF/tokenizers out of default `ploke-embed`.
6. Feature-gate Google ADC/live auth.

The biggest corrected lesson: do not treat dependency count as the main problem. The problem is that exact `cargo test --workspace` compiles several heavy products and test harnesses into one target dir. Comfortable headroom will come from product-shaped gates plus a few structural cuts, not from manifest polish alone.

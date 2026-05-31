# 2026-05-31 Dependency Trim Evidence Ledger

Purpose: replace confidence-by-assertion with independently checkable evidence. Any item below that lacks a direct compile/test/measurement probe is marked as such.

## Current repo/doc state

Command run:

```sh
git status --short
git log --date=iso-strict --name-status --pretty=format:'COMMIT %h %ad %s' -n 30 -- '*.md' 'docs/**' ':!target/**'
git ls-files --others --exclude-standard -- '*.md' 'docs/**' '*.txt' ':!target/**'
```

Observed state:

- Modified tracked doc index: `docs/active/agents/readme.md`.
- Untracked docs from this audit:
  - `docs/active/agents/2026-05-31_cargo-build-memory-settings.md`
  - `docs/active/agents/2026-05-31_cargo-workspace-disk-footprint.md`
  - `docs/active/agents/2026-05-31_dependency-trim-audit.md`
  - `docs/active/agents/2026-05-31_dependency-trim-evidence-ledger.md`
- Recent committed clarifying docs include Daytona/sandbox docs in commits `f010a559`, `46bcd928`, `a98c38b5`, `836eff8e`, and `6493ddd8`. Verify with the `git log` command above.

## Raw evidence files produced

- `.scratch/dependency-trim/evidence/measurement-summary.tsv`
- `.scratch/dependency-trim/evidence/metadata-no-deps.jsonl`
- `.scratch/dependency-trim/evidence/gui-duplicates-tree.txt`
- `.scratch/dependency-trim/evidence/inverse-candle-core.txt`
- `.scratch/dependency-trim/evidence/inverse-candle-transformers.txt`
- `.scratch/dependency-trim/evidence/inverse-candle-nn.txt`
- `.scratch/dependency-trim/evidence/inverse-tokenizers.txt`
- `.scratch/dependency-trim/evidence/inverse-hf-hub.txt`
- `.scratch/dependency-trim/evidence/inverse-google-cloud-auth.txt`
- `.scratch/dependency-trim/evidence/inverse-cozo.txt`
- `.scratch/dependency-trim/evidence/inverse-ploke-tui.txt`

These are local files, not committed evidence. They can be regenerated with `cargo metadata` and `cargo tree` commands named below.

## Evidence classes

- Measured: backed by an actual local build/test run and JSON/log files.
- Source-verified: backed by current manifests/source/cargo tree, but not by a build after changing code.
- Hypothesis: plausible from graph/source evidence, but not yet measured after a candidate change.
- Not verified: I cannot honestly claim it yet.

## Measured facts

### Full workspace profile/env reduction works locally

Evidence files:

- `.scratch/cargo-footprint/baseline-workspace-test.json`
- `.scratch/cargo-footprint/variant4-no-debug-strip-no-incremental-full-test.json`
- `.scratch/dependency-trim/evidence/measurement-summary.tsv`

Verify:

```sh
python3 - <<'PY'
import json, pathlib
for name in [
  'baseline-workspace-test.json',
  'variant4-no-debug-strip-no-incremental-full-test.json',
  'variant1-no-debug-strip-no-incremental-no-run.json',
  'variant6-best-settings-j2-no-run.json',
  'variant5-best-settings-j1-no-run.json',
]:
    p=pathlib.Path('.scratch/cargo-footprint')/name
    d=json.loads(p.read_text())
    print(name, 'exit', d['exit_code'], 'seconds', d['seconds'],
          'target GiB', round(d['target_bytes_after']/1024**3,2),
          'peak RSS GiB', round(d['peak_total_rss_kb']/1024**2,2),
          'cmd', ' '.join(d['command']))
PY
```

Observed from those JSONs:

| Run | Exit | Target | Peak sampled total RSS | Evidence class |
| --- | ---: | ---: | ---: | --- |
| `cargo test --workspace --locked -- --test-threads=1`, current profile | 0 | 23.76 GiB | 11.98 GiB | Measured |
| same full test, `CARGO_INCREMENTAL=0`, debug=0, strip=symbols | 0 | 9.54 GiB | 6.97 GiB | Measured |
| `--no-run`, same reduced profile | 0 | 5.31 GiB | 6.25 GiB | Measured |
| `--no-run -j 2`, same reduced profile | 0 | 5.31 GiB | 4.21 GiB | Measured |
| `--no-run -j 1`, same reduced profile | 0 | 5.31 GiB | 3.16 GiB | Measured |

Assessment supported by evidence:

- The profile/env settings are the only recommendation here that is already proven by a completed local full workspace test.
- The 9.54 GiB full-test result is not comfortable for a 10 GiB worker once repo checkout, Cargo caches, logs, fixtures, and temp files are included.

Limit:

- This is local evidence from `/home/brasides/code/ploke_daytona`, not a Daytona run.
- Peak RSS is sampled from `/proc`, not kernel-perfect accounting.

## Source-verified facts and limits

### Workspace package names

Verify:

```sh
cargo metadata --format-version 1 --no-deps --locked \
  | python3 -c 'import json,sys; m=json.load(sys.stdin); print("\n".join(sorted(p["name"] for p in m["packages"])))'
```

Evidence class: Source-verified.

Assessment supported:

- `ploke-common` is the package name; `common` is not. Any gate command using `-p common` is wrong.

Limit:

- This verifies names only, not that proposed package groupings are sufficient or optimal.

### Removing `test_harness` from `ploke-tui` defaults is not manifest-only

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
for p in [
  'crates/ploke-tui/Cargo.toml',
  'crates/ploke-tui/src/lib.rs',
  'crates/ploke-tui/src/test_harness.rs',
  'crates/ploke-tui/src/llm/manager/session.rs',
]:
    print(f'--- {p} ---')
    for i,l in enumerate(Path(p).read_text().splitlines(),1):
        if any(s in l for s in [
            'default = [', 'ploke-test-utils', 'pub mod test_utils',
            'pub use test_utils::mock', 'pub mod test_harness',
            'workspace_root', 'fresh_backup_fixture_db', 'FIXTURE_NODES_CANONICAL'
        ]):
            print(f'{i}:{l}')
PY
```

Observed lines:

- `crates/ploke-tui/Cargo.toml:97`: `ploke-test-utils = { path = "../test-utils" }`
- `crates/ploke-tui/Cargo.toml:118`: default includes `test_harness`.
- `crates/ploke-tui/src/lib.rs:44`: `pub mod test_utils;`
- `crates/ploke-tui/src/lib.rs:47`: `pub use test_utils::mock;`
- `crates/ploke-tui/src/lib.rs:51`: `pub mod test_harness;`
- `crates/ploke-tui/src/test_harness.rs:21`: imports `ploke_test_utils` at top level.
- `crates/ploke-tui/src/llm/manager/session.rs:10`: imports `ploke_test_utils::workspace_root`.

Evidence class: Source-verified.

Assessment supported:

- Do not remove `test_harness` from default features by only editing `Cargo.toml`.
- A safe change must first move/gate source references so the crate can compile without the harness/test-utils path.

Limit:

- I have not run `cargo check -p ploke-tui --no-default-features` after a candidate patch. Exact failure mode after removal is not measured in this pass.

### `ploke-embed` directly exposes local-model dependencies in its current public/internal surface

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
for p in [
  'crates/ingest/ploke-embed/Cargo.toml',
  'crates/ingest/ploke-embed/src/local/mod.rs',
  'crates/ingest/ploke-embed/src/indexer/mod.rs',
  'crates/ingest/ploke-embed/src/error.rs',
]:
    print(f'--- {p} ---')
    for i,l in enumerate(Path(p).read_text().splitlines(),1):
        if any(s in l for s in [
            'candle-', 'hf-hub', 'tokenizers', 'candle_', 'hf_hub',
            'tokenizers::', 'EmbeddingSource::Local', 'EmbeddingSource::HuggingFace',
            'LocalEmbedder', 'HuggingFaceBackend', 'default = ['
        ]):
            print(f'{i}:{l}')
PY
```

Also verify dependency fanout:

```sh
cargo tree --locked -i candle-core --workspace --edges normal
cargo tree --locked -i candle-transformers --workspace --edges normal
cargo tree --locked -i tokenizers --workspace --edges normal
cargo tree --locked -i hf-hub --workspace --edges normal
```

Observed facts:

- `crates/ingest/ploke-embed/Cargo.toml` directly lists `candle-core`, `candle-transformers`, `candle-nn`, `hf-hub`, and `tokenizers`.
- `src/local/mod.rs` imports Candle, hf-hub, and tokenizers at top level.
- `src/indexer/mod.rs` imports `LocalEmbedder` and `HuggingFaceBackend`; `EmbeddingSource` contains `Local(LocalEmbedder)` and `HuggingFace(HuggingFaceBackend)`.
- `src/error.rs` implements conversions from Candle, hf-hub, and tokenizers errors.
- `cargo tree -i` shows these dependencies enter the workspace through `ploke-embed`, then fan out to `ploke-rag`, `ploke-tui`, `ploke-eval`, and `xtask`.

Evidence class: Source-verified for graph shape.

Assessment supported:

- A manifest-only optional feature split is unsafe unless the exposed types/errors are also split or gated.
- `ploke-embed` is a credible high-priority place to investigate because it is the normal root for Candle/HF/tokenizers in the workspace graph.

Not verified:

- I have not measured target-size savings after feature-gating these crates.
- Therefore “biggest payoff” is a hypothesis, not a measured fact. The evidence supports priority for investigation, not a guaranteed GiB number.

### `ploke-egui` and `ploke-tree-egui` compile different egui/eframe stacks

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
for p in ['crates/ploke-egui/Cargo.toml','crates/ploke-tree-egui/Cargo.toml']:
    print(f'--- {p} ---')
    for i,l in enumerate(Path(p).read_text().splitlines(),1):
        if any(s in l for s in ['eframe', 'egui']):
            print(f'{i}:{l}')
PY
cargo tree --locked -d -p ploke-egui -p ploke-tree-egui
```

Observed facts:

- `ploke-egui` uses `eframe = 0.34`, `egui = 0.34`.
- `ploke-tree-egui` uses `eframe = 0.33`, `egui = 0.33`.
- `cargo tree -d` shows duplicate egui/accesskit/winit-related stacks for those two packages.

Evidence class: Source-verified for duplicate stacks.

Assessment supported:

- Aligning, removing, or excluding stale GUI workspace members is a reasonable investigation target.

Not verified:

- I have not measured target-size savings from aligning or removing `ploke-tree-egui`.
- I have not verified that `ploke-tree-egui` is stale by current code ownership criteria; that depends on project intent.

### `ploke-records -> ploke-tui` back-edge exists through `tool-contracts`

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
p='crates/ploke-records/Cargo.toml'
for i,l in enumerate(Path(p).read_text().splitlines(),1):
    if any(s in l for s in ['ploke-tui', 'tool-contracts', 'target.']):
        print(f'{i}:{l}')
PY
cargo tree --locked -i ploke-tui --workspace --edges normal
```

Observed lines:

- `crates/ploke-records/Cargo.toml:18`: `ploke-tui = { path = "../ploke-tui", default-features = false, features = ["tool_contracts"], optional = true }`
- `crates/ploke-records/Cargo.toml:27`: `tool-contracts = ["dep:ploke-tui"]`
- `cargo tree -i ploke-tui` shows `ploke-records` can pull `ploke-tui`, and then `ploke-tree`, `ploke-egui`, `ploke-tree-browser`, and `ploke-tree-egui` can inherit that route through records/tree paths.

Evidence class: Source-verified.

Assessment supported:

- Extracting tool contract types out of TUI is architecturally plausible and worth testing.

Not verified:

- I have not measured build-size reduction after extracting this edge.
- I have not audited all serialization/schema compatibility requirements.

### `google-cloud-auth` is a normal `ploke-llm` dependency and is imported at module top level

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
for p in ['crates/ploke-llm/Cargo.toml','crates/ploke-llm/src/router_only/google/mod.rs']:
    print(f'--- {p} ---')
    for i,l in enumerate(Path(p).read_text().splitlines(),1):
        if any(s in l for s in ['google-cloud-auth', 'google_cloud_auth', 'AccessTokenCredentials', 'GoogleAuthBuilder']):
            print(f'{i}:{l}')
PY
cargo tree --locked -i google-cloud-auth --workspace --edges normal
```

Observed facts:

- `crates/ploke-llm/Cargo.toml:22`: `google-cloud-auth = "1.10"`.
- `crates/ploke-llm/src/router_only/google/mod.rs:5`: imports `google_cloud_auth::credentials::{AccessTokenCredentials, Builder as GoogleAuthBuilder}`.
- `cargo tree -i google-cloud-auth` shows `ploke-llm` as the root, with downstream reach through `ploke-embed`, `ploke-protocol`, `ploke-records`, `ploke-tui`, `ploke-eval`, and `xtask`.

Evidence class: Source-verified.

Assessment supported:

- Separating route/model/config code from live ADC token acquisition is a plausible refactor target.

Not verified:

- I have not measured savings from gating `google-cloud-auth`.
- I have not run live Google provider tests after such a split.

### `ploke-protocol` default `llm` feature pulls `ploke-llm`, `reqwest`, and `tokio`

Verify:

```sh
python3 - <<'PY'
from pathlib import Path
for p in ['crates/ploke-protocol/Cargo.toml','Cargo.toml']:
    print(f'--- {p} ---')
    for i,l in enumerate(Path(p).read_text().splitlines(),1):
        if any(s in l for s in ['default = ["llm"', 'llm = [', 'reqwest = {', 'tokio = {']):
            print(f'{i}:{l}')
PY
```

Observed facts:

- `crates/ploke-protocol/Cargo.toml:19`: `default = ["llm"]`.
- `crates/ploke-protocol/Cargo.toml:20`: `llm = ["dep:ploke-llm", "dep:reqwest", "dep:tokio"]`.
- `Cargo.toml:112`: workspace `tokio` uses `features = ["full"]`.

Evidence class: Source-verified.

Assessment supported:

- Changing protocol defaults would change default semantics and must not be presented as safe without downstream checks.

Not verified:

- I have not measured the effect of making `llm` opt-in.
- I have not audited all downstream crates relying on protocol default features.

### Cozo is broadly present; replacing it is not a quick cleanup

Verify:

```sh
cargo tree --locked -i cozo --workspace --edges normal
rg 'cozo::DataValue|DataValue' crates xtask proc_macros tests -g '*.rs'
```

Evidence class: Source-verified for broad graph/source presence.

Assessment supported:

- Cozo is not incidental; broad replacement should be treated as architecture work.

Not verified:

- I have not quantified Cozo's standalone build footprint.
- I have not proven that replacing Cozo would be good or bad for runtime behavior.

## Assessments I retract or downgrade

- “Candle/HF/tokenizers are the biggest payoff” must be downgraded to: “They are a strongly evidenced investigation target because they are direct `ploke-embed` dependencies and fan out widely. The actual GiB payoff is unmeasured.”
- “GUI cleanup is high payoff” must be downgraded to: “Duplicate egui/eframe/accesskit stacks are source-verified. The actual savings from alignment/removal are unmeasured.”
- “Break `ploke-records -> ploke-tui` for high graph payoff” must be downgraded to: “The back-edge is verified and architecturally suspicious. Build-size payoff is unmeasured.”
- “Feature-gate Google auth for medium-high payoff” must be downgraded to: “The normal dependency and fanout are verified. Build-size payoff and provider safety are unmeasured.”
- Any split-gate package grouping is still a command sketch until each group passes `--no-run` under the reduced profile and its target size/RSS is recorded.

## Evidence-backed next steps

1. Adopt the reduced profile/env for constrained builds. This is measured and passed locally.
2. Measure split gates before changing manifests. Use `--no-run`, `-j 2`, reduced profile/env, and record `target/` size/RSS per group.
3. Only after split-gate measurements, choose one structural refactor to test with before/after measurement. Best candidates by source evidence are:
   - `ploke-embed` local-model split;
   - GUI version/member cleanup;
   - tool-contract extraction from TUI;
   - Google ADC/live-auth gating.
4. Treat all expected savings from those structural refactors as hypotheses until a branch compiles and the measurement script records before/after target size/RSS.

## Minimal acceptance rule for future claims

For each future recommendation, require one of these:

- Build/test measurement: command, exit code, target size, peak RSS, log path.
- Source proof: exact file path and line number plus a command to reproduce it.
- Explicit label: “not verified; hypothesis only.”

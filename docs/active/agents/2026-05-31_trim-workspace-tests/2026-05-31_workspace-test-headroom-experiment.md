# 2026-05-31 Workspace Test Headroom Experiment

Goal: find a Docker/Daytona-compatible way to preserve full workspace test coverage with at least 2 GiB headroom on a 10 GiB worker.

Operational success criterion:

- Each required gate must pass with `CARGO_INCREMENTAL=0`, `debug=0`, `strip=symbols`, `-j 2` or lower.
- Per-gate measured `target/` footprint should stay <= 8.0 GiB when run in a fresh target dir or after clean.
- If exact monolithic `cargo test --workspace` cannot reach <= 8.0 GiB, say that clearly and use split-gate coverage as the Docker/Daytona path.

Constraint reminders:

- Docker/Daytona target: 10 GiB local worker disk; 2 GiB requested headroom implies <= 8 GiB for the active local target tree plus logs/temp.
- Do not rely on local `/home` having lots of space.
- Prefer fresh `CARGO_TARGET_DIR` per gate or clean between gates.
- Do not count unmeasured dependency edits as wins.

Current measured baseline from `.scratch/cargo-footprint/*.json`:

- Monolithic full workspace, default profile: passed, 23.76 GiB target, 11.98 GiB sampled RSS.
- Monolithic full workspace, reduced profile/env: passed, 9.54 GiB target, 6.97 GiB sampled RSS.
- Monolithic no-run, reduced profile/env, `-j 2`: passed, 5.31 GiB target, 4.21 GiB sampled RSS.

Experiment log:

- Split-gate runner: `.scratch/cargo-footprint/run_split_gates.py`
- Split-gate summaries: `.scratch/cargo-footprint/split-gates/summary.tsv` and `.json`
- Brainstorm transcript target: `.scratch/dependency-trim/dialogues/`
- Ablation logs target: `.scratch/cargo-footprint/ablations/`

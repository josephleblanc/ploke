# 2026-05-31 Cargo Workspace Disk Footprint Probe

Purpose: establish a clean local `cargo test --workspace` baseline, then test Cargo profile/env settings that may let the same workspace gate fit in the smaller Daytona sandbox disk.

This is local evidence from `/home/brasides/code/ploke_daytona`, not a Daytona result.

## Environment

- Host filesystem for repo: `/home` on `/dev/nvme1n1p4`
- Initial free space before the baseline clean/test: about 96 GiB available on `/home`
- `rustc 1.94.0 (4a4ef493e 2026-03-02)`
- `cargo 1.94.0 (85eff7c80 2026-01-15)`
- GNU `/usr/bin/time -v` was not installed, so peak RSS was sampled from `/proc` with `.scratch/cargo-footprint/measure.py`.
- `tests/fixture_github_clones/corpus` resolved to `/home/brasides/code/github_clones/ploke-corpus`.
- `tests/backup_dbs/local` existed and was about 2.6 MiB.

Measurement caveat: peak RSS is an approximate sampled process-tree total, not kernel-perfect accounting. It is good enough for comparing these local runs.

## Baseline Command

The requested baseline was run from a clean target directory:

```sh
python3 .scratch/cargo-footprint/measure.py \
  --name baseline-workspace-test \
  --clean \
  --sample-seconds 0.5 \
  -- \
  cargo test --workspace --locked -- --test-threads=1
```

Result:

- Exit code: 0
- Wall time: 289.132 s
- Final `target/` size: 25,511,193,228 bytes = 23.76 GiB
- Peak sampled process-tree RSS: 12,557,796 KiB = 11.98 GiB
- Peak sampled single-process RSS: 3,118,588 KiB = 2.97 GiB
- Peak sampled process count: 35
- Log: `.scratch/cargo-footprint/baseline-workspace-test.log`
- Summary: `.scratch/cargo-footprint/baseline-workspace-test.json`

Baseline top-level target shape after the run:

```text
24G target/debug
15G target/debug/deps
6.7G target/debug/incremental
557M target/debug/build
49M target/debug/.fingerprint
```

Largest baseline artifacts included multiple 650-875 MiB test binaries and app binaries, especially `ploke_eval`, `ploke`, `integration`, `setup_phase_integration`, `introspection_integration`, `ploke_tree`, `ploke_records`, and `libploke_tui`.

## Cargo Profile Findings

The workspace already has:

```toml
[profile.dev]
debug = "line-tables-only"

[profile.test]
debug = "line-tables-only"
```

That is better than full debuginfo, but it still leaves very large test artifacts. Locally, `debug = 0` had the biggest disk effect. `strip = "symbols"` helped further, but was smaller than the debuginfo change. `CARGO_INCREMENTAL=0` removed the `target/debug/incremental` tree and also helped memory.

## Measured Variants

All rows used clean `target/` directories. `--no-run` rows measure test-binary build footprint, not runtime-generated artifacts from executing tests.

| Run | Command shape | Important env/settings | Exit | Seconds | Final target | Peak total RSS |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| Baseline full test | `cargo test --workspace --locked -- --test-threads=1` | current Cargo.toml | 0 | 289.132 | 23.76 GiB | 11.98 GiB |
| Default no-run comparator | `cargo test --workspace --locked --no-run` | current Cargo.toml | 0 | 87.260 | 20.52 GiB | 11.51 GiB |
| No incremental only | `cargo test --workspace --locked --no-run` | `CARGO_INCREMENTAL=0` | 0 | 77.608 | 15.56 GiB | 9.71 GiB |
| No debug, no incremental | `cargo test --workspace --locked --no-run` | `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_TEST_DEBUG=0`, `CARGO_PROFILE_DEV_DEBUG=0` | 0 | 70.380 | 6.10 GiB | 6.47 GiB |
| No debug, strip, no incremental | `cargo test --workspace --locked --no-run` | plus `CARGO_PROFILE_TEST_STRIP=symbols`, `CARGO_PROFILE_DEV_STRIP=symbols` | 0 | 71.008 | 5.31 GiB | 6.25 GiB |
| Best settings, full test | `cargo test --workspace --locked -- --test-threads=1` | no debug, strip, no incremental | 0 | 256.030 | 9.54 GiB | 6.97 GiB |

The useful local command for the next Daytona attempt is:

```sh
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_PROFILE_DEV_STRIP=symbols

cargo test --workspace --locked -- --test-threads=1
```

Equivalent durable Cargo.toml shape to consider after one more Daytona validation:

```toml
[profile.dev]
debug = 0
strip = "symbols"
incremental = false

[profile.test]
debug = 0
strip = "symbols"
incremental = false
```

Do not commit that blindly. It changes local developer ergonomics. A safer repo default may be a custom documented Daytona/CI command using env overrides, or only applying the stricter settings to `[profile.test]` while leaving `[profile.dev]` more pleasant for local work.

## Interpretation

Disk wins, local clean builds:

- Current full workspace test: 23.76 GiB target.
- Same full workspace test with no debug/strip/no incremental: 9.54 GiB target.
- Reduction: about 14.22 GiB, or roughly 60%.

Build-only wins:

- Current `--no-run`: 20.52 GiB target.
- No debug/strip/no incremental `--no-run`: 5.31 GiB target.
- Reduction: about 15.21 GiB, or roughly 74%.

The remaining full-test target size, 9.54 GiB, is still risky for a 10 GiB Daytona sandbox once repo checkout, generated fixtures, Cargo registry/cache, logs, and temporary files are counted. This profile is probably enough to make the build phase sane, but it is not yet a comfortable full-workspace-test answer for Daytona.

## Daytona Implications

Recommended next Daytona order:

1. Clean any old `target`, `sccache`, and scratch state first.
2. Use local sandbox target for the first no-run gate with the disk-saving env above.
3. Run:

   ```sh
   cargo test --workspace --locked --no-run
   ```

   Expected local target size with these settings: about 5.31 GiB.

4. If the no-run gate passes and there is still enough free disk, run the full workspace test with the same env:

   ```sh
   cargo test --workspace --locked -- --test-threads=1
   ```

   Expected local target size after full execution: about 9.54 GiB.

5. Do not do repeated variant reruns in the same 10 GiB sandbox without `cargo clean` or a fresh target dir. The previous Daytona failure after a focused rerun is consistent with this local result: repeated Cargo gates can fill the disk even when a single clean gate is close to fitting.

## Further Disk-Reduction Ideas

Cargo/profile-side ideas:

- Keep `CARGO_INCREMENTAL=0` for Daytona/CI gates. It removes multi-GiB incremental state and lowers peak RSS.
- Use `debug = 0` for `test` and maybe `dev` in Daytona env. This is the main disk win.
- Use `strip = "symbols"` for Daytona env. It saved about 0.79 GiB in the no-run comparison after debuginfo was disabled.
- Avoid LTO for debug/test gates. LTO would usually increase time and memory pressure.
- Keep `opt-level = 0` for test/dev gates. Higher opt levels usually increase compile time and can increase memory.

Workflow-side ideas:

- Split the exact workspace gate by package groups and clean between groups if Daytona cannot hold the full final target tree.
- Use a unique volume-backed `CARGO_TARGET_DIR` only if local disk cannot fit a clean full gate. Expect slower FUSE behavior; avoid sharing one target dir across workers.
- Keep read-mostly fixtures and model/cache tarballs on the Daytona volume, not under the local target/scratch tree.
- Avoid running `--no-run` and then several focused reruns in one small sandbox unless target growth is monitored.
- Consider a Daytona-specific script that records `df -h`, `du -sh target`, and the env settings before and after every gate.

## Current Verdict

Partial validation.

The local profile/env settings can cut the workspace test target from 23.76 GiB to 9.54 GiB and keep the full test passing locally. That is a large improvement, but still tight for a 10 GiB Daytona worker. The next Daytona attempt should use these settings and actively monitor disk during the no-run and full-test gates.

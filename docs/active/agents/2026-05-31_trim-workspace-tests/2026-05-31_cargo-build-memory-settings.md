# 2026-05-31 Cargo Build Memory Settings And Trade-Offs

Purpose: separate the disk-footprint question from the RAM question. Daytona pressure is not only final `target/` size; parallel rustc processes can also exceed available memory during a clean workspace build.

This note uses the same local measurement harness as [`2026-05-31_cargo-workspace-disk-footprint.md`](2026-05-31_cargo-workspace-disk-footprint.md): `.scratch/cargo-footprint/measure.py` samples process-tree RSS from `/proc` while Cargo runs.

## Baseline Memory Signal

Clean full workspace test with current profile settings:

```sh
cargo test --workspace --locked -- --test-threads=1
```

Measured locally:

- Exit code: 0
- Wall time: 289.132 s
- Final target: 23.76 GiB
- Peak sampled total RSS: 11.98 GiB
- Peak sampled single-process RSS: 2.97 GiB
- Peak sampled process count: 35

Clean `--no-run` comparator with current profile settings:

```sh
cargo test --workspace --locked --no-run
```

Measured locally:

- Exit code: 0
- Wall time: 87.260 s
- Final target: 20.52 GiB
- Peak sampled total RSS: 11.51 GiB
- Peak sampled single-process RSS: 2.99 GiB
- Peak sampled process count: 27

This says most of the memory pressure is compile-time concurrency, not test execution.

## Settings Tested

The best disk-saving profile from the disk note was:

```sh
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_PROFILE_DEV_STRIP=symbols
```

Then Cargo job count was varied for the clean `--no-run` gate.

| Run | Command | Env/profile | Exit | Seconds | Final target | Peak total RSS | Peak single RSS | Peak proc count |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Default profile, default jobs | `cargo test --workspace --locked --no-run` | current Cargo.toml | 0 | 87.260 | 20.52 GiB | 11.51 GiB | 2.99 GiB | 27 |
| Best disk profile, default jobs | `cargo test --workspace --locked --no-run` | no debug, strip, no incremental | 0 | 71.008 | 5.31 GiB | 6.25 GiB | 3.03 GiB | 32 |
| Best disk profile, `-j 2` | `cargo test --workspace --locked --no-run -j 2` | no debug, strip, no incremental | 0 | 227.706 | 5.31 GiB | 4.21 GiB | 2.91 GiB | 6 |
| Best disk profile, `-j 1` | `cargo test --workspace --locked --no-run -j 1` | no debug, strip, no incremental | 0 | 442.040 | 5.31 GiB | 3.16 GiB | 2.93 GiB | 5 |
| Best disk profile, full test | `cargo test --workspace --locked -- --test-threads=1` | no debug, strip, no incremental | 0 | 256.030 | 9.54 GiB | 6.97 GiB | 3.08 GiB | 32 |

## What Actually Helped RAM

### `CARGO_INCREMENTAL=0`

Effect in these local runs:

- Default `--no-run`: 11.51 GiB peak total RSS, 20.52 GiB target.
- `CARGO_INCREMENTAL=0` only: 9.71 GiB peak total RSS, 15.56 GiB target.

Trade-off:

- Good for clean CI/Daytona gates.
- Bad for local iterative development, because rebuilds lose incremental speedups.
- It also removes large `target/debug/incremental` state, which is valuable on small disks.

Recommendation: use for Daytona and CI-style clean gates. Do not force it globally for every developer unless the team accepts slower local edit/build cycles.

### `debug = 0`

Effect, measured with no incremental:

- No incremental only: 9.71 GiB peak total RSS, 15.56 GiB target.
- No incremental plus `CARGO_PROFILE_TEST_DEBUG=0` and `CARGO_PROFILE_DEV_DEBUG=0`: 6.47 GiB peak total RSS, 6.10 GiB target.

Trade-off:

- Large disk win.
- Large compile-memory win.
- Worse debugger experience.
- Worse symbolic stack traces and less source/line data in compiled artifacts.
- Acceptable for a capacity gate whose job is to prove tests pass, not to debug failures interactively.

Recommendation: use for Daytona workspace gates. Keep local default debuginfo if developer debugging is more important than disk.

### `strip = "symbols"`

Effect, measured with no debug and no incremental:

- No debug/no incremental: 6.10 GiB target, 6.47 GiB peak total RSS.
- No debug/strip/no incremental: 5.31 GiB target, 6.25 GiB peak total RSS.

Trade-off:

- Modest additional disk win after debuginfo is gone.
- Can make post-failure symbolization worse.
- Fine for ephemeral CI/Daytona target dirs.

Recommendation: include in Daytona env. It is not the main lever, but it helps.

### Cargo job count: `-j`, `CARGO_BUILD_JOBS`, or `build.jobs`

Effect with the best disk profile:

- Default jobs: 6.25 GiB peak total RSS, 71.008 s.
- `-j 2`: 4.21 GiB peak total RSS, 227.706 s.
- `-j 1`: 3.16 GiB peak total RSS, 442.040 s.

Trade-off:

- This is the clearest RAM dial.
- It does not materially change final target size.
- It makes clean builds much slower.
- `-j 2` looks like the practical compromise for an 8 GiB Daytona worker.
- `-j 1` is the emergency setting when avoiding OOM matters more than time.

Recommendation:

```sh
# balanced constrained-worker build
cargo test --workspace --locked --no-run -j 2

# emergency low-memory build
cargo test --workspace --locked --no-run -j 1
```

For persistent config, Cargo supports:

```toml
# .cargo/config.toml or an injected Daytona-only config
[build]
jobs = 2
```

Prefer command-line `-j 2` or a Daytona-only config over committing a repo-wide low job count. A repo-wide `jobs = 2` would punish local machines that can build faster.

## Settings Not Worth Trying First

### LTO

Do not use LTO for this gate. `lto = "thin"` or full LTO is useful for optimized release binaries, not debug/test capacity gates. It usually increases compile time and memory pressure.

### Higher `opt-level`

Keep test/dev at `opt-level = 0` unless a specific test needs optimized runtime. Higher optimization usually costs more compile memory and time.

### `codegen-units = 1`

Avoid this for constrained debug/test builds. Fewer codegen units can improve optimized binary quality but usually hurts parallelism flexibility and can increase memory/time pressure for a single rustc process. The current pressure is already dominated by large rustc processes plus concurrency.

### `split-debuginfo`

On Linux, split debuginfo changes where debug data lands; it is not as direct a disk reduction as `debug = 0`. Once `debug = 0` is used, there is little left for split debuginfo to solve in the Daytona gate.

## Suggested Daytona Build Ladder

Use this order so the constrained worker fails early and informatively:

```sh
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_PROFILE_DEV_STRIP=symbols

# First: build test binaries under a RAM cap.
cargo test --workspace --locked --no-run -j 2

# If RAM still spikes too high, retry once with:
cargo clean
cargo test --workspace --locked --no-run -j 1

# If the no-run gate fits, run the exact test gate.
cargo test --workspace --locked -- --test-threads=1
```

If the full test gate approaches disk exhaustion, do not keep rerunning focused tests in the same target dir. Either clean first, split by package groups, or move `CARGO_TARGET_DIR` to a unique per-worker volume path and measure the FUSE slowdown.

## Cargo.toml Options To Consider Later

A Daytona/CI profile encoded directly in the workspace root would look like this:

```toml
[profile.test]
debug = 0
strip = "symbols"
incremental = false

# Optional, if dev artifacts are still pulled into the same gate and remain large.
[profile.dev]
debug = 0
strip = "symbols"
incremental = false
```

Cargo does not let stable custom profiles replace `test` for `cargo test` as cleanly as an env-wrapped command, so the low-risk route is an explicit Daytona script or documented env block first.

Do not commit a global `[build] jobs = 1` or `jobs = 2` unless the repository wants slow local builds everywhere. Use `-j` for constrained workers.

## Recommendation

For the next Daytona attempt, use:

```sh
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols
export CARGO_PROFILE_DEV_STRIP=symbols
cargo test --workspace --locked --no-run -j 2
```

Then run the full workspace test with the same profile once the no-run gate passes and disk is still healthy.

Expected local shape for `--no-run -j 2`:

- Target: 5.31 GiB
- Peak total RSS: 4.21 GiB
- Time: 227.706 s

Expected local shape for full test with default Cargo jobs under the same profile:

- Target: 9.54 GiB
- Peak total RSS: 6.97 GiB
- Time: 256.030 s

The memory story is better than the disk story: `-j 2` gives a clear 8 GiB-worker path for compilation. The disk story remains tight for the full exact workspace test and should be monitored live.

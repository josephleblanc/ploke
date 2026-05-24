# 2026-05-23 Daytona Remote Eval Workflow Notes

Short-lived active note for getting this checkout usable as a Daytona-backed
remote execution environment for workspace tests and later parallel
`ploke-eval` loop runs.

Related risk register:
[`2026-05-24_daytona-serverless-risk-register.md`](2026-05-24_daytona-serverless-risk-register.md).

## Goal

Use Daytona sandboxes as repeatable eval workers:

1. A sandbox created from the `ploke-nix-eval` snapshot can build the workspace
   test binaries.
2. We can identify the exact remaining condition for `cargo test --workspace`
   to pass in that environment.
3. Later workers can run `ploke-eval` loop jobs without sharing mutable run
   state or expensive build/cache directories incorrectly.

## Daytona Facts To Preserve

- Sandboxes are isolated runtime environments with dedicated kernel,
  filesystem, network stack, vCPU, RAM, and disk. Current documented defaults
  are 1 vCPU, 1 GiB RAM, and 3 GiB disk; the documented per-sandbox maximum is
  4 vCPU, 8 GiB RAM, and 10 GiB disk. The current `ploke-nix-eval` snapshot is
  already at that max shape.
  Source: <https://www.daytona.io/docs/en/sandboxes/>
- Snapshots are OCI/Docker-compatible sandbox templates. Daytona can create
  them from public images, local images, local Dockerfiles, private registries,
  or the declarative builder. A snapshot must be `Active` before it can be used.
  Source: <https://www.daytona.io/docs/en/snapshots/>
- Daytona's snapshot docs explicitly discourage moving image tags like
  `latest`, `lts`, or `stable` for reproducibility. The local
  `rust-toolchain.toml` is now pinned to `1.94.0`; the remaining pinning risks
  are the base image tag and any bootstrap installs that bypass `flake.lock`.
  Source: <https://www.daytona.io/docs/en/snapshots/>
- Process execution supports command strings with working directory, timeout,
  and environment-variable options. Long-running or interactive jobs can use
  process sessions.
  Source: <https://www.daytona.io/docs/en/process-code-execution/>
- Volumes are FUSE-backed, S3-compatible shared mounts. They persist
  independently of sandbox lifecycle and can be mounted into multiple sandboxes,
  but they are slower than local sandbox filesystems and concurrent writes to
  the same path are last-writer-wins rather than transactional.
  Source: <https://www.daytona.io/docs/en/volumes/>
- Resource and rate limits are organization-wide. Running sandboxes consume
  CPU, memory, and storage; stopped sandboxes still consume storage; archived
  and deleted sandboxes do not count against the same active resource pool.
  Source: <https://www.daytona.io/docs/en/limits/>

## Current Repo State Checked

- CWD: `/home/brasides/code/ploke_daytona`
- Git metadata is currently healthy after recreating this checkout as a real
  worktree from `/home/brasides/code/ploke`. `git status --short --branch`
  reports `## daytona/setup`.
- Existing Daytona/Nix files:
  - `Dockerfile.daytona-nix`
  - `flake.nix`
  - `flake.lock`
  - `rust-toolchain.toml`
- `cargo test --workspace --no-run` passed locally in this checkout outside the
  Nix shell and built all workspace test binaries from the existing local cache.
- `cargo test --workspace --no-default-features --no-run` also built
  successfully locally.
- A focused rerun of the four failing `ploke-embed` OpenRouter provider unit
  tests passed when localhost binding was allowed. Their earlier failure in the
  Codex tool sandbox was caused by `httpmock` failing to bind
  `127.0.0.1:0`, not by provider parsing logic.

Do not paste provider or Daytona API key values into docs. This environment had
provider/Daytona credential variables present during the probe, but the values
were intentionally not recorded here.

## Setup Matrix

| Surface | Current signal | Scratch policy | Useful checks | Do not infer |
| --- | --- | --- | --- | --- |
| Local host | `rustc 1.94.0` and `cargo 1.94.0` are available. `/nix` is absent and `nix` is not in `PATH`. Docker daemon is healthy only when accessed outside the Codex sandbox. Docker root is `/home/docker-data`. | Use paths under `/home`, preferably this checkout's ignored `target/daytona-scratch/`. Do not use `/tmp` for this setup lane. | Disk layout, Docker daemon health, local build gates, Git/worktree repair. | Do not treat Codex sandbox network or bind failures as local host failures. |
| Codex tool sandbox | Can read/write this checkout and `/home/brasides/.codex/memories`. Network and loopback bind are restricted by default. Git status now works in this recreated worktree. | Use `target/daytona-scratch/` if a command must create state. Set `TMPDIR`, `XDG_CONFIG_HOME`, and `PLOKE_EVAL_HOME` explicitly. | Cheap file inspection, command dry runs that do not require network or listener sockets, focused classification with explicit escalation. | Do not use it as proof that Daytona can or cannot bind localhost, reach providers, or run Docker. |
| Daytona API | CLI v0.179.0 can list sandboxes, snapshots, and volumes when network access is allowed. `ploke-nix-eval` snapshot was active; `ploke-cache` volume was ready; two sandboxes were stopped. | API calls do not need repo scratch. Avoid recording secrets. | `daytona list -f json`, `daytona snapshot list -f json`, `daytona volume list -f json`. | Do not assume registry state from CLI; this CLI has no `daytona registry` command. |
| Daytona no-op sandbox | Existing `dt-smoke-1779528830` started, executed `pwd; whoami; sleep 2; echo noop-ok`, and stopped successfully. | No repo scratch needed for the no-op check. | Start, exec a tiny command, stop, then confirm stopped/backup state. | Do not leave a sandbox running just because the exec worked. |
| Daytona Rust sandbox | `ploke-nix-eval` snapshot is active and shaped for 4 vCPU, 8 GiB RAM, 10 GiB disk. It was built from `Dockerfile.daytona-nix`. | Inside the sandbox use `/workspace/.scratch/...`, not `/tmp`, for temp/cache/eval state. Keep `target/` and active DBs off shared volumes until measured. | Clone or sync repo, open Nix shell, run build gate, then run selected test gate. | Do not treat a snapshot being active as proof the current repo tests pass inside it. |
| Daytona volume | `ploke-cache` exists and was ready. | Use only for read-mostly or copy-at-end artifacts until contention is tested. | Mount only after a single-sandbox baseline is known. | Do not put active `target/`, sccache, Cozo/SQLite DBs, or mutable child worktrees on it yet. |

## Current Blockers

### Checkout Identity

Resolved locally after recreating `/home/brasides/code/ploke_daytona` as a real
worktree from `/home/brasides/code/ploke`. Keep this check in the runbook
because it is still a required preflight before commands that depend on branch
identity, worktree cleanliness, or `git rev-parse`.

Minimal next check:

```sh
sed -n '1p' .git
ls -la /home/brasides/code/ploke/.git/worktrees/ploke_daytona
git status --short --branch
```

If the worktree metadata is missing again, recreate this checkout instead of
treating it as the branch authority.

### Nix Shell Materialization

Plain `nix develop .#eval -c ...` failed in this shell because
`nix-command flakes` were not enabled. Running with explicit feature flags got
past that local config issue:

```sh
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c true
```

Inside this tool sandbox, Nix also needed writable cache/socket access outside
the default filesystem sandbox. With that allowed, the shell attempted to fetch
and build the Rust toolchain implied by `rust-toolchain.toml` and then failed
because `/` was full:

```text
/dev/nvme1n1p2  30G  29G  0  100% /
```

That historical failure involved `rust-minimal-1.95.0`, which was a symptom of
`channel = "stable"` drifting. The local `rust-toolchain.toml` is now pinned to
`1.94.0`; the snapshot still needs to be rebuilt and checked against that pin.

### Exact Workspace Test Policy

`cargo test --workspace --no-run` is a build gate and currently passes here.
It does not prove the exact workspace test run is green.

Exact `cargo test --workspace` is currently a live-provider-sensitive gate
because these crates enable `live_api_tests` by default:

- `crates/ingest/ploke-embed/Cargo.toml`
- `crates/ploke-tui/Cargo.toml`
- `crates/ploke-eval/Cargo.toml`

One important live test in `crates/ploke-tui/src/app/commands/unit_tests/mod.rs`
is intentionally not skip-gated when `live_api_tests` is enabled:
`live_google_harness_router_command_runs_list_dir_through_llm_manager`.

That means a clean, provider-free "offline workspace pass" is not the same as
today's exact `cargo test --workspace`. To make exact workspace tests a
non-live setup gate, we likely need a repo change that removes live API tests
from default features or moves the no-skip live command-harness test behind an
explicit ignored/strict-live invocation. Until then, exact `cargo test
--workspace` should be treated as a live route/auth/quota gate.

## Proposed Daytona Worker Layout

Use one sandbox per eval worker at first. Do not try to run many loop workers in
one 4 vCPU / 8 GiB / 10 GiB sandbox until the single-worker loop is stable.

Suggested filesystem policy:

- Keep repo checkout under `/workspace/ploke`.
- Keep `CARGO_TARGET_DIR` on local sandbox storage or tmpfs, not on a Daytona
  FUSE volume.
- Keep `SCCACHE_DIR` local to the sandbox at first. A shared mutable sccache on
  a FUSE volume is more likely to create correctness and lock contention than
  useful speed.
- Set a unique `PLOKE_EVAL_HOME` per worker, for example:

```sh
export PLOKE_EVAL_HOME=/workspace/.ploke-eval/daytona-worker-${DAYTONA_WORKER_ID:-manual}
```

Use a Daytona volume only for things that are either read-mostly or
append/sync-at-end:

- durable campaign exports
- compact run records selected for review
- downloaded datasets or repo tarballs if we validate FUSE performance

Do not put these on a shared volume until we test contention:

- `target/`
- live Cozo/SQLite/database files
- active git worktrees being mutated by children
- sccache directories

## Candidate Setup Commands

### Local Or Codex-Sandbox Scratch

Use an ignored scratch area under `target/` for local probes:

```sh
export PLOKE_SCRATCH="$PWD/target/daytona-scratch"
mkdir -p "$PLOKE_SCRATCH"/{tmp,xdg,eval-home,cargo-target}

export TMPDIR="$PLOKE_SCRATCH/tmp"
export XDG_CONFIG_HOME="$PLOKE_SCRATCH/xdg"
export PLOKE_EVAL_HOME="$PLOKE_SCRATCH/eval-home"
export CARGO_TARGET_DIR="$PLOKE_SCRATCH/cargo-target"
```

The Codex tool sandbox may still block localhost listeners unless the command is
explicitly allowed outside the sandbox. Classify those failures as environment
failures first.

### Daytona Sandbox Smoke

Use an existing stopped smoke sandbox when possible:

```sh
daytona start dt-smoke-1779528830
daytona exec dt-smoke-1779528830 -- sh -lc 'pwd; whoami; sleep 2; echo noop-ok'
daytona stop dt-smoke-1779528830
daytona info dt-smoke-1779528830 -f json
```

Success criteria:

- command exits 0
- output includes the remote cwd, user, and `noop-ok`
- sandbox returns to `state: stopped`

### Daytona Repo Test Skeleton

Run from the repo root inside a Daytona sandbox. Keep scratch under
`/workspace`, not `/tmp`:

```sh
export PLOKE_SCRATCH=/workspace/.scratch/ploke
mkdir -p "$PLOKE_SCRATCH"/{tmp,xdg,eval-home,cargo-target,sccache}

export TMPDIR="$PLOKE_SCRATCH/tmp"
export XDG_CONFIG_HOME="$PLOKE_SCRATCH/xdg"
export PLOKE_EVAL_HOME="$PLOKE_SCRATCH/eval-home"
export CARGO_TARGET_DIR="$PLOKE_SCRATCH/cargo-target"
export SCCACHE_DIR="$PLOKE_SCRATCH/sccache"

nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo test --workspace --no-run

nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  ./target/debug/ploke-eval doctor
```

After the build gate is green and we intentionally allow live provider use:

```sh
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo test --workspace -- --test-threads=1
```

That last command may make real provider calls with the current default feature
set. Use it only when route/auth/quota are intended to be part of the gate.

## Step-by-Step Runbook Draft

1. Local host health check
   - Verify `/`, `/home`, Docker root, and Nix presence.
   - Expected today: `/` is small and tight, `/home` has room, Docker root is
     under `/home`, and local Nix is absent after cleanup.

2. Checkout identity check
   - Verify `/home/brasides/code/ploke_daytona` is still a real Git worktree.
   - Stop if `.git` points at missing worktree metadata.

3. Daytona control-plane check
   - Run `daytona list -f json`, `daytona snapshot list -f json`, and
     `daytona volume list -f json`.
   - Expected today: `ploke-nix-eval` active, `ploke-cache` ready, no running
     sandboxes unless intentionally started.

4. Daytona no-op check
   - Start a stopped smoke sandbox, execute a tiny sleep/echo command, stop it,
     and confirm it is stopped.

5. Snapshot/Nix check
   - Use a `ploke-nix-eval` sandbox and confirm `nix develop .#eval -c true`
     works without pulling a drifting Rust toolchain at runtime.
   - If this fails, fix the snapshot/toolchain before workspace tests.

6. Build gate
   - Run `cargo test --workspace --no-run` inside the Daytona sandbox using
     `/workspace/.scratch/ploke` for scratch state.
   - This only proves test binaries build.

7. Offline test gate
   - Decide the exact command after default-feature/live-test policy is cleaned
     up. Candidate:

     ```sh
     cargo test --workspace --no-default-features -- --test-threads=1
     ```

8. Exact workspace test gate
   - Run `cargo test --workspace -- --test-threads=1` only when live
     route/auth/quota are intended to be part of the gate.

9. Automation pass
   - Automate only steps that have stable success criteria and known scratch
     roots. Keep destructive cleanup, live provider tests, and shared-volume
     writes manual until the single-worker path is repeatable.

## Recommended Next Decisions

1. Rebuild the `ploke-nix-eval` snapshot after the worktree/toolchain updates,
   then confirm the Nix dev shell opens without materializing new Rust packages
   at sandbox runtime.
2. Decide whether exact `cargo test --workspace` should be a live test by
   design. If not, move `live_api_tests` out of default features before using
   workspace tests as the pre-setup gate.
3. For parallel `ploke-eval` loops, standardize per-worker `PLOKE_EVAL_HOME`
   and write only compact review artifacts to a shared volume.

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
- Daytona file operations include an upload API. In practice, this was the
  reliable repo/model-cache ingress path; raw SSH tar streams had hung in this
  setup lane.
  Source: <https://www.daytona.io/docs/en/file-system-operations/>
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
- 2026-05-24 non-Google Daytona check: `ploke-nix-eval` can create/start a new
  sandbox without a volume. Creating with the volume name
  `ploke-cache:/...` failed with a Daytona internal error, but creating with the
  volume ID `9fb9db2c-e605-4dca-adc3-a9e982ec4c74:/home/daytona/volume`
  succeeded. A marker file persisted across deleting one volume-mounted sandbox
  and reading it from a fresh volume-mounted sandbox.
- 2026-05-24 CLI note: Daytona CLI `v0.179.0` reported an API version mismatch
  with API `v0.180.0`.
- 2026-05-24 source-corpus note: this worktree does not currently have
  `tests/fixture_github_clones/corpus`. The recovered `/home/brasides/code/ploke`
  checkout has `serde` at 3.1 MiB and `axum` at 4.7 MiB; `tokio` is not present.
  These are source fixtures for parser/indexing tests, not crates we need to
  compile, so they are good candidates for a read-only Daytona volume input.
- 2026-05-24 local exact workspace gate: after symlinking
  `tests/fixture_github_clones/corpus` to
  `/home/brasides/code/github_clones/ploke-corpus`, the exact local command
  `TMPDIR=$PWD/target/daytona-scratch/tmp cargo test -q --workspace --locked -- --test-threads=1`
  passed. This was run outside the Codex tool sandbox because some tests bind
  localhost.
- 2026-05-24 live Daytona repo import: uploaded a 14 MiB repo tarball and a
  17 MiB `serde`/`axum` corpus tarball through Daytona file upload, extracted
  them to `/workspace/ploke` and
  `/home/daytona/volume/fixture_github_clones/corpus`, then ran `git init` and
  committed the imported source at `/workspace/ploke`.
- 2026-05-24 live Daytona Nix/Cargo signal: `nix develop .#eval -c true`
  succeeded in the sandbox. With `CARGO_INCREMENTAL=0`,
  `CARGO_PROFILE_TEST_DEBUG=0`, and `CARGO_PROFILE_TEST_STRIP=symbols`,
  `cargo test -q --workspace --no-run --locked` passed and left about 2.1 GiB
  free on the 10 GiB sandbox disk.
- 2026-05-24 live Daytona fixture signal: the first exact workspace test failed
  in `ploke-db` because checkout-local backup DBs were path-bound to
  `/home/brasides/...`. Regenerating all five registered backup DB fixtures in
  the sandbox passed after seeding the local Hugging Face model cache.
- 2026-05-24 live Daytona exact workspace signal: after source corpus and backup
  DB setup, `cargo test -q --workspace --locked -- --test-threads=1` reached
  `ploke-eval --lib` and failed with six tests remaining: five temporary-Git
  tests needed a sandbox Git author identity, and one historical replay test
  referenced a host artifact under `/home/brasides/.ploke-eval/...`.
- 2026-05-24 disk signal: adding the Git identity and rerunning focused
  `cargo test -q -p ploke-eval --lib --locked -- --test-threads=1` in the same
  10 GiB sandbox filled the disk while writing `libcandle_transformers...rlib`.
  The remote scratch `cargo-target` and `sccache` were removed afterward,
  returning the sandbox to about 8.1 GiB free.

Do not paste provider or Daytona API key values into docs. This environment had
provider/Daytona credential variables present during the probe, but the values
were intentionally not recorded here.

## Setup Matrix

| Surface | Current signal | Scratch policy | Useful checks | Do not infer |
| --- | --- | --- | --- | --- |
| Local host | `rustc 1.94.0` and `cargo 1.94.0` are available. `/nix` is absent and `nix` is not in `PATH`. Docker daemon is healthy only when accessed outside the Codex sandbox. Docker root is `/home/docker-data`. | Use paths under `/home`, preferably this checkout's ignored `target/daytona-scratch/`. Do not use `/tmp` for this setup lane. | Disk layout, Docker daemon health, local build gates, Git/worktree repair. | Do not treat Codex sandbox network or bind failures as local host failures. |
| Codex tool sandbox | Can read/write this checkout and `/home/brasides/.codex/memories`. Network and loopback bind are restricted by default. Git status now works in this recreated worktree. | Use `target/daytona-scratch/` if a command must create state. For local workspace gates, set only `TMPDIR` unless a specific command needs an app path. Do not fake `HOME`, XDG, or Cargo paths. | Cheap file inspection, command dry runs that do not require network or listener sockets, focused classification with explicit escalation. | Do not use it as proof that Daytona can or cannot bind localhost, reach providers, or run Docker. |
| Daytona API | CLI v0.179.0 can list sandboxes, snapshots, and volumes when network access is allowed. `ploke-nix-eval` snapshot was active; `ploke-cache` volume was ready; two sandboxes were stopped. | API calls do not need repo scratch. Avoid recording secrets. | `daytona list -f json`, `daytona snapshot list -f json`, `daytona volume list -f json`. | Do not assume registry state from CLI; this CLI has no `daytona registry` command. |
| Daytona no-op sandbox | Existing `dt-smoke-1779528830` started, executed `pwd; whoami; sleep 2; echo noop-ok`, and stopped successfully. | No repo scratch needed for the no-op check. | Start, exec a tiny command, stop, then confirm stopped/backup state. | Do not leave a sandbox running just because the exec worked. |
| Daytona Rust sandbox | `ploke-nix-eval` snapshot is active and shaped for 4 vCPU, 8 GiB RAM, 10 GiB disk. It was built from `Dockerfile.daytona-nix`. No-run workspace build passed with slim test-profile settings, but iterative reruns can still fill 10 GiB. | Inside the sandbox use `/workspace/.scratch/...`, not `/tmp`, for temp/cache/eval state. Keep `target/` local for the first measurement, and clean between materially different Cargo gates unless using a unique volume target. | Import repo, initialize Git, open Nix shell, seed corpus/model/backup fixtures, run build gate, then run selected test gate. | Do not treat a snapshot being active or a no-run build passing as proof the exact workspace test passes. |
| Daytona volume | `ploke-cache` exists and was ready. Volume-mounted create worked only with the volume ID, not the name. It now holds corpus input and a reusable `hf-all-minilm-cache.tar.gz` seed. | Use unique per-run/per-worker prefixes for mutable paths. Keep read-mostly fixtures and model/cache tarballs here. | Mount with `9fb9db2c-e605-4dca-adc3-a9e982ec4c74:/home/daytona/volume`, write/read a marker, seed corpus/HF cache, then clean up temporary sandboxes. | Do not infer name-based mount syntax works from the CLI help; it returned an internal error here. |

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

The local Daytona branch now removes `live_api_tests` from the default features
for these crates:

- `crates/ingest/ploke-embed/Cargo.toml`
- `crates/ploke-tui/Cargo.toml`
- `crates/ploke-eval/Cargo.toml`

One important live test in `crates/ploke-tui/src/app/commands/unit_tests/mod.rs`
is intentionally not skip-gated when `live_api_tests` is enabled:
`live_google_harness_router_command_runs_list_dir_through_llm_manager`.

That should make exact `cargo test --workspace` provider-free by default once
the branch is used. Live provider checks should be invoked explicitly with
`--features live_api_tests` and the relevant ignored/strict-live commands.

### Source Corpus Fixtures

Default `syn_parser` tests still assume a source corpus at
`tests/fixture_github_clones/corpus`. A fresh checkout without that path fails
once `cargo test --workspace --locked -- --test-threads=1` reaches
`syn_parser --test mod`. The missing fixtures are small:

- `serde`: 3.1 MiB in `/home/brasides/code/ploke`
- `axum`: 4.7 MiB in `/home/brasides/code/ploke`
- `tokio`: absent in the recovered checkout; currently only ignored tests
  should require it.

For Daytona, treat this corpus as read-mostly input data on the volume. Do not
try to compile these fixture workspaces as part of setup; the workspace tests
only parse/index them.

Local validation now uses this ignored symlink:

```sh
tests/fixture_github_clones/corpus -> /home/brasides/code/github_clones/ploke-corpus
```

With that symlink and `TMPDIR` under `target/daytona-scratch/tmp`, the exact
workspace test command passed locally on 2026-05-24.

### Backup DB And Local Embedding Cache

Default workspace tests use checkout-local backup DB fixtures under
`tests/backup_dbs/local/<stem>__root-<hash>.sqlite`. These files are ignored and
path-sensitive. The local copies from `/home/brasides/...` were rejected in
Daytona because the sandbox root is `/workspace/ploke`.

The fixture regeneration gate is:

```sh
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask recreate-backup-db --fixture fixture_nodes_canonical
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask recreate-backup-db --fixture fixture_nodes_local_embeddings
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask recreate-backup-db --fixture ploke_db_primary
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask recreate-backup-db --fixture ws_fixture_01_canonical
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask recreate-backup-db --fixture ws_fixture_01_member_single
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask verify-backup-dbs
```

The local-embedding fixture needs the
`sentence-transformers/all-MiniLM-L6-v2` Hugging Face model. Current code calls
`hf_hub::api::sync::Api::new()`, which uses `$HOME/.cache/huggingface/hub`
through `dirs::home_dir()` and does not honor `HF_HOME`. In the current Daytona
sandbox the process user is `root`, so the effective cache path is
`/root/.cache/huggingface/hub`.

The successful live setup seeded that path from a local 80 MiB tarball stored on
the Daytona volume:

```sh
mkdir -p /root/.cache/huggingface
tar -xzf /home/daytona/volume/hf-cache/hf-all-minilm-cache.tar.gz \
  -C /root/.cache/huggingface
```

Longer term, prefer changing the embedder to use `ApiBuilder::from_env()` or an
explicit configured cache directory instead of relying on the sandbox user's
home directory.

### Remaining Exact-Test Failures

After corpus and backup DB setup, the Daytona workspace test reached
`ploke-eval --lib` and failed on six tests:

- Five broad-harness tests failed because temporary Git repos tried to commit
  without an author identity:
  `git commit --no-gpg-sign -m <message> -- <paths>` exited 128 with
  `Author identity unknown`.
- One historical replay test failed because it reads
  `/home/brasides/.ploke-eval/campaigns/p1-broad-batch-admission-20260518-2/...`
  directly.

Setting sandbox-level Git identity is enough setup for the first class:

```sh
git config --global user.email daytona-test@example.invalid
git config --global user.name daytona-test
```

The better code fix is for tests that create temporary Git repositories to set
repo-local author identity in the temp repo helper. The hardcoded historical
artifact test should either use a checked-in replay fixture, use
`PLOKE_EVAL_HOME`, or skip behind an explicit host-artifact opt-in.

## Proposed Daytona Worker Layout

Use one sandbox per eval worker at first. Do not try to run many loop workers in
one 4 vCPU / 8 GiB / 10 GiB sandbox until the single-worker loop is stable.

Suggested filesystem policy:

- Keep repo checkout under `/workspace/ploke`.
- Keep `CARGO_TARGET_DIR` local to `/workspace/.scratch/ploke/cargo-target` for
  the first measured gate, with `CARGO_INCREMENTAL=0`,
  `CARGO_PROFILE_TEST_DEBUG=0`, and `CARGO_PROFILE_TEST_STRIP=symbols`.
- If iterative reruns or larger test profiles overflow the 10 GiB sandbox disk,
  move `CARGO_TARGET_DIR` to a unique volume-backed per-run/per-worker path.
  The path must not be shared by concurrent workers.
- Keep `SCCACHE_DIR` local to the sandbox at first. A shared mutable sccache on
  a FUSE volume is more likely to create correctness and lock contention than
  useful speed.
- Set a unique `PLOKE_EVAL_HOME` per worker. For the first serverless path this
  should be on the Daytona volume, with one mutable subtree per run/worker:

```sh
export PLOKE_EVAL_HOME=/home/daytona/volume/eval-home/${PLOKE_RUN_ID:-manual-run}/${DAYTONA_WORKER_ID:-manual}
```

Use a Daytona volume first for read-mostly inputs, copy-at-end outputs, and
per-worker mutable subtrees with a single writer:

- per-worker eval homes for the initial functional serverless path
- durable campaign exports
- compact run records selected for review
- read-mostly parser/eval target corpora, including
  `fixture_github_clones/corpus/{serde,axum}`
- downloaded datasets or repo tarballs if we validate FUSE performance

Do not put these on a shared volume until we test contention:

- `target/`
- live Cozo/SQLite/database files shared by multiple workers
- active git worktrees being mutated by multiple workers
- sccache directories

## Candidate Setup Commands

### Local Or Codex-Sandbox Scratch

Use an ignored scratch area under `target/` for local probes. Keep this narrow:
local workspace gates should not fake `HOME`, XDG, `CARGO_HOME`, or
`CARGO_TARGET_DIR`.

```sh
export PLOKE_SCRATCH="$PWD/target/daytona-scratch"
mkdir -p "$PLOKE_SCRATCH/tmp"

export TMPDIR="$PLOKE_SCRATCH/tmp"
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
`/workspace`, not `/tmp`. This skeleton intentionally avoids changing `HOME`,
XDG, `CARGO_HOME`, or `RUSTUP_HOME`.

```sh
export PLOKE_SCRATCH=/workspace/.scratch/ploke
export PLOKE_VOLUME_ROOT=/home/daytona/volume
export PLOKE_RUN_ID=${PLOKE_RUN_ID:-manual-run}
export DAYTONA_WORKER_ID=${DAYTONA_WORKER_ID:-manual}
mkdir -p "$PLOKE_SCRATCH"/{tmp,sccache}

export TMPDIR="$PLOKE_SCRATCH/tmp"
export PLOKE_EVAL_HOME="$PLOKE_VOLUME_ROOT/eval-home/$PLOKE_RUN_ID/$DAYTONA_WORKER_ID"
export CARGO_TARGET_DIR="$PLOKE_SCRATCH/cargo-target"
export SCCACHE_DIR="$PLOKE_SCRATCH/sccache"
export CARGO_INCREMENTAL=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_PROFILE_TEST_STRIP=symbols

git config --global user.email daytona-test@example.invalid
git config --global user.name daytona-test

mkdir -p tests/fixture_github_clones
if [ ! -e tests/fixture_github_clones/corpus ]; then
  ln -s "$PLOKE_VOLUME_ROOT/fixture_github_clones/corpus" \
    tests/fixture_github_clones/corpus
fi

mkdir -p /root/.cache/huggingface
tar -xzf "$PLOKE_VOLUME_ROOT/hf-cache/hf-all-minilm-cache.tar.gz" \
  -C /root/.cache/huggingface

nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo test --workspace --no-run --locked

nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo xtask verify-backup-dbs
```

If backup DB verification fails because checkout-local DBs are absent or
path-bound to another root, regenerate the five registered fixtures in the
sandbox before running the exact workspace gate.

After the build and fixture gates are green:

```sh
nix --extra-experimental-features 'nix-command flakes' develop .#eval -c \
  cargo test --workspace --locked -- --test-threads=1
```

Live provider checks should be separate commands with explicit
`--features live_api_tests` and intentional route/auth/quota setup.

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
   - Current CLI/API mismatch warning is acceptable for listing, but keep it in
     mind if create/mount behavior is surprising.

4. Daytona no-op check
   - Start a stopped smoke sandbox, execute a tiny sleep/echo command, stop it,
     and confirm it is stopped.
   - For volume-mounted sandboxes, use the volume ID form:

     ```sh
     daytona create --snapshot ploke-nix-eval \
       --volume 9fb9db2c-e605-4dca-adc3-a9e982ec4c74:/home/daytona/volume
     ```

5. Snapshot/Nix check
   - Use a `ploke-nix-eval` sandbox and confirm `nix develop .#eval -c true`
     works without pulling a drifting Rust toolchain at runtime.
   - If this fails, fix the snapshot/toolchain before workspace tests.

6. Build gate
   - Run `cargo test --workspace --no-run --locked` inside the Daytona sandbox
     using `/workspace/.scratch/ploke` for local scratch and a unique
     volume-backed target dir if needed.
   - This only proves test binaries build.

7. Source fixture gate
   - Ensure `tests/fixture_github_clones/corpus/{serde,axum}` resolves from the
     repo root, preferably by symlinking to the mounted Daytona volume.
   - Expected small input size from the recovered local checkout: about 7.7 MiB
     total for `serde` and `axum`.

8. Backup DB and model-cache gate
   - Seed the local Hugging Face model cache or make the embedder use an
     explicit cache path.
   - Run `cargo xtask verify-backup-dbs`; if it fails, recreate all five
     registered fixtures in the sandbox and verify again.

9. Git identity gate
   - Configure a throwaway sandbox Git author identity or fix the temp-repo
     helpers to set repo-local author identity.

10. Offline test gate
   - Run exact workspace tests after the build gate:

     ```sh
     cargo test --workspace --locked -- --test-threads=1
     ```

11. Sandbox communication smoke
   - Use `crates/ploke-sandbox-ipc` before wiring this into `ploke-eval`.
   - Preview-proxy path: run `ploke-sandbox-ipc serve --bind 0.0.0.0:3000`
     in sandbox A, get a signed URL with `daytona preview-url`, then run
     `ploke-sandbox-ipc curl-ping --url <signed-preview-url>` in sandbox B.
   - Direct TCP path: run the same server in sandbox A and
     `ploke-sandbox-ipc ping --connect <sandbox-a-ip>:3000` from sandbox B.
     Treat failure here as evidence that the first remote parent-child transport
     should be preview/API mediated instead of raw sandbox-to-sandbox TCP.

12. Exact workspace test gate
   - Run live provider tests only with explicit `live_api_tests` features and
     route/auth/quota intentionally configured.

13. Automation pass
   - Automate only steps that have stable success criteria and known scratch
     roots. Keep destructive cleanup, live provider tests, and shared-volume
     writes manual until the single-worker path is repeatable.

## Recommended Next Decisions

1. Rebuild the `ploke-nix-eval` snapshot after the worktree/toolchain updates,
   then confirm the Nix dev shell opens without materializing new Rust packages
   at sandbox runtime.
2. For parallel `ploke-eval` loops, standardize per-worker `PLOKE_EVAL_HOME`
   and write only compact review artifacts to a shared volume.

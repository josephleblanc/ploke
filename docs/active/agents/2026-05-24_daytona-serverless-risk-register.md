# 2026-05-24 Daytona Serverless Risk Register

Short active report for moving from a single Daytona workspace-test sandbox
toward serverless `ploke-eval` workers. This synthesizes five read-only
sub-agent passes plus local file checks in `/home/brasides/code/ploke_daytona`.

Related:

- [`2026-05-23_daytona-remote-eval-workflow.md`](2026-05-23_daytona-remote-eval-workflow.md)
- Daytona sandboxes docs: <https://www.daytona.io/docs/en/sandboxes/>
- Daytona snapshots docs: <https://www.daytona.io/docs/en/snapshots/>
- Daytona file operations docs: <https://www.daytona.io/docs/en/file-system-operations/>
- Daytona process execution docs: <https://www.daytona.io/docs/en/process-code-execution/>
- Daytona volumes docs: <https://www.daytona.io/docs/en/volumes/>

## Verdict

A single Daytona sandbox is a reasonable next target for basic workspace-test
smoke runs. The harder serverless boundary is not Nix by itself. It is that
Prototype 1 currently assumes local mutable Git worktrees, local `cargo`
builds, local child processes, and shared local artifact directories.

Treat the first Daytona milestone as:

1. start from a healthy snapshot;
2. clone or sync the repo into `/workspace/ploke`;
3. force all mutable state under per-worker scratch paths;
4. run an offline build/test gate;
5. only then turn on live provider routes.

Do not let multiple workers write the same eval home, DB path, child worktree,
`target/`, or sccache directory. For the first functional serverless target,
`PLOKE_EVAL_HOME` should be mandatory and volume-backed, but it must use a
unique per-run/per-worker prefix so one worker owns its mutable subtree.

## Checked Inputs

- Curie: filesystem assumptions, `$HOME`, XDG, backup DBs, eval home paths.
- Pascal: Docker/Nix/Cargo/snapshot/cache risks.
- Dewey: Git worktree, process, child runtime, and source identity risks.
- Kierkegaard: provider secrets, live tests, loopback listeners, and network.
- Lagrange: persistence, DB snapshots, artifact registry, and volume policy.
- Local checks: `git status --short --branch`, `rg` over code/docs/config, and
  the Daytona workflow doc.
- 2026-05-24 live Daytona checks, excluding Google auth:
  - `ploke-nix-eval` is active and can create/start a new sandbox.
  - `ploke-cache` volume is ready.
  - Volume-mounted sandbox creation failed with volume name syntax but worked
    with volume ID syntax:
    `9fb9db2c-e605-4dca-adc3-a9e982ec4c74:/home/daytona/volume`.
  - A marker persisted across deleting one volume-mounted sandbox and reading it
    from a fresh one.
  - Temporary smoke sandboxes were deleted afterward.
- 2026-05-24 later live Daytona workspace-test attempt:
  - Uploaded repo, source corpus, and an 80 MiB Hugging Face model-cache seed
    through Daytona file upload.
  - Imported source into `/workspace/ploke`, initialized it as a Git repo, and
    mounted/symlinked source corpus from the volume.
  - `cargo test -q --workspace --no-run --locked` passed with slim Cargo
    settings and a local sandbox target dir.
  - Checkout-local backup DB fixture regeneration and `cargo xtask
    verify-backup-dbs` passed after seeding the local embedding model cache.
  - Exact `cargo test -q --workspace --locked -- --test-threads=1` reached
    `ploke-eval --lib` and failed on six tests: five missing Git author identity
    failures and one hardcoded `/home/brasides/.ploke-eval` historical artifact.
  - A focused `ploke-eval --lib` rerun after setting Git identity filled the
    10 GiB disk while rebuilding `candle-transformers`; scratch target/cache
    were cleaned afterward.

The original report was an audit. The 2026-05-24 follow-up added local
manifest/build validation and non-Google Daytona snapshot/volume smoke checks.

## Risk Register

### 1. Snapshot And Nix Shell

Risk: the Daytona image prewarms Nix, not Cargo.

- Evidence: `Dockerfile.daytona-nix` copies only `flake.nix`, `flake.lock`, and
  `rust-toolchain.toml`, then runs `nix develop .#eval -c true`.
- Effect: a fresh sandbox may still spend significant time and disk fetching
  Cargo dependencies or compiling test binaries.
- Action: add a separate measured gate for `cargo fetch --locked` and possibly
  `cargo test --workspace --no-run --locked`. Do not prebuild everything until
  snapshot size and 10G runtime disk pressure are measured.

Live measurement: with `CARGO_INCREMENTAL=0`, `CARGO_PROFILE_TEST_DEBUG=0`, and
`CARGO_PROFILE_TEST_STRIP=symbols`, `cargo test -q --workspace --no-run
--locked` fit in the 10 GiB sandbox and left about 2.1 GiB free. The exact
workspace run then fit far enough to expose real test failures. A later focused
`ploke-eval --lib` rerun in the same sandbox filled the disk while compiling
`candle-transformers`. Treat repeated/variant Cargo gates in one 10 GiB sandbox
as unsafe unless the target dir is cleaned or moved to a unique measured volume
path.

Risk: some snapshot inputs are not fully pinned.

- Evidence: `Dockerfile.daytona-nix` uses `nixos/nix:2.34.7` by tag and installs
  bootstrap tools from moving `github:NixOS/nixpkgs/nixos-25.11#...` URLs, while
  `flake.lock` itself is pinned.
- Effect: rebuilding the same named snapshot can change the base image or
  bootstrap tools.
- Action: pin the base image by digest and install bootstrap tools through the
  locked flake or a pinned nixpkgs revision.

Risk: shell defaults used `/tmp`.

- Evidence: the initial `flake.nix` defaulted `CARGO_TARGET_DIR` and
  `SCCACHE_DIR` under `/tmp`.
- Current local change: `flake.nix` now defaults local scratch under
  `/workspace/.scratch/ploke` in Daytona, or `target/daytona-scratch/nix-shell`
  outside Daytona. If `PLOKE_VOLUME_ROOT` is set, Cargo home and target default
  under the volume with a per-run/per-worker target prefix.
- Remaining action: rebuild the snapshot before relying on these defaults in
  Daytona.

Risk: cache mount detection was too broad.

- Evidence: `Dockerfile.daytona-nix` always creates `/mnt/ploke-cache`, and
  the first `flake.nix` used that path whenever it existed.
- Current local change: `flake.nix` only uses the volume for cache/eval/target
  defaults when `PLOKE_VOLUME_ROOT` is explicitly set.

### 2. Scratch, Home-Relative Display, And Config

Risk: tests and runtime paths change behavior when scratch is under `$HOME`.

- Evidence: `crates/ploke-eval/src/target_registry.rs` rewrites display paths
  under home as `~/...`; the current workspace-test failure was a test expecting
  an absolute temp path.
- Effect: tests can fail because of presentation changes, not because the repo
  logic is wrong.
- Action: fix those tests to accept the intended display contract. Do not hide
  the issue by setting a fake `HOME` for the workspace gate.

Risk: config and registry defaults write under user config.

- Evidence: TUI config defaults use `dirs::config_dir()` and
  `XDG_CONFIG_HOME`; docs for RAG fixtures also point at
  `$XDG_CONFIG_HOME/ploke/data` or `~/.config/ploke/data`.
- Effect: workers sharing `HOME` or XDG config can share workspace registries,
  provider config, and DB snapshots.
- Action: prefer explicit Ploke paths such as `PLOKE_EVAL_HOME` and
  `PLOKE_WORKSPACE_REGISTRY_PATH` where available. Do not set per-worker
  `HOME`, XDG, or Cargo paths by default; add them only for a narrow command
  that proves it needs that isolation.

Risk: some tests mutate process-global env.

- Evidence: XDG helpers and proposal-path integration tests mutate environment;
  the proposal test helper sets `PLOKE_PROPOSALS_PATH` and
  `PLOKE_CREATE_PROPOSALS_PATH` without a scoped restore.
- Effect: parallel test execution can inherit deleted temp paths or wrong config.
- Action: use scoped env guards and shared locks for env-mutating tests, or run
  those gates in separate processes.

### 3. Eval Home And Artifacts

Risk: eval-home resolution is split.

- Evidence: `crates/ploke-eval/src/layout.rs` honors `PLOKE_EVAL_HOME`, but
  several Prototype 1 readers rebuild `~/.ploke-eval` from `HOME`.
- Effect: a Daytona run may write to the intended per-worker eval home while
  later review/replay code reads stale or missing host-home data.
- Action: route all Prototype 1 artifact discovery through `ploke_eval_home()`
  or explicit root args before treating serverless replay as reliable.

Decision: in serverless mode, `PLOKE_EVAL_HOME` should be mandatory and should
point at a Daytona volume path, for example
`/home/daytona/volume/eval-home/<run-id>/<worker-id>`. The important constraint is
unique ownership, not local-only storage.

Risk: hardcoded host artifacts remain in tests and diagnostics.

- Evidence: some replay/introspection paths fall back to
  `/home/brasides/.ploke-eval/...`; the Daytona exact workspace run failed
  `historical_trace_replay_marks_repeated_protected_ns_patch_before_staging`
  trying to read
  `/home/brasides/.ploke-eval/campaigns/p1-broad-batch-admission-20260518-2/...`.
- Effect: fresh Daytona containers will not have those artifacts.
- Action: check in minimal replay fixtures or gate host-artifact diagnostics
  behind explicit env vars.

Risk: copied partial artifacts lose authority.

- Evidence: run identity is registry/run-root based; artifact refs include
  execution logs, indexing status, DB snapshots, compressed records, traces, and
  protocol artifacts.
- Effect: copying only a final DB or single JSON is not enough for faithful
  replay or review.
- Action: define a compact run export format, or copy complete run directories
  plus matching registry/protocol entries.

### 4. Backup DB Fixtures

Risk: checkout-local backup DBs are path-sensitive and ignored by Git.

- Evidence: `.gitignore` ignores `tests/backup_dbs/`; fixture lookup prefers
  `tests/backup_dbs/local/<stem>__root-<workspace-root-hash>.sqlite`; docs say
  checkout-local fixtures can encode absolute roots.
- Effect: moving from `/home/brasides/...` to `/workspace/...` changes the root
  hash and invalidates local fixture caches.
- Action: make Daytona setup run fixture verification/regeneration, or mount a
  read-only fixture pack. Do not share mutable `tests/backup_dbs/local`.

Live measurement: local checkout DBs with root hash from `/home/brasides/...`
were rejected in Daytona. Regenerating these five fixtures in `/workspace/ploke`
passed and `cargo xtask verify-backup-dbs` reported all roundtrips ok:
`fixture_nodes_canonical`, `fixture_nodes_local_embeddings`, `ploke_db_primary`,
`ws_fixture_01_canonical`, and `ws_fixture_01_member_single`.

Risk: local embedding fixture setup depends on a home-relative Hugging Face
cache.

- Evidence: `crates/ingest/ploke-embed/src/local/mod.rs` calls
  `hf_hub::api::sync::Api::new()`. In `hf-hub 0.4.3`, that uses
  `Cache::default()`, which resolves to `$HOME/.cache/huggingface/hub` through
  `dirs::home_dir()` and does not honor `HF_HOME`.
- Live failure: the first Daytona fixture-regeneration attempt failed while
  downloading `sentence-transformers/all-MiniLM-L6-v2` from Hugging Face/Xet
  with `Connection reset by peer`.
- Live workaround: upload a tarball of the cached local
  `models--sentence-transformers--all-MiniLM-L6-v2` directory to the Daytona
  volume and extract it into `/root/.cache/huggingface/hub`.
- Effect: serverless workers depend on the sandbox user identity and network
  reachability unless this cache is preseeded.
- Action: use `ApiBuilder::from_env()` or an explicit Ploke embedding-cache path,
  and make setup seed that cache from the volume or snapshot before backup DB
  regeneration.

Risk: a few direct backup DB paths bypass fixture helpers.

- Evidence: some code still names
  `tests/backup_dbs/fixture_nodes_canonical_2026-03-20.sqlite` directly.
- Effect: direct paths can use stale schema/data or fail when ignored fixtures
  are absent.
- Action: replace direct paths with the fixture registry or fresh fixture helper.

### 4.5 Source Corpus Fixtures

Risk: parser/indexing tests depend on source corpora that are not checked into
this worktree.

- Evidence: a fresh `/home/brasides/code/ploke_daytona` checkout did not have
  `tests/fixture_github_clones/corpus`. The exact workspace run reached
  `syn_parser --test mod` and failed 17 default `full::github_clones` tests
  looking for `corpus/serde` and `corpus/axum`.
- Local validation: after symlinking
  `tests/fixture_github_clones/corpus` to
  `/home/brasides/code/github_clones/ploke-corpus`, the exact local command
  `TMPDIR=$PWD/target/daytona-scratch/tmp cargo test -q --workspace --locked -- --test-threads=1`
  passed outside the Codex tool sandbox.
- Size check: the recovered `/home/brasides/code/ploke` checkout has
  `corpus/serde` at 3.1 MiB and `corpus/axum` at 4.7 MiB; `corpus/tokio` is not
  present there.
- Effect: a fresh Daytona checkout can build all test binaries and still fail
  the offline workspace gate because the parser fixture source inputs are
  missing.
- Action: store `fixture_github_clones/corpus/{serde,axum}` as read-only source
  inputs on the Daytona volume and mount or symlink them to
  `tests/fixture_github_clones/corpus` before running exact workspace tests.
  Do not compile these fixture workspaces during setup; the tests parse/index
  their source.

### 5. Git, Worktrees, And Source Identity

Risk: Prototype 1 assumes writable Git refs and `git worktree`.

- Evidence: setup switches/creates branches, commits parent identity, creates
  child workspaces with `git worktree add`, and discovers them with
  `git worktree list --porcelain`.
- Effect: detached, shallow, read-only, or source-only serverless checkouts will
  fail. Shared Git metadata will race if multiple workers mutate it.
- Action: keep `GitWorktreeBackend` for local/single-sandbox runs, but add a
  non-worktree backend for serverless: clone/snapshot/copy-on-write workspace
  creation with explicit artifact identity.

Risk: temp-repo tests assume a Git author identity.

- Evidence: five Daytona `ploke-eval --lib` tests failed when temporary repos
  tried `git commit --no-gpg-sign -m <message> -- <paths>` under `root` with no
  configured `user.name` or `user.email`.
- Effect: fresh sandboxes fail tests that pass on a developer machine with
  global Git config.
- Action: setup can set a throwaway sandbox identity, but the better test fix is
  for temp-repo helpers to configure repo-local author identity.

Risk: `.git` shape is probed directly in places.

- Evidence: some xtask/spec/registry paths check `.git` as a directory or
  existence marker.
- Effect: linked worktrees use a `.git` file, and source snapshots may omit Git
  metadata entirely.
- Action: replace layout probes with `git -C <path> rev-parse --show-toplevel
  --absolute-git-dir --verify HEAD`, and add a first-class source-snapshot mode
  for no-Git execution.

Risk: broad-harness requests persist machine-local absolute paths.

- Evidence: request artifact IDs and validation use displayed repository paths;
  candidate workspaces live under the local campaign tree.
- Effect: a Daytona child mounted at `/workspace/...` may not match the parent
  path embedded in the request.
- Action: store commit/tree/content IDs plus logical workspace IDs. Resolve
  executor-local paths from a manifest at run time.

Risk: eval runner mutates prepared repositories in place.

- Evidence: runner checkout code uses `git reset --hard` and detached checkout.
- Effect: shared repo caches or concurrent serverless workers can race, and
  read-only snapshots will fail.
- Action: materialize a per-attempt workspace from a source snapshot. Never
  mutate shared repo caches.

### 6. Provider, Network, And Tests

Risk: live provider features were default features in important crates.

- Evidence: `ploke-tui`, `ploke-eval`, and `ploke-embed` previously
  default-enabled `live_api_tests`.
- Current local change: those defaults were removed in this branch, so ordinary
  `cargo test --workspace` should no longer opt into live provider tests.
- Remaining action: keep live provider checks explicit with
  `--features live_api_tests` and intentional route/auth/quota setup.

Risk: missing live setup is inconsistent.

- Evidence: some Google/OpenRouter tests skip cleanly, while others panic or
  treat missing route/auth as setup failure.
- Effect: a provider-free workspace gate turns red for missing secrets.
- Action: standardize on one live gate such as `PLOKE_RUN_LIVE_TESTS=1`; without
  it, live tests should skip rather than fail.

Risk: Google route config is ADC based.

- Evidence: Google uses project/region and Application Default Credentials,
  while the Dockerfile does not install `gcloud`.
- Effect: `GOOGLE_API_KEY` alone is not enough for normal Google chat paths.
- Action: use service-account ADC via `GOOGLE_APPLICATION_CREDENTIALS` plus
  explicit `GOOGLE_PROJECT_ID` and `GOOGLE_REGION`.

Risk: upload/build ignore rules can leak secrets.

- Evidence: `.gitignore` ignores `.env`; `.gcloudignore` currently does not.
- Effect: cloud build/upload contexts may include local secrets or credential
  files even though Git does not.
- Action: exclude `.env`, `.env.*`, service-account JSON, PEM files, and local
  gcloud config before any gcloud packaging.

Risk: local mock servers bind loopback.

- Evidence: some tests use fixed `127.0.0.1:39181` / `39182`; others use
  `httpmock::MockServer::start()` on random loopback ports.
- Effect: fixed ports collide under parallelism; some sandboxes may restrict
  listeners. In Codex, httpmock bind failures were sandbox-environment failures,
  not application logic failures.
- Action: bind `127.0.0.1:0`, pass the assigned address, and keep a loopback
  capability gate in the Daytona smoke sequence.

### 7. Volumes And Persistence

Risk: Daytona volumes are not block storage.

- Evidence: Daytona documents volumes as FUSE-backed S3-compatible mounts; they
  persist across sandboxes and can be shared, but writes are not transactional
  and volumes are slower than local sandbox storage.
- Effect: active DB files, Git worktrees, `target/`, and sccache are risky when
  multiple workers write the same paths. They may still be acceptable for an
  initial functional run if each worker owns a unique subtree.
- Action: start with volume-backed per-worker directories where needed, then
  measure. Tighten to read-mostly inputs and copy-at-end exports after the
  single-worker path works.

Operational note: in the current CLI/API combination, `--volume
ploke-cache:/...` returned a Daytona internal error, while `--volume
9fb9db2c-e605-4dca-adc3-a9e982ec4c74:/home/daytona/volume` worked.

Risk: Cozo/SQLite snapshots and caches can couple to path/model/provider state.

- Evidence: runtime DB is in-memory with backup files for persistence/import;
  runner writes checkpoints, failure DBs, starting DB cache, and final snapshots.
- Effect: sharing active DB writes across workers risks contention and confusing
  cache reuse.
- Action: keep DB writes local per worker, then copy final artifacts to the
  volume after the worker finishes.

### 8. Multi-Sandbox Execution Boundary

Risk: local child-process handoff does not generalize to another sandbox.

- Evidence: child build runs local `cargo check`/`cargo build`, copies a built
  binary into the node dir, then spawns that binary with local cwd/artifact paths.
- Effect: a child running in a different sandbox cannot rely on the parent
  filesystem, Unix sockets, or parent-spawned local binaries.
- Action: introduce an execution backend with declared image, env, input
  artifacts, output artifacts, timeout, and transport. Local process execution
  remains one backend.

Risk: sockets need a real transport decision.

- Same sandbox: local TCP loopback or Unix sockets are plausible.
- Different sandboxes: assume TCP/HTTP/gRPC/WebSocket over Daytona-exposed
  networking or an artifact/queue service. Do not assume Unix sockets or shared
  filesystem visibility.
- The protocol should pass logical artifact IDs and connection coordinates, not
  parent-local paths.

## Recommended Gates

Run these in order, with scratch under `/workspace/.scratch/ploke` in Daytona
and under `target/daytona-scratch` locally.

1. Snapshot health: snapshot active, intended CPU/memory/disk, no stale image tag
   drift surprises.
2. No-op sandbox: start, `pwd; whoami; sleep 2; echo noop-ok`, stop, confirm
   stopped.
3. Volume smoke: done on 2026-05-24 with volume ID syntax. Marker persisted
   across deleting one sandbox and reading from another. Do not test DBs or
   `target/` on the volume until repo ingress/build is ready.
4. Repo ingress: clone/sync repo into `/workspace/ploke`; verify `git status`,
   branch, and `.git` shape.
5. Nix shell: `nix develop .#eval -c true` with `TMPDIR` under
   `/workspace/.scratch/ploke/tmp`.
6. Cargo build gate: `cargo test --workspace --no-run --locked`.
7. Loopback gate: focused `httpmock` or local `TcpListener` test.
8. Source corpus gate: ensure
   `tests/fixture_github_clones/corpus/{serde,axum}` is available from the
   mounted volume.
9. Local embedding model-cache gate: seed
   `sentence-transformers/all-MiniLM-L6-v2` from the volume or snapshot before
   fixture regeneration.
10. Backup DB fixture gate: run fixture verification/regeneration inside the
   worker.
11. Git identity gate: set a throwaway sandbox identity or make temp-repo tests
    configure repo-local identity.
12. Offline workspace gate: provider-free tests with repo-local `TMPDIR`,
    volume-backed `PLOKE_EVAL_HOME`, mounted source fixtures, and an explicit
    cargo target/cache policy only when Daytona disk pressure requires it.
13. Historical artifact gate: replace or explicitly skip host-only replay tests
    that read `/home/brasides/.ploke-eval`.
14. Live provider gate: only after secrets, route config, quota, and egress are
    intended parts of the test.

## Decisions And Unknowns

- Decision: `live_api_tests` should stop being a default feature before Daytona
  becomes a required workspace gate. This is implemented locally for
  `ploke-tui`, `ploke-eval`, and `ploke-embed`.
- Decision: `PLOKE_EVAL_HOME` should be mandatory in serverless mode and should
  be volume-backed under a unique per-run/per-worker prefix.
- Decision: start by storing eval artifacts in the Daytona volume; define a
  smaller export shape later.
- Decision: do not require a read-only volume convention at the start. First get
  the flow to function, then tighten the policy around measured contention.
- Unknown: whether Git worktrees are sufficient beyond single-sandbox or
  single-writer volume-backed execution. Keep them for the first functional
  path, but add preflights for writable refs and path stability.

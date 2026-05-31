# 2026-05-25 Daytona Sandbox IPC Spike Note

Short end-of-day note for the Daytona parent/child sandbox communication thread.

Related files:

- [`2026-05-23_daytona-remote-eval-workflow.md`](2026-05-23_daytona-remote-eval-workflow.md)
- [`2026-05-24_daytona-serverless-risk-register.md`](2026-05-24_daytona-serverless-risk-register.md)
- `crates/ploke-sandbox-ipc/`

## Status

Paused. Do not continue implementation from this note without a fresh user
decision.

The current `crates/ploke-sandbox-ipc` crate is a spike. Treat it as disposable
test scaffolding, not as an accepted coding style, architecture precedent, or
runtime integration direction.

## What Was Found

Daytona sandboxes are isolated runtimes with their own filesystem, process
space, and network stack. Daytona documents HTTP preview URLs for services
listening on ports `3000` through `9999`.

That gives two separate communication questions:

1. Can sandbox B call a service in sandbox A through Daytona's preview proxy?
2. Can sandbox B reach sandbox A directly over TCP without the preview proxy?

These are different tests. Passing the preview-proxy path does not prove direct
sandbox-to-sandbox TCP works.

## Current Spike Shape

The crate added in this worktree has three commands:

- `serve`: listen for a one-line HTTP ping response.
- `ping`: connect directly to `HOST:PORT`.
- `curl-ping`: call a Daytona preview URL using `curl`.

The intended live smoke is:

1. Start `serve --bind 0.0.0.0:3000` in sandbox A.
2. Get a signed preview URL with `daytona preview-url <sandbox-a> --port 3000`.
3. Run `curl-ping --url <signed-preview-url>` in sandbox B.
4. Separately test direct TCP with `ping --connect <sandbox-a-ip>:3000` if a
   reachable sandbox IP is available.

## Verification Done

Local crate-only checks passed:

```sh
TMPDIR=$PWD/target/daytona-scratch/tmp cargo test -p ploke-sandbox-ipc --locked
TMPDIR=$PWD/target/daytona-scratch/tmp cargo check -p ploke-sandbox-ipc --locked
cargo run -p ploke-sandbox-ipc --locked -- help
```

Observed results:

- `cargo test -p ploke-sandbox-ipc --locked`: 3 passed.
- `cargo check -p ploke-sandbox-ipc --locked`: passed.
- help command: printed command usage.

Clippy did not run because the local `1.94.0-x86_64-unknown-linux-gnu`
toolchain reported `cargo-clippy` as not applicable.

## Style And Process Warning

The user explicitly rejected the coding style and does not want to continue
working through code setup today. Future work should not defend or extend the
current spike by default.

Before touching code again:

1. Ask whether to keep, delete, or rewrite `crates/ploke-sandbox-ipc`.
2. If rewriting, agree on the minimal style first.
3. Keep the next step operational: one live two-sandbox smoke, not broader
   `ploke-eval` integration.

The useful finding to preserve is the test split: preview-proxy communication
versus direct TCP communication.

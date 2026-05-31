# ploke-sandbox-ipc

Minimal communication smoke harness for Daytona sandbox experiments.

This crate is intentionally small and independent of `ploke-eval`. It tests the
transport primitive we need before the eval parent starts spawning children in
other sandboxes.

## Local smoke

Terminal 1:

```sh
cargo run -p ploke-sandbox-ipc -- serve --bind 127.0.0.1:3000 --server-id local-parent
```

Terminal 2:

```sh
cargo run -p ploke-sandbox-ipc -- ping --connect 127.0.0.1:3000 --run-id local-1 --payload child
```

Expected output:

```text
pong server_id=local-parent run_id=local-1 payload=child
```

## Daytona preview smoke

In sandbox A, start the server on a Daytona preview port:

```sh
nix develop .#eval -c cargo run -p ploke-sandbox-ipc -- \
  serve --bind 0.0.0.0:3000 --server-id parent-a
```

From the host, get a signed preview URL:

```sh
daytona preview-url <sandbox-a-name> --port 3000 --expires 3600
```

In sandbox B, use the signed URL:

```sh
nix develop .#eval -c cargo run -p ploke-sandbox-ipc -- \
  curl-ping --url '<signed-preview-url>' --run-id dt-1 --payload child-b
```

This path goes through Daytona's HTTP preview proxy. It is the most likely
baseline because Daytona documents preview access for HTTP services on ports
`3000` through `9999`.

## Direct TCP smoke

If we want to test whether sandboxes can reach each other without the preview
proxy, run the same server in sandbox A and connect to sandbox A's reachable IP
from sandbox B:

```sh
nix develop .#eval -c cargo run -p ploke-sandbox-ipc -- \
  ping --connect '<sandbox-a-ip>:3000' --run-id direct-1 --payload child-b
```

If this fails while the preview smoke passes, the first remote parent-child
transport should be preview/API mediated rather than raw sandbox-to-sandbox TCP.

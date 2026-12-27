# Crate map

Taken from `Cargo.toml` files and `cargo tree` at `eb2e7c9bd` (2026-12-27).
Line counts are `src/` only and include tests kept inside `src/`.

## Layers

Arrows point from a crate to the crates it uses. Only normal dependencies are shown.

```text
ploke-egui    -> ploke-tree -> ploke-records -> ploke-tui (tool contracts), ploke-protocol, ploke-llm
ploke-walk-ui -> ploke-eval -> ploke-tui, ploke-tree, ploke-records, ploke-protocol,
                               ploke-db, ploke-embed, ploke-llm
ploke-tui     -> ploke-rag, ploke-embed, ploke-db, ploke-transform, syn_parser,
                 ploke-io, ploke-llm, ploke-test-utils
ploke-rag     -> ploke-db, ploke-embed, ploke-io
ploke-embed   -> ploke-db, ploke-transform, ploke-io, ploke-llm
ploke-db      -> ploke-transform, syn_parser
ploke-transform -> syn_parser
ploke-io      -> syn_parser
syn_parser    -> ploke-core, ploke-error, ploke-common
```

Most crates also use `ploke-core` and `ploke-error`.

## Crates

| Crate | Lines | Role | Used by |
|---|---:|---|---|
| `ploke-core` | 2.9k | Shared IDs, hashes and tool types | nearly all |
| `ploke-error` | 1.2k | Shared error types | nearly all |
| `ploke-common` | 37 | Workspace and fixture paths | parser, transform, io, test-utils |
| `syn_parser` | 32k | Finds crates, parses Rust, builds the code graph and module tree | transform, db, io, tui, test-utils, xtask |
| `ploke-transform` | 7.1k | Defines the Cozo schema and writes the code graph into it | db, embed, tui, test-utils, xtask |
| `ploke-db` | 17.8k | Queries, backups, embedding storage | embed, rag, tui, eval, test-utils, xtask |
| `ploke-embed` | 5.1k | Creates embeddings | rag, tui, eval, xtask |
| `ploke-io` | 5.4k | Checked file reads, writes and watching | embed, rag, tui, xtask |
| `ploke-rag` | 4.6k | Keyword and vector search, context building | tui |
| `ploke-llm` | 16.6k | Model providers and routing | embed, tui, eval, protocol, records, xtask |
| `ploke-tui` | 62k | The `ploke` application | eval, records |
| `ploke-protocol` | 4.2k | Review and evaluation protocols | eval, records |
| `ploke-records` | 11k | Shared record formats for loop runs | tree, egui, eval |
| `ploke-tree` | 15.7k | Loads run records into a graph | egui, eval, tree-browser, tree-egui |
| `ploke-eval` | 271k | Evaluation and the self-improvement loop | walk-ui |
| `ploke-egui` | 30k | Desktop viewer for run records | binary |
| `ploke-walk-ui` | 10k | Desktop UI for stepping through the loop | binary |
| `ploke-test-utils` | 3.1k | Test fixtures and setup | tui, xtask; tests elsewhere |
| `xtask` | 21k | Repository tooling | binary |

No other workspace crate depends on `ploke-mbe`, `ploke-ty-mcp`,
`ploke-selection-score`, `ploke-tree-browser` or `ploke-tree-egui`.
`ploke-tree-egui` is a binary. The other four are libraries that nothing here uses.

# `ploke-mbe`

`ploke-mbe` is a ploke-local declarative macro crate intended to support
`macro_rules!` parsing and later structural expansion for `syn_parser`.

- `Piece` lexes a part of a file into flat tokens. Each token knows its bytes,
  and all of it is `Send`.
- `DeclarativeMacro` reads the rules of a `macro_rules!` as rustc does. A rule
  that cannot be read stays in its place, with the reason.
- `parse_tokens` reads tokens of any origin with `syn`, and `token_range` tells
  which tokens an item was read from.
- `InCall` tells whether an item of an expansion was written in the call, and
  which attributes the macro added.

It does not yet perform macro expansion: the matcher and the transcriber are
missing.

`examples/registry.rs` tries all of this on every Rust file of a folder.

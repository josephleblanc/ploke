# `ploke-mbe`

`ploke-mbe` is a ploke-local declarative macro crate intended to support
`macro_rules!` parsing and structural expansion for `syn_parser`. It also makes
the impls of the derives that rustc has built in.

- `Piece` lexes a part of a file into flat tokens. Each token knows its bytes,
  and all of it is `Send`.
- `DeclarativeMacro` reads the rules of a `macro_rules!` as rustc does. A rule
  that cannot be read stays in its place, with the reason.
- `parse_tokens` reads tokens of any origin with `syn`, and `token_range` tells
  which tokens an item was read from.
- `InCall` tells whether an item of an expansion was written in the call, and
  which attributes the macro added.

- `DeclarativeMacro::expand` matches a call and makes its output, as rustc does. A
  call that fails tells which rule failed, and where. Calls in the output take
  `Expansion::depth`, which ends endless recursion.
- `DeriveItem` reads a struct, enum or union, and makes the impls of its built-in
  derives with the header and the signatures that rustc gives them. The bodies are
  empty. A derive of another package comes back as `DeriveOutcome::NotBuiltIn`.

It does not look up which macro a name means, and does not evaluate `cfg`: a
derive asks its caller for both. Rules of kind `attr` and `derive` are read, but
not expanded.

`tests/rustc` holds small macros with what rustc makes of them. After a change
there, `make.sh` in that folder asks rustc again.

`examples/registry.rs` reads all macros of a folder of packages, and
`examples/expand.rs` expands their calls and derives.
`examples/derives.rs` compares the derives of a package with rustc, from the files
that `examples/derives.sh` makes.

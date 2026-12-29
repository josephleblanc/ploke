# `ploke-mbe`

Expands calls of `macro_rules!` macros. `Rules::new` reads a definition, `Rules::expand` gives the tokens that a call makes.

- `Tokens` is a text with a table: each token, and where it was written. A call takes one and makes one.
- Matching follows rustc: all ways to read a call at once, no going back, and an error where rustc has one.
- A fragment that one macro has matched, such as `$e:expr`, is one thing for the next macro.
- It knows no files, names or packages. Which macro a call means is for `syn_parser` to find.

Not supported, each with an error that says so: unstable syntax (`$$`, `${count(..)}`), and in edition 2015 a name such as `async` in a type or an expression, since `syn` cannot read it.

The design is `docs/active/agents/2026-12-27_project-survey/design-macros.md`.

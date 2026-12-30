
## Reasons for what merged lacks

Written for merged = `3557f0cfe`, which has the code of nomon and no lane yet. Read it again when lanes have landed: a loss that stays needs a new reason.

**Against nomon:** nothing is lost, because the code is the same.

**Against wren:**

- 11 nodes: methods without a body in an `impl` (fact 22, lane `items`).
- 1,446 links between items: 1,443 are links from an import to a macro, which nomon does not find at the root of the crate (facts 41 to 43, lane `links`). The other 3 lead to the same module, once as
  its `mod x;` and once as its file.
- 897 links between items gained: 893 are links to a macro, and the ones looked at are **wrong**. `use super::*` takes every `macro_rules!` of the module, but Rust gives such a macro no path unless it has
  `#[macro_export]` (fact 46, lane `links`). So a gain in this row is not good by itself.
- 1,840 links of types: 1,035 are `Self` in an impl for a type parameter or in a field (facts 49 to 51), 538 belong to `where` bounds on a parameter of the impl (fact 55) or to a super trait with another
  number, 264 are `f16` in `half` (fact 54), and 3 are parameters of an associated type (fact 56). All lane `links`.
- 679 uses of types: 653 are the same `where` bounds, 26 are super traits whose number differs because nomon counts a lifetime in front of them.
- 1,169 types read differently: mostly names in function pointers (fact 9), the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**Against start:** 293 links and 175 uses of types, all of `where` bounds. A part are the same bounds under another number. The rest was not traced.

**rustc, extra:** 106 in `itertools` are impls for a type that a macro call writes, missing under one name and extra under another (fact 71). 84 in `reqwest` are in a file behind `#![cfg(feature = "http3")]`.
Both are described in `rustc-comparison.md`. start and wren have fewer extras only because they make no items from macros.

## In the app

One fact needs the app and is not in the table: after an edit of a macro that other packages of the workspace call, their made items must be current. nomon: **wrong**, they stay stale (`D15.12` of the check of nomon's final version,
2026-12-30). start and wren make no items from macros, so it does not apply to them. merged at `3557f0cfe` has the code of nomon and was not run separately.

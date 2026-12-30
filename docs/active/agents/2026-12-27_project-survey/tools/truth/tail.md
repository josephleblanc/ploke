
## Reasons for what merged lacks

Written for merged = `7e044228e`: the code of nomon and lane `review`. Read it again when more lanes have landed: a loss that stays needs a new reason.

**Against nomon:** no node is really lost. 16,825 made nodes (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name:
`impl crate::__private::Clone for ..` became `impl ::dyn_clone::__private::Clone for ..`. No node that is written in a file is among them. The 70 lost links of types lead to the same items under the new text (`crate::Any`, now
`::downcast::Any`), so they are also among the gained ones.

New in the counts: 22,161 calls are `ExpandedVersionGuess`. A downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess, and now that is told. With them 76,673 calls are expanded (nomon 71,392).

**Against wren:**

- 11 nodes: methods without a body in an `impl` (fact 22, lane `items`).
- 1,446 links between items: 1,443 are links from an import to a macro, which merged does not find at the root of the crate (facts 41 to 43, lane `links`). The other 3 lead to the same module, once as
  its `mod x;` and once as its file.
- 897 links between items gained: 893 are links to a macro, and the ones looked at are **wrong**. `use super::*` takes every `macro_rules!` of the module, but Rust gives such a macro no path unless it has
  `#[macro_export]` (fact 46, lane `links`). So a gain in this row is not good by itself.
- 1,840 links of types: 1,035 are `Self` in an impl for a type parameter or in a field (facts 50 to 52), 538 belong to `where` bounds on a parameter of the impl (fact 56) or to a super trait with another
  number, 264 are `f16` in `half` (fact 55), and 3 are parameters of an associated type (fact 57). All lane `links`.
- 679 uses of types: 653 are the same `where` bounds, 26 are super traits whose number differs because merged counts a lifetime in front of them.
- 1,169 types read differently: mostly names in function pointers (fact 9), the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**`[patch]`:** the first form of this fact had no lock file. The fix of lane `review` reads the patch through the lock file, so the fact is now two: with a lock file the patch is followed (70), without one the version is marked as a guess (71).

**Against start:** 293 links and 175 uses of types, all of `where` bounds. A part are the same bounds under another number. The rest was not traced.

**rustc, extra:** 106 in `itertools` are impls for a type that a macro call writes, missing under one name and extra under another (fact 72). 84 in `reqwest` are in a file behind `#![cfg(feature = "http3")]`.
Both are described in `rustc-comparison.md`. start and wren have fewer extras only because they make no items from macros.

## In the app

One fact needs the app and is not in the table: after an edit of a macro that other packages of the workspace call, their made items must be current. nomon: **wrong**, they stay stale (`D15.12` of the check of nomon's final version,
2026-12-30). start and wren make no items from macros, so it does not apply to them. merged was not run for it; lane `app` should measure it.

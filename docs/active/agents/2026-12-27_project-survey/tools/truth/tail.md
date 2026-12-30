
## Reasons for what merged lacks

Written for merged = `28eeea14e` (lanes `review`, `links`, `types`, `items`, `app`). Read it again when more lanes have landed: a loss that stays needs a new reason.

**Against nomon:**

- No node is really lost. 16,825 made nodes (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name: `impl crate::__private::Clone for ..` became
  `impl ::dyn_clone::__private::Clone for ..`. No node that is written in a file is among them.
- 1,402 links between items are lost, all to macros, and the ones looked at were wrong in nomon: `use super::*` took every `macro_rules!` of the module, but Rust gives such a macro no path unless it has `#[macro_export]` (fact 46).
- 70 links of types are "lost" because the text of the type is new (`crate::Any` is now `::downcast::Any`). They lead to the same items and are also among the gained ones.
- 2 links lead elsewhere: `Self` in `impl<D> Dims for D` in `candle-core` is now the parameter, as in wren (fact 50).

**Against wren:**

- Links between items: none lost and none gained, so both have the same ones between the nodes that both have.
- 538 links and 679 uses of types: a `where` bound on a method (`where K: Borrow<Q>`) is stored at the method, and wren also stores it at the parameter `K` of the impl (fact 56). **No lane has this.** 26 of the uses and 13 of the links
  are super traits whose number differs, because merged counts a lifetime in front of them.
- About 1,070 types read differently: the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**Against start:** 897 links between items, the macros of fact 46. 293 links and 175 uses of types, all of `where` bounds: a part are the same bounds under another number, the rest was not traced.

**Calls:** 22,161 are `ExpandedVersionGuess`. A downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess, and that is told now. With them 76,673 calls are expanded (nomon 71,392).

**`[patch]`:** the first form of this fact had no lock file. The repair of lane `review` reads the patch through the lock file, so the fact is now two: with a lock file the patch is followed (70), without one the version is marked as a guess (71).

**rustc, extra:** 106 in `itertools` are impls for a type that a macro call writes, missing under one name and extra under another (fact 72). 84 in `reqwest` are in a file behind `#![cfg(feature = "http3")]`.
Both are described in `rustc-comparison.md`. start and wren have fewer extras only because they make no items from macros.

## In the app

After an edit of a macro that other packages of the workspace call, their made items must be current. That needs the app: check `D15.12` in `merge-app.md`. **wrong** in all four. In nomon and merged, vectors of the old text are still found (lane `vectors`);
start and wren do not have the items at all.


## Reasons for what merged lacks

Written for merged = `9853dd641`, with all parts of the two branches. Read it again when it is measured again.

**Behind the better version:** in no fact. In the packages, 4 links of types are behind wren: in `U: ArraySize<ArrayType<T> = Self>` merged keeps the arguments of the name `ArrayType` as text, so its `T` is no type and leads nowhere. All 4 are in
`hybrid-array`. The place is `generic_arg` in `syn_parser/src/parser/visitor/type_processing.rs` (`own_args`). A repair makes them arguments like all others; that changes the type model, a table and the IDs of such types, so it was not made here.

**Against nomon:**

- No node is really lost. 17,077 made nodes (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name: `impl crate::__private::Clone for ..` became
  `impl ::dyn_clone::__private::Clone for ..`. No node that is written in a file is among them.
- 1,411 links between items are lost, to macros, and the ones looked at were wrong in nomon: `use super::*` took every `macro_rules!` of the module, but Rust gives such a macro no path unless it has `#[macro_export]` (fact 46).
- 70 links of types are "lost" because the text of the type is new (`crate::Any` is now `::downcast::Any`). They lead to the same items and are also among the gained ones.
- 2 links lead elsewhere: `Self` in `impl<D> Dims for D` is now the parameter, as in wren (fact 50).

**Against wren:**

- Nodes and links between items: none lost.
- 17 links of types: the 4 above, and 13 of super traits whose number differs, because merged counts a lifetime in front of them. The 26 uses of types are such super traits too.
- About 1,000 types read differently: the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**Against start:** 906 links between items, the macros of fact 46. 301 links and 179 uses of types, all of `where` bounds: a part are the same bounds under another number, the rest was not traced.

**Gaps:** 7,364 against 1,795 in nomon is not a loss. Derives are calls now, and those that a procedural macro would have to make (`Serialize`, `Error`, ..) are told as a gap; nomon was silent about them.
22,927 calls are `ExpandedVersionGuess`: a downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess.

**Changes of the checker:** `[patch]` (facts 70 and 71) was one fact without a lock file, and is two since lane `review`. Fact 71 asks only calls of macros from a package; a built-in derive has no version to guess.

**rustc:** of the 112 missing, 106 are impls in `itertools` for a type that a macro call writes. They are missing under one name and extra under another (fact 72). 4 are in `tokio` and 2 in `rayon-core`, all from `thread_local!` of the standard library. The 123 derived ones are left out on purpose: the traits
`StructuralPartialEq` and `TrivialClone`, and the hidden method of `Eq`, which only the compiler uses.
The other 94 extra ones are in `reqwest`, in a file behind `#![cfg(feature = "http3")]`. start and wren have fewer extras only because they make no items from macros.

## In the app

After an edit of a macro that other packages of the workspace call, their made items must be current. That needs the app: check `D15.12` in `merge-app.md`, which lane `app` measures again.

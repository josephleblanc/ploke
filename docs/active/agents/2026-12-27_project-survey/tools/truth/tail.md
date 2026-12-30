
## Reasons for what merged lacks

Written for merged = `9853dd641`, with all parts of the two branches, and read again for `5d531013a`, which adds the lanes after them.

**New since `9853dd641`:**

- Facts 72, 75 and 76 are right: a macro in the place of a type, `[lib] edition`, and a `[lib] path` that does not exist. Two more packages can be read (`fxhash` 0.2.1, `erased-serde` 0.4.6): what does not parse there is a file
  that no target leads to.
- Fact 12 is refused on purpose now, as the stable rustc refuses it. It is the only fact where merged is behind wren.
- Fact 48 asked for no link of `T::Out`. Merged now links it to the associated type of the trait, which is what rustc means, so the checker takes that too. The answers of the other versions count as before.
- 13 nodes of wren are gone under their old ID, 12 of them written in a file (`syn`, `async-trait`). Each is there at the same bytes with a new ID: the header has a macro call in a type (`From<Token![_]>`), which is expanded now.

**Behind the better version:** fact 12, see above. In the packages, 4 links of types are behind wren: in `U: ArraySize<ArrayType<T> = Self>` merged keeps the arguments of the name `ArrayType` as text, so its `T` is no type and leads nowhere. All 4 are in
`hybrid-array`. The place is `generic_arg` in `syn_parser/src/parser/visitor/type_processing.rs` (`own_args`). A repair makes them arguments like all others; that changes the type model, a table and the IDs of such types, so it was not made here.

**Against nomon:**

- 19,031 made nodes are not there under their old ID. 17,055 of them (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name: `impl crate::__private::Clone for ..` became
  `impl ::dyn_clone::__private::Clone for ..`. The other 1,976:
  - 1,925 have a macro call in a type of their name, and are there with the expanded type (`itertools`, `zerocopy`, `tracing-core`).
  - 48 are in `num_enum_derive`: `extra-traits` of `syn` is on only for its tests, so a normal build has no such impls. nomon took the features of the tests too.
  - 3 are in an example of `smithay-clipboard`, from a macro that only the examples switch on. The call is recorded as a gap.
- 1,411 links between items are lost, to macros, and the ones looked at were wrong in nomon: `use super::*` took every `macro_rules!` of the module, but Rust gives such a macro no path unless it has `#[macro_export]` (fact 46).
- 70 links of types are "lost" because the text of the type is new (`crate::Any` is now `::downcast::Any`). They lead to the same items and are also among the gained ones.
- 2 links lead elsewhere: `Self` in `impl<D> Dims for D` is now the parameter, as in wren (fact 50).

**Against wren:**

- Nodes: the 13 above. Links between items: none lost.
- 17 links of types: the 4 above, and 13 of super traits whose number differs, because merged counts a lifetime in front of them. The 26 uses of types are such super traits too.
- About 1,000 types read differently: the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**Against start:** 906 links between items, the macros of fact 46. 301 links and 179 uses of types, all of `where` bounds: a part are the same bounds under another number, the rest was not traced.

**Gaps:** 11,264 against 1,795 in nomon is not a loss. Derives and attribute macros are calls now, and those that a procedural macro would have to make (`Serialize`, `Error`, ..) are told as a gap; nomon was silent about them.
31,845 calls are `ExpandedVersionGuess`: a downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess.

**Changes of the checker:** `[patch]` (facts 70 and 71) was one fact without a lock file, and is two since lane `review`. Fact 71 asks only calls of macros from a package; a built-in derive has no version to guess.

**rustc:** 6 are missing: 4 in `tokio` and 2 in `rayon-core`, all from `thread_local!` of the standard library. The 236 derived ones are left out on purpose: the traits
`StructuralPartialEq` and `TrivialClone`, and the hidden method of `Eq`, which only the compiler uses.
The 94 extra ones are in `reqwest`, in a file behind `#![cfg(feature = "http3")]`. start and wren have fewer extras only because they make no items from macros.

## In the app

After an edit of a macro that other packages of the workspace call, their made items must be current. That needs the app: check `D15.12` in `merge-app.md`, which lane `app` measures again.

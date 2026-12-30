# Review of two more parts: "who uses this", and attributes

2026-12-30, by an agent that built neither. Code: `wren/merged` at `8c5376219`. "Tried" means run, and compared with what rustc 1.101 makes of the same source; "read" means only seen in the source.
References: rustc `b0e6c1421`, rust-analyzer `fbe781720`. Times are medians of 7, release build, ploke's 30 crates. "The packages" are 892 downloaded ones.

| Part | Verdict | Databases again? |
|---|---|---|
| 1. Who uses this (`type_user`, `outside_user`) | **Keep the tables.** Change what is written for aliases, and what the answer admits | Faults 1, 2, 4: yes, but not for these alone |
| 2. Attributes (`macro_call`, `place = "Attribute"`) | **Change by name.** The facts are right, but an item cannot find them | Fault 1: no. Faults 2, 3: yes, one column |

## 1. Who uses this

| # | Fault | Evidence | Change |
|---|---|---|---|
| 1 | **An impl written for an alias is not an impl of the type.** `neighbors`, `gaps_in`, `uses_of` and `users_of` take the role `ImplSelf` at depth 0 for "its impls", and an alias has rows of its own | Tried: `type Al = Target; impl Al { fn by_alias }`: `Target` has only its other impl. 27 such impls in ploke, 24 of them for states of the eval loop (`R12`); 1,086 of 189,225 in the packages | Follow the alias, as rustc does before it files an impl (`inherent_impls.rs`, `check_item`: `peel_off_free_alias_tys`) |
| 2 | **"From `std`" is said where it is not known.** `first_of` in `link.rs` prefers `StandardLibrary` to `MaybeFromMacro` and `MaybeFromFeature`, and `uses_of` leaves that cause out | Tried: `use noisy::*; fn f() -> Result<u8>`, where a macro in `noisy` makes `Result`. rustc takes that one; ploke shows no use and no gap. 554 types in ploke have this cause, all beside a glob into a package with a feature off or an open macro. Most are surely right (`Vec`) | Keep the cause and name in `detail` the package that could have it. rustc does not call a name missing while a macro there is open (`ident.rs`, `has_unexpanded_invocations`) |
| 3 | **`users_of` never says "there may be more"** | Read: 1,512 types and `use` lines in ploke have `MaybeFromFeature` or `MaybeFromGlob`, and count for nobody. For a struct the tool does not say either that code in bodies is left out | Possible users, as `code_uses::Users::possible` has them |
| 4 | Types nested more than 32 deep lose their users | Tried with 40. In the packages only `typenum` gets there | Drop the limit in `type_users.rs`: `seen` ends the walk |

**References.** rustc has no such table. rust-analyzer stores none: `search.rs`, `FindUsages`, searches the text and resolves each place. For impls it asks each crate in turn (`hir/src/lib.rs`, `Impl::all_for_type`), which is the shape of `outside_user`. rustdoc keeps a map from item to impls (`formats/cache.rs`, `Cache::impls`). ploke asks in every search, so a table is right.

**Alternatives.** `merge-related.md` and `merge-reach.md` compare three each, though afterwards. Two that they lack:

| | Rows | MB | Users of the most used type (1,491) | Of 12 items |
|---|---:|---:|---:|---:|
| **As built**, two tables | 131,432 | 25.0 | 2.1 ms | 2.3 ms |
| As built, with a list of 758 crates to ask | | | 2.4 ms | 10.2 ms |
| One table with the item itself, also between packages | 106,669 | 20.2 | 1.7 ms | 1.4 ms |
| Nothing stored, a map in memory | 0 | 26.0 | 0.6 ms | 0.2 ms, after 480 ms to make it |

The one table is slightly better to ask, but must be written again when another package is loaded: 19,621 rows of `type_user` wait for items that are not stored. As built, only `outside_user` changes then. The whole of `users_of` takes 106 ms for that type: 2% is the table, the rest is names and places. That is the part to make faster.

## 2. Attributes

**Can a query tell "as written" from "a macro may have changed it"?** The rows can, except inside function bodies and for rustc's own attributes. The queries do not.

| # | Fault | Evidence | Change |
|---|---|---|---|
| 1 | **`gaps_in` looks down from an item, never up.** For a method in an impl with `#[async_trait]` it answers nothing | Tried: rustc changes or removes 18 of 21 items. 11 are shown, 5 are silent for this reason (attribute on the impl, the trait, the module, or three levels up). In the packages 1,343 items are below such a macro and have none of their own; in ploke at most 91 | Ask the items around it too (`ABOVE_WANTED_RULES`) |
| 2 | From an item to its macro there is no way but through all calls, since `macro_call` has the call in its key | 24 ms for one item | A column `state` in the table `attribute` |
| 3 | rustc's own attributes that change an item have no mark | Tried: `#[test] fn start` is not in the library that is built, and `gaps_in` is silent. ploke has 3,860. `merge-attrs.md` leaves it to the owner, at "a row for each" | The same column |
| 4 | An attribute macro inside a body leaves no row | Tried. In the call graph (`visitor/bodies.rs`, read) only `cfg` is looked at | A gap for that body in `body_gap` |

The unknown attribute (`#[case]` after `#[rstest]`) matters less than `merge-attrs.md` fears. In the packages, unexplained ones stand only on or in items that have a macro or a derive, so the item is mostly in doubt already. `Unknown` in the new column is enough.

**References.** In rustc every attribute that is not built in is a call (`expand.rs`, `take_first_attr`). A helper is marked as inert (`expanded_inert_attrs`), a macro replaces the item, and an unknown one is an error. rust-analyzer keeps a map **from item to call** (`item_scope.rs`, `attr_macros`): this is what ploke lacks. If it does not find the macro, it takes the item as written and reports it (`collector.rs`, `reseed_with_unresolved_attribute`), as ploke does.

**Alternatives**, each for an item and all around it:

| | New rows | MB more | One item | 300 items | Also `#[test]`, unknown |
|---|---:|---:|---:|---:|---|
| As built | 0 | 0 | 24 ms | | no |
| **`state` in `attribute`**, whose key starts with the owner | 0 | 0.2 | 2.1 ms | 28 ms | yes |
| A table from item to call | 889 | 0.1 | about the same | about the same | no |
| The same, with rows for all items below | 980 | 0.2 | 0.05 ms | 0.4 ms | no |

The 2.1 and 28 ms are the climb in the real tables with all attributes read; the last line was measured in a small database of its own. It is fastest, but one edited attribute on a module rewrites the rows of all below it, also those of other files.

**Take the second.** Every attribute has a row already: all 6,628 attribute macros in the packages have one. `state` is a closed list: `Inert`, `Tool`, `Helper`, `Macro`, `Unclear` (rustc's own that change or remove the item), `Unknown`. The reason stays in `macro_gap`. The proposed `macro_call.keeps` can wait, and must not count for the protection: a name and a version are no proof.

## 3. The same thing said twice?

- **Users in types and users in code: no.** No fact is in both, so one table saves nothing. The table by target that the call graph needs should have the columns of `type_user`. But there are two functions `users_of`, each with half of the answer: the tools need one.
- **The impls of a type: yes, three times**: `ImplSelf` at depth 0, `exported_member`, and `self_key` of the traits lane, which is designed and not stored. The last two follow aliases. Work it out once, and let the others read it.
- **Changed by a macro: it would be.** My first review asked for a row in the call graph for each such item. That is not needed: `attribute.state` answers for both. Only bodies need their own gap.
- `outside_link` and `outside_user` are one fact in two directions. Both are used; the second costs 1.5 MB.

**For the owner:** put faults 1, 2 and 4 of part 1 and the column `state` into the next data format, together with the changes to the call graph, so that databases are made again once. Fault 3 of part 1 and fault 1 of part 2 can be repaired now.

**Not checked:** no test suite was run. How many of the 554 names are wrong. 758 packages really stored. Macros on whole files (nightly only), edition 2015. rust-analyzer was read, not run.

# Design: what the code of built-in derives runs

2026-12-30, lane `derived`, branch `wren/m-derived`. Steps 1 to 4 are built: the code is in the graph, and `check-reach` reads it since 2027-01-01 ("Step 4" below). Numbers of the comparison of ways are from a prototype (branch `wren/m-derived-probe`, not to be merged); what step 3 costs is measured below.

ploke has the impls and methods of `#[derive(Clone, ..)]`, and each method says "gap: made by a derive". So `lamp.clone()` ends there, and nobody sees that `Glass::clone`, written by
hand, opens a file. ploke's workspace has 12,634 such methods.

## The way: write the code as rustc does

`ploke-mbe` makes the text of each impl already, with `{ /* by the compiler */ }` as the body. It writes the body too, and that goes the way of all code: read, lowered, looked up, stored in
the `body` row that is there today for the gap. Nothing that reads the graph needs to know about derives.

```rust
fn clone(&self) -> Self { Lamp { a: ::core::clone::Clone::clone(&self.a), b: ::core::clone::Clone::clone(&self.b) } }
```

New in `DeriveItem`: variants, fields, and what other derives the item has. New file `derive/body.rs`, about 400 lines in the prototype. For the 55 types of `tests/rustc/derives.rs` **the prototype's bodies equal
rustc's, word for word** (expected text: `derives_<release>.txt`), except for `let _: AssertParamIsClone<u8>;`, which runs nothing and is left out.

## Compared with other ways

| | |
|---|---|
| **A. rustc's text** (chosen) | One description, compared with rustc by text. Which impl `Clone::clone(&self.a)` means needs the type of `self.a`, so it waits for lane `calls` |
| **B. From the fields, when asked** | Stores nothing. But types, drops, closures, "handed over" and `check-reach` each work on the tree of a body, so each needs a second version for derives. The way back, "who runs `Glass::clone`?", has to go through all derives |
| **C. From the fields, when stored** | As B, but with links in the row. The same rows as D, still no tree |
| **D. Text with types:** `<Glass as ::core::clone::Clone>::clone(&self.a)` | Can be looked up today: 7,037 of the 12,634 methods have no gap. But it saves no wait, see below, costs more, and is no longer rustc's text |

Median of 4 runs (D: best of 3), whole workspace (45,462 bodies), release build, 4 threads:

| | now | A | D |
|---|---|---|---|
| Rows | 1,534,860 | +12,597 (0.8%), all in `body_user` | +41,148 (2.7%) |
| Saved file | 399.9 MB | +10.0 MB (2.5%) | +25.4 MB |
| Memory after parsing | 679 MB | +82 MB (12%) | +110 MB |
| Peak | 1,242 MB | +98 MB | +180 MB |
| Parsing | 6.7 s | +0.3 s | about +1 s |
| Looking up what code names | 3.2 s | +0.0 s | +6 s |
| Storing, with that lookup | 11.9 s | +1.0 s | +7 s |

B costs nothing here, and has the extra lookups of D (6 s for all) at the questions. A has 258,354 expressions, 26% more than now: lane `calls` has to count on them.

**What step 3 costs**, median of 6 runs in turns with the version before, the workspace after the big merge: 7,142 rows more (0.45%), file +8 MB, memory after parsing +53 MB (1,006 before), peak +67 MB (1,648), storing +0.7 s (12.8 s). Parsing and looking up: under 0.1 s, less than between two runs. 161,473 expressions more. This is less than forecast since `fmt`, a third of the methods, has no code yet: 8,298 methods have.

**Why D is not worth it now:** with A or D, `check-reach` finds 336 derived methods clear that were open, D one more, of about 12,500 (without tests). The others wait for the same things as written code: types, `std`, drops. Once `calls` is there, A gives what D gives.

## What runs that is not a field's own method

Read in `rustc_builtin_macros/src/deriving` (1.101) and in what rustc prints for a file with all cases.

| Case | What rustc writes, and what follows |
|---|---|
| `Clone` on a `Copy` type | `*self`: nothing of the fields runs. **Only without type parameters, and only if `Copy` is in the same `#[derive]` or an earlier one.** `#[derive(Clone)] #[derive(Copy)]` runs each field's `clone` |
| `PartialOrd` beside `Ord` | `Some(Ord::cmp(self, other))`: the fields' `cmp`, not their `partial_cmp`. The same condition as above. An `Ord` written by hand is not used |
| `PartialEq` | `self.a == other.a`; first the fields with a number, `bool`, `char` or `()`, but not `usize` and `isize`. An operator, so lane `runs` answers it |
| `Debug` | Each field goes to `Formatter` as `&dyn Debug`, and the last one as `&&field`, so through `impl Debug for &T` of `std`. Its `fmt` runs, but the text does not call it: this is a value handed over, and needs the conversion to `dyn` from `calls` (step 5 below). The writer behind the `Formatter` is chosen by whoever made it |
| `Hash` | `state` is an `__H: Hasher` of the caller, whose `write` runs. An ordinary type parameter |
| Enums | `discriminant_value(self)`, a function of the compiler that runs nothing of ours. It gives an `isize`, or the number of `#[repr]`, whose `==`, `cmp` and `hash` are `std`'s |
| `#[repr(packed)]` | `&{ self.a }`, a copy: rustc demands `Copy`, so nothing is dropped |
| `Default` | Each field's `default`; for an enum the `#[default]` variant, which runs nothing |
| `Eq`, `Copy`; unions; an enum without variants | No code that runs; `*self`; `match *self {}` |
| `Shelf<T>` | `T`'s `clone`, chosen by the caller, as in written code. `PhantomData<T>` calls the `clone` of `std`, which has no `T: Clone` |
| A `clone` that panics | The fields made before it are dropped. Lane `runs` finds this in the tree without a special case, by its rules; not tried |

## Three traps

1. **`fmt` would look complete.** In the prototype all links of a derived `fmt` are known, while `Glass::fmt` is in no row. So `Debug` keeps the gap `Derived` until `calls` stores values that are handed over as `dyn`. For the
   others the open part shows, as "any impl of `Clone`". Since step 4 a step into `std` is the gap `std`, so the tree alone
   would say `can't tell` and not clear; the gap stays until the conversion to `dyn` is followed (step 5).
2. **Derives of packages look the same.** 4,241 methods of `serde` and `thiserror` impls have an empty body too, and the check for "derived" does not tell them apart. In the first prototype 139 of them came out "clear", which is false. They keep the gap. A test for that comes first.
3. **`Clone::clone(x)` was not understood**, in written code either: for a trait of `std` the lookup took `Clone` for a type, and gave a gap that names unrelated items. `core::convert::TryFrom::try_from(x)` was worse: it was stored as that one function of `std`, without a gap, though an impl of ours can run. Fixed in step 3 (`leads_outside` in `names.rs`): each impl of the trait can be meant.

## Derives on items inside of functions

16 in the workspace. Today they add nothing and no gap: `fn derive` in `walk.rs` takes the fields' types as enough. That is hidden only because items in code are a gap for other reasons, so **it has to be a gap first**. Later the impl goes into the
items of the block, like items that a macro makes there: a derive is one more pending call of `bodymacros`.

## Tools, search, updates

- `method.body` stays empty: no text for edits, search or vectors. Tools know these items by their call and show the derive in the file. Places in the `body` row count in the made text (`macro_call.made_text`, stored already), as for functions that a macro makes.
- "Used by" gets longer: a variant is named by up to six derived methods. Tools list users that a derive made after the others, by one line for each derive.
- The hash of a derived method changes when a field changes, since its text does. That is right: it does something else now. IDs stay.

## rust-analyzer

It has the text of every derive (`hir-expand/src/builtin/derive_macro.rs`), in its own form (`a.clone()`, `debug_struct("Lamp").field(..)`), which runs other functions than rustc's. The built-in ones are not really expanded: only the header is worked out, "to save time
and memory" (`hir-def/src/builtin_derive.rs`). An editor needs no more; a check of what runs does.

## How it is judged

1. `derives.rs` compares bodies too, and gets the cases above that it lacks (`#[repr(u8)]`, more than 5 fields, `PartialOrd` before `Ord`).
2. Done for 141 packages (instead of the 47 used for the headers), against `-Zunpretty=expanded`: 22,972 impls equal, 116 not. Of these, 105 are not made (`object`, `gimli`: `core` is also the name of a package there that is not on disk, a gap with that text), 8 are on an enum that a procedural macro makes (`json5`), and 3 have one field more (`#[cfg(test)]`, `regex-automata`). It found a mistake that the single types did not show: `usize` and `isize` do not count as numbers. The command is `compare-rustc --derived`. With step 3 and the code from the graph: **22,961 equal, 0 wrong**, 127 with a cause: the 116 above, and 11 beside a derive that is not known. 5 more packages do not compile alone and are not compared.
3. `check-reach --programs`: a door behind each trait's field method, one behind each condition in the table, one in a local type. These are the 19 programs in `tests/rustc_reach/derives.txt`; none is missed, and the walk over the machine code (`--binary --programs`) opens the door in all 15 that have one. `--mir` for derived methods (each call that rustc has must be there): not run yet.
4. `read-packages` before and after, 939 packages after a build with the known rustc: none lost, no ID changed, 24,851 new rows in `body_user` and 348 gone, all of them wrong users from trap 3. The same time, largest memory 762 to 775 MB. Packages of the registry have no build, so without that only the gaps change.

**Other releases of rustc write other code**, and it can run other functions of ours (`PartialOrd` does not always go through `Ord`). So for a toolchain that was not compared, derived methods keep the gap, with the release in its text. There is one such release, `STANDARD_RELEASE`, the same as for the macros of `std`, and the test reads `derives_<release>.txt` by that name: `make.sh` makes it. Without a `ComparedRustc` nobody gets the code from `ploke-mbe`.

Whether the last build was with it is one yes or no, and that is in `inputs_hash` of each package, so a build with another rustc leads to a new parse. This is why the gap names the release that is needed, not the one that was found: from one unknown release to the next nothing is parsed again, and the text would be old.

**A derive that is not known beside one of `std`** could be `Copy` or `Ord` by another name. Then `Clone` or `PartialOrd` keeps a gap, but only where the text would differ.

## Resolved, open, missed

- **Resolved by this lane:** the code of all built-in derives on items in files and in what macros make.
- **Open, with a cause:** derives of packages; `fmt` until the conversion to `dyn` is followed, `core::fmt` is read and the writer is decided (step 5); which impl is meant, until `calls`; derives in functions, until `bodymacros`; `#[derive_const]`; default values of fields (nightly).
- **Missed:** none known.

**In steps** (1 to 4 are done): (1) the gap for derives in functions, and the test for package derives; (2) bodies in `ploke-mbe` with the comparison; (3) let them through, `FORMATS` gets a line; (4) `check-reach` reads them (2027-01-01, next section); (5) `fmt`: analysed on 2027-01-01, not built; see step 5. Local types: open, until `bodymacros`.

## Step 4: `check-reach` reads them (2027-01-01)

`is_read` in `xtask/src/reach/stored.rs` demanded a written body, which a derive never has. A derived method is read now when its code is in the graph, which is so only for `DerivedCode::Known`: it has a tree and the stored uses of its body. `Debug` (`HandsOver`), another compiler, a derive beside one that is not known, and the derive of a package have no tree and keep the gap `derived`. A derive inside a function stays a gap of the function (`macro`, `not-in-graph`).

What comes out, by the rules that written code gets:
- `PartialEq` compares the fields with `==`, an operator that is resolved by its type. A door behind the `eq` of a field is found.
- `Clone`, `Default`, `Hash`, `Ord` and `PartialOrd` call the trait by its path, as rustc writes them: `::core::clone::Clone::clone(&self.g)`. Since 2027-01-01 this is what the type of the field has (section 7 of [design-inference](design-inference.md)), in written code too, so a door behind a hand-written `clone`, `cmp`, `hash` or `default` of a field is found. It needs the record of the standard library: without it ploke does not know what `clone` takes, and the method is `can't tell` with `trait-item` and `drop`. Where the field is of `std` (`String`, `Vec<Lamp>`), the impl is one of `std`, which is not read: that stays `trait-item`, as `x.clone()` does. Those of `u8`, `bool`, `()`, `&T` and the like are read where they run nothing, as `Clone` and `Default` do ([design-std-bodies](design-std-bodies.md)).
- `*self` (a `Copy` type beside `Clone` in the same or an earlier `#[derive]`, unions) and a type without fields run nothing: clear.
- A field of `std` or of a package, as `String`: its method is `std` or `package`, not read.
- A type parameter: as the caller says, `trait-item`, as in written code.
- `#[cfg_attr(all(), derive(Clone))]` is made and read as the others are.

On ploke, written code without tests, `with-std check-reach --pieces` at the start of 2027-01-01 and after: 17,361 derived methods went from 0 clear, 0 forbidden, 17,361 can't tell to 1,860 clear, 24 forbidden (all by the rule for protected code that is no entry point), 15,477 can't tell. Of the 16,877 pieces whose only reason was `derived`, 1,894 are clear and 14,947 can't tell: 8,398 name a derived method that is still not read (`Debug`, and `Serialize`, `Display`, `Error` and others of packages), 2,396 have only `trait-item` (the call by its path), 2,067 `drop` and `trait-item`, the rest `deref`, `drop`, `operator` and `std` from `PartialEq` and `PartialOrd` on enums (`discriminant_value`).

With calls of a trait by its path (same day, same command, code of 7876d08c1): clear derived methods go from 1,863 to 1,887. Of all 73,436 pieces, tests included, those whose only reason is `trait-item` go from 7,194 to 6,802. Few become clear, because most such paths lead to an impl of `std` (`String`, `usize`, `Option<String>`), which is not read.

Tests: `the_code_of_a_derive_of_std_is_read`, `a_derive_inside_of_a_function_stays_a_gap` and `the_derive_of_a_package_is_not_read` in `xtask/src/reach/listed.rs`. The 19 programs of `tests/rustc_reach/derives.txt`: 1 found (`field_eq`), 1 cleared, 17 can't tell or not cleared, none missed.

**Open after step 4:** what the impls of `std` run (above); `fmt`, whose text is rustc's but whose body is not read, since each field is handed over as `&dyn Debug` and `check-reach` does not follow that (`Impls::in_table` says what stands in the table and is used nowhere yet). What that takes is written out in step 5.

## Step 5: `fmt`, analysed (2027-01-01; nothing built)

**The rule, as rustc 1.101.0 has it.** A derived `fmt` gives each field to `core::fmt::Formatter` as `&dyn Debug`, and the last
field as `&&field`, since the last one may be without a size (`rustc_builtin_macros/src/deriving/debug.rs`, `expr_for_field`; the
text in `derives_1.101.0.txt`: `debug_struct_field2_finish(f, "Named a b", &self.a, &&self.b)`). Up to five fields go to
`debug_struct_field{1..5}_finish`, more to `debug_struct_fields_finish` with `let values: &[&dyn Debug] = &[..]`, a type without
fields to `write_str`, an enum without fields to `write_str(match self {..})` and from five variants on to
`debug_c_like_enum_write_str`; a packed one gives a copy, `&{ self.a }`, for which rustc demands `Copy`. Each argument is a
conversion to `dyn` (`rustc_hir_typeck/src/coercion.rs`, `coerce_unsized`), and the collector counts every method in the table of
the erased type as used **by the function with the conversion** (`rustc_monomorphize/src/collector.rs`, `visit_rvalue` →
`create_mono_items_for_vtable_methods`; the table is `vtable_entries` in `rustc_trait_selection/src/traits/vtable.rs`: the
methods of the trait and of those above it, without `where Self: Sized` and without those whose `where` does not hold), and its
drop glue if the type needs one. Then `core::fmt` calls `<T as Debug>::fmt` of each value (`fmt/builders.rs`, `DebugStruct::field`
and `DebugTuple::field`) and writes through `Formatter { buf: &mut dyn Write }` (`Formatter::write_str`). The writer is chosen by
whoever made the `Formatter`: `format!` a `String` (`alloc::fmt::format`), `println!` an `Adapter<Stdout>` (`core::io::write`,
`default_write_fmt`), `write!(file, ..)` an `Adapter<File>`; with `{:#?}` `core::fmt` puts a `PadAdapter` in front
(`Formatter::wrap_buf`), which is a join into the same group.

So the erased type of the last field is `&T`, and its `Debug` is `impl Debug for &T` of `std`, which calls that of `T`. **A type
with one field reaches the `Debug` of that field only through a body of `std`.** Checked with `-Zprint-mono-items` on `field_debug`
of `derives.txt`: `<&G as Debug>::fmt`, `<G as Debug>::fmt`, `<L as Debug>::fmt`, `door`, `start`.

**The forms**, with what runs of ours and what `check-reach` says today. The programs are `debug_*` in `tests/rustc_reach/debug.txt`
and two in `fool.txt`; rustc ran them (`debug_ran.txt`): 19 open the door, 6 do not. `debug_ran.txt` also says which functions of ours
rustc compiles into each, and that is the rule above in every row: `debug_field_with_written_debug` has `G` as a field that is not
the last, and lists `<G as Debug>::fmt` alone; `debug_last_field_with_written_debug` lists `<&G as Debug>::fmt` before it;
`debug_derived_holding_one_with_a_door` lists `<G>`, `<Inner>` and `<L>`, since `inner` is not the last field of `L` and `g` not
that of `Inner`.

| Form | What runs of ours | Today |
|---|---|---|
| struct, tuple struct, a variant with fields | `<A as Debug>::fmt` of each field but the last; the last through `<&B as Debug>::fmt` of `std` | `can't tell`, `derived` |
| unit struct, enum without fields (also many variants) | nothing of ours, only the writer | the same |
| more than five fields; `#[repr(packed)]` | as the first row | the same |
| generic `T: Debug` | `T::fmt`, as the caller says | the same |
| field `&T`, `Box<T>`, `Vec<T>`, `Option<T>`; a type that contains itself | the impl of `std` runs `T::fmt` | the same |
| field `dyn Debug` | `&*self.d` is `&dyn Debug` already: no conversion, whichever impl was put in | the same |
| field `fn()`, `*const T` | the impl of `std` prints the address: nothing of ours | the same |
| field of a package | the impl of the package | the same |
| `{:?}` in `format!`, `write!`, `println!` | the caller hands `<T as Debug>::fmt` over (`rt::Argument::new_debug`); the writer is made inside `std` | the caller: `can't tell`, `std` |
| `#[derive(Debug)]` inside a function | the item is a gap of the function | `macro`, `not-in-graph` |
| harmless attributes beside it (`#[allow]`, `#[must_use]`), a helper of another derive (`#[serde(..)]`) | nothing changes for `Debug` | `derived` only |
| an attribute macro on the type | the macro runs first and can change all of it | `attribute-macro` and `derived` (repaired, below) |

Tests: `a_derived_debug_is_open_in_each_of_its_forms` (the first eleven rows and the last but one; 23 derived `fmt`, each `can't tell`
with `derived` and nothing else; nothing clear but a function that formats nothing and `*self` of a `Copy` type),
`a_helper_attribute_beside_debug_is_no_macro`, `a_derive_beside_an_attribute_macro_on_the_type_is_not_trusted` in
`xtask/src/reach/listed.rs`. A written `Debug` that opens a door is forbidden through each way of writing it (builders, `write!`,
`Display`), and the caller stays `can't tell` with `std`.

**What stands in the way.** Each is a lane of its own; none is built:

1. **The tree.** `keeps_bodies` (`syn_parser/src/parser/visitor/bodies.rs`) reads the code of a derive only for
   `DerivedCode::Known`; `Debug` is `HandsOver`, so it has no tree. Reading it alone is safe and useless: its steps go into
   `core::fmt`, which is the gap `std` since step 4.
2. **The conversion to `dyn`.** `check-reach` follows none. `CodeTypes::erased` and `Impls::in_table` (`resolve/impls/erased.rs`)
   say for each conversion which methods of ours stand in the table; built on 1 Jan and compared with `-Zprint-mono-items` on 13
   programs, and used by `reach/` nowhere. They are the maker's link of G2 and G3 in [design-calls-through-values](design-calls-through-values.md).
   Wired in, a door behind a written `Debug` of a field is forbidden where the field is not the last. The last one is
   `<&T as Debug>::fmt`, which `in_table` gives as `std`: still `can't tell`.
3. **`core::fmt` itself.** Every derived `fmt` calls `Formatter::*`: `std`, not read (box H2, [design-std-bodies](design-std-bodies.md)).
   What a call into `std` runs of ours is built too (`Impls::run_by_std`, `resolve/impls/given.rs`: what the bounds let run, the
   pointers to code in the values given, what can be dropped), tested, and used by `reach/` nowhere (G4). It would settle
   `<&T as Debug>::fmt` and `Box<T>`, `Vec<T>`, `Option<T>` by their bounds, without their bodies. For `Formatter` it asks for
   the `dyn Write` in it, which is the next point.
4. **The writer.** `Formatter.buf` is `&mut dyn Write`, a group with every `fmt::Write` in the program: `String`, `Formatter`
   itself, `PadAdapter`, `Adapter<W>` for each `W: io::Write` (`File`, `Stdout`, `TcpStream`, ..), and ours. By the rule of
   design-calls-through-values the caller's link leads to the whole group, so nothing that formats would be clear until `std` and
   all packages are read. Under "The bottom" design-std-bodies notes the rule of the second tool: **"Given": for a trait such as
   `fmt::Write`, only the maker of the value is charged; a `Display` impl writes to a target that it does not choose.** That is the
   sentence of this task ("which whoever made it has chosen"), and it is the maker's link again: `format!` charges nobody in our
   code, since `std` makes the `Formatter`; a value of ours that reaches a `Formatter` is charged to the function that hands it
   over (G4). **To decide by the owner** (step 6 of design-calls-through-values, H3): the whole group, or "Given" for `fmt::Write`
   and `io::Write`. With "Given", a writer of ours that opens a door in `write_str` is forbidden where it is converted, and
   whoever hands it to `std` with a bound (`W: fmt::Write`) too.
5. **Scalars.** `<u8 as Debug>::fmt`, `bool`, `char`, `str`, `String`: bodies of `std` that write through the writer and run
   nothing of ours. They need no rule of their own: once `core::fmt` is read they are steps of `std` as any other. Without H2 a
   line of trust for the `Debug` impls of the scalars ("writes; runs nothing of ours") would settle them, and is a list by hand.

So no derived `Debug::fmt` can be clear tonight, whatever is built in `reach/`: points 3 and 4 are not ours to settle. What can be
built is point 2, the general rule for every conversion to `dyn`, which makes doors behind the fields forbidden. It is left to the
lane that wires G2 and G3 into `check-reach`, so that `Debug` gets no path of its own that the general rule has to undo.

**Found and repaired on the way:** an attribute macro on the type itself did not count for the methods that a derive made of it,
while a macro on the module around it did (`Graph::home` in `xtask/src/reach/stored.rs` walks from the method over the impl to
the module, and the type is not on that way). `Clone` beside `Copy` was clear, though the macro runs before the derive and can
take `Copy` away and give other fields. Now the type of each impl (`type_user` with the role `ImplSelf`) is on that way, also for
code that is not read. The sides, each in the test: the macro on the type (was missing), on a module around the type, on a written
impl, on the type for a written `Debug` (was `derived` alone); code that reads a field of the type was `can't tell` already.
Programs `derive_beside_an_attribute_macro_on_the_type` and `debug_beside_an_attribute_macro_on_the_type` in `fool.txt`.

**Resolved:** nothing of `fmt`. **Open, with a cause:** 1 to 5. **Missed:** none known.

## serde and thiserror: a proposal (2027-01-01, not built)

`ploke-mbe/src/modelled` knows the headers of the impls that `Serialize`, `Deserialize` and thiserror's `Error` make (114 of 114
test impls equal rustc's), and their methods have no body. In ploke, 2,197 `serialize`, 1,981 `deserialize`, 97 `Display::fmt` and
42 `Error::source` are `can't tell` with `derived` as the only reason (`pieces-after-paths.txt`). Their 2,259 items, read from
the source by a script that classes each field by its text (55 items are in `include!`d files or made by `string_id!`, and were
not read; they carry 319 of the methods, so the columns do not add up to the total):

| Methods | total | item has only own or scalar fields | also `Option`, `Vec`, `String` .. of `std`: no field of a package and no parameter | a field of a package or a parameter |
|---|---|---|---|---|
| `Serialize::serialize` | 2,197 | 984 | 988 | 62 |
| `Deserialize::deserialize` | 1,984 | 911 | 859 | 65 |
| thiserror `Display::fmt` | 97 | 43 | 33 | 17 |
| thiserror `Error::source` | 42 | 9 | 17 | 13 |

So of the 2,204 items read, 96% (2,117) have no field of a package and no type parameter, and 48% (1,059) have own or scalar fields
only.

| Way | What it settles | What it costs |
|---|---|---|
| **A. The text as rustc's expansion has it** (`derive/body.rs` for these derives) | The bodies are in the graph and read like all code: `serialize` calls `serialize_struct`, `serialize_field("g", &self.g)` and so the field's `Serialize`, ours or serde's. The forms are those of `serde_derive` (`ser.rs` 1,368 and `de.rs` 975 lines, over `internals/attr.rs` 1,818 and `ast.rs` 225 in 1.0.230; tagged enums go through `_serde::__private::de::Content`), compared with `-Zunpretty=expanded` of packages for each version in the lock files, as `derives.rs` does for one release. thiserror is smaller: `expand.rs` 570, `fmt.rs` 253, `attr.rs` 284 lines in 1.0.69; `Display::fmt` writes with `write!(f, ..)`, so it is `std` like every written `Display` | The largest text of all derives; one comparison per version (`serde_derive` 1.0.228, `thiserror-impl` 1.0.69 and 2.0.18 in our lock file); a new release is a new comparison, as `STANDARD_RELEASE` is |
| **B. The real macro in a closed room** | What A does, for every version and form, with no rules written: the answer is read from the tokens that the macro gives back | A build of the proc-macro crate and a run for each item, with the limits of question 23 ([2026-12-30_generated-code.md](../../2026-12-30_generated-code.md)): "no procedural macro is ever run by ploke" is the rule today, and the cage waits for the owner. The answer must be a pure function of the item (serde's and thiserror's are), recorded by version and hash as the records of packages are |
| **C. Smaller: the fields in place of the body** | For the items of the third and fourth column (3,844 methods): "each field's `Serialize`, and `S` as the caller says", as `fmt` above, with no text | A second form of body for derives, which the table at the top turned down (B and C): drops, types and `check-reach` each need it again, and "who runs `Lamp::serialize`?" has to go through all derives |

**What each one settles, with the reasons of `check-reach` as they are.** `serialize` and `deserialize` take `S: Serializer` and
`D: Deserializer<'de>` as parameters, so the method stays "as the caller says" in all three ways; what becomes judgeable are the
callers (`serde_json::to_string(&x)`), and only where the field's own impl is read: serde's `impl Serialize for u32` is a body of a
package. `Display::fmt` of thiserror is `std`. `Error::source` gives `Some(source as &dyn Error)`: a `dyn`, open until G2 and G3.
So A or B change `derived` into `parameter`, `package`, `std` and `dyn`, and settle callers only after what `fmt` waits for too.

**Proposal:** none of the three tonight. B is the right way once the owner allows the cage, since it covers the forms and versions
of A at once; until then the headers stay and the methods keep `derived`, which is honest. If a start is wanted, A for thiserror
alone: few forms, one version in the lock file, compared as `derives.rs` compares.

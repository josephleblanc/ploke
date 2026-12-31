# Review: design-package-records.md

"rustc ran it" means rustc 1.101.0 ran the program; the programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/records/run/` (built files removed). What ploke does was only read (branch `wren/m-all` at 926048849). No ploke test was run.

## 1. In short

The form is sound: one file for each package, no bodies, entries read on demand, a second file for steps, two fingerprints, made from the library and never with its tests.
**The key is not.** It covers too little of what lies below (finding 1) and not all of the package's own inputs (finding 5). A record can then be old under a right name, and nothing notices.
**Two things that rmeta keeps are dropped and give a wrong answer, not an open one:** which names a `pub use other::*` does *not* bring (finding 2), and the global allocator (finding 3).
All of this has to change before files are written (step 4 of the page). In memory, as today, finding 1 does no harm: records are made again from the bottom up.

## 2. Findings, worst first

**1. The key takes the *names* of the packages *directly* below. Both limits are wrong.** Kind 1. rustc ran both cases; that ploke would keep the old record is an argument from the page and the code.
The second review of the gate found two examples, and design-gate.md, 4.8, already has another key. **Both are confirmed:** `pub use a::*` under (b); `fn make() -> [u8; b::SIZE]` with `SIZE` 4 and then 8 ran another impl in rustc. One addition: ploke writes the *text* `b::SIZE` today, so only rule 3 of the page (the value goes in) would make this record old. The fault is wider than the two:

(a) *Signatures below do go into a record.* The page says "Signatures below are not needed" and "a change in `B` cannot change what `C` says".
```rust
// b:  pub type Slot = Soft;                    later: = Hard;       (the names are the same)
// c:  pub fn slot() -> b::Slot { .. }          its text never changes
c::slot().clear()                            // Soft::clear before, Hard::clear after
```
- rustc ran it. The same happens with a default argument (`pub struct Holder<T = Soft>`, `fn holder() -> b::Holder`). An associated type (`-> <b::Key as b::Way>::Out`) changes too; ploke leaves that one open today, and it joins the others once it is worked out. With the old `c` beside the new `b`, rustc refuses: E0460, "found possibly newer version of crate `b`".
- ploke's code expands aliases and fills in defaults *while it makes the record* (`known.with`, `type_at` and `trait_args`, called from `make.rs` and `lower.rs`). So the record of `c` says `Soft`.
- The user is read again, since "all" of `b` has changed. It is then read with the old record of `c`.

(b) *Not only the direct ones.* `b` has `pub use a::make; pub use a::inner::*;`. `c` depends only on `b`, calls `b::make!()` and has `pub use b::Pick`. After an edit in `a` the call makes another impl and `Pick` is another type (rustc ran it). `b` holds only links, so its names are the same, and `c` keeps its key.

**Rule:** a record may hold only what its key covers. For outside packages: the key is the own inputs plus the *keys* of all packages below, so it covers the whole graph. Cargo does this (`Fingerprint.deps`), and so does rustc (`upstream_crates` in the crate hash). It costs nothing, since a download does not change by an edit.
For own packages, where stopping early matters, there are two ways: keep everything from below as it is written (`b::Slot`, not `Soft`), or write down each question asked below with the fingerprint of its answer (section 5 of the page, used for records as well). The second is rustc's way and the safer one. The first has to be right in each place of `lower.rs`.

**2. A glob of another package brings names that rustc hides.** Kind 1. rustc ran it; ploke's side read. It is so today, not only in the plan.
```rust
// a:     pub use other::*;   fn run() {}          // private, and it hides other::run
// ours:  fn run() { /* opens a door */ }
fn main() { use a::*; run(); }                    // rustc: our run
```
- `a::*` has no `run` for others. rustc writes the resolved list, with hiding applied (`module_children_reexports`).
- ploke gives out `MoreNames::Glob(path)`. `offered_by` in `unresolved/outside.rs` drops the hidden names for globs *inside* the package, not for those of other packages. The call then goes to `other::run`.
- Rule 1 of section 4 leaves private functions out of the record, so a reader can no longer find out.
- **Rule:** what a module offers is worked out when the record is made: either as the finished list, or as a link *with the names that it does not bring*. Every private name counts for this (functions, consts, `use`), in its namespace. These names belong to the fingerprint "Names".

**3. The global allocator disappears.** Kind 1. rustc ran it; the page's side is an argument.
- `#[global_allocator] static A: Loud = Loud;` in a library, with nothing `pub`. Our program only calls `lib::nothing()`, and every `Box::new` runs code of that library.
- Rule 1 leaves private statics out. The reader sees a complete record without an allocator, so the answer is "there is none". rustc keeps `has_global_allocator` in `CrateRoot` and looks through *all* packages (`inject_allocator_crate`).
- design-std-bodies.md checks `#[global_allocator]` "once for the whole program". It needs this fact from each package.
- **Rule:** a record has a part for what acts without being named: allocator, panic handler, items that others fill in (`externally_implementable_items`). It is always there and says yes or no. Everything else that rule 1 leaves out should be counted in the record.

**4. "Package" in "(package, path)" is not defined, and the code uses the name of the library.** Kind 1. rustc ran it; ploke's side read.
```rust
// a 1: macro door => $crate::act()  (hard)      a 2: pub fn act()  (soft)
// b (on a 1): pub use a::door;                  ours (on a 2 and b):  b::door!()      rustc: act of a 1
```
- `with_crate_names` replaces `$crate` with `::a`. In `Known`, a name in the member's own list comes first (`!names.contains_key(library)` in `known/packages.rs`), so this is `act` of a 2.
- **Rule:** a package in a record or in made code is an identity (name, version, source, features, host or target), never a name. The names used in the code are a second table.
- That table must hold packages which are *not* direct dependencies too: an item that a macro makes can name a package for which `c` has no name. rustc writes all packages of the session (`encode_crate_deps`).

**5. The package's own inputs are not all in the key.** Kind 1 or 2. Argument, against Cargo's source.

| Missing | Why it counts |
|---|---|
| Name, version and source of the package | `env!("CARGO_PKG_VERSION")` in a const; two copies with equal source. If the file says "needs `a` 0.3" and the key does not, two projects with other versions below share one wrong file |
| The target by name; `debug_assertions` and `panic` of the profile, set by package | They are `cfg`. "`cfg` as Cargo uses them" should name them: `Unit` and `compute_metadata` have the profile and the flags |
| `env!`, `option_env!`, `cargo:rustc-env` | Cargo follows them (`# env-dep` in the dep-info) |
| Files of `include_str!` and `include_bytes!` | The length is part of a type. rustc lists them as inputs |
| The *commit* of Rust, not only the release | design-std.md: "release **and** commit" |
| What stood in for a macro package | Its output is in the record. The page quotes this warning itself in section 8 |

"97 packages have the same features in both, and one record is enough" holds only if all packages below are equal too. Cargo has `dep_hash` in `Unit` for this case, and ploke's `finish` in `features.rs` does it right.

**6. "None was refused" and "nobody has compared".** The page is honest here, but step 5 (use) must not come before step 3 (the judge). All of findings 1 to 4 would show there if the test packages include a middle package, two versions, and an edit below.

**Sound, tried and not broken**
- *Private methods left out:* `fn clear` private in `store`, `trait Wipe` with `clear` in ours: rustc takes the trait's (ran). It drops methods that are not accessible (`probe.rs`, `push_candidate`).
- *`pub(crate)` items that a `macro_rules!` of the package reaches:* cannot be used from outside, so leaving them out is right.
- *`#[doc(hidden)]`:* has no meaning for names. The page does not mention it and need not.
- *Circles:* only through dev-dependencies, which Cargo ignores for packages that are not ours. "Library first, never its tests" removes them.
- *Memory:* the parts in use are small, and one table for each record is rustc's way.

### Left out compared with rmeta: wrong or open?

| rmeta has | A question then gets |
|---|---|
| Resolved globs with hiding | **wrong** (finding 2) |
| Global allocator, panic handler | **wrong** (finding 3) |
| Impls inside of functions and `const _` | **wrong** (review of design-traits-across-packages.md, finding 2) |
| Output of all macros | open, if each place is counted (921 calls); derives and attributes are not (same review, finding 3) |
| Hidden type of `impl Trait`, what an `async fn` holds | open, as the page says |
| MIR of consts and `const fn` | open, or the text (rule 3) |
| MIR of generic functions | open until the second file is there |
| Specialization (`defaultness`) | only `std` can use it |
| Positions, documentation, lints | not asked |

## 3. Contradictions

| Here | There |
|---|---|
| Section 3, "Signatures below are not needed"; section 4, "cannot change what `C` says" | Section 4, rule 3: the *value* of a const is in it. And `make.rs`, `lower.rs` (finding 1) |
| Section 4: names of the direct packages | design-gate.md, 4.8: "*all* of what the packages below say, not only their names" |
| Section 2: a `pub use` into another package "is dropped" | The code follows it when it makes the record (`known/tree.rs`). The page is older than the code |
| Section 3: names as paths | The code has (package, number), which is way A of the table |
| Header: "ploke itself reads the record of `std`" | design-outside-signatures.md: `ploke-eval` and all tests have no records; the app has them only on a branch that is not merged |
| 887 records, 43 MB | design-outside-signatures.md: 927 and 47 MB, then 701. "I did not find out" |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Crate hash covers the encoded metadata, the options and all hashes above it in the graph (`with_encode_metadata_header`, `crate_hash`) | Names of the direct packages | Chosen | Fewer records made again | Finding 1 | **change** |
| A mismatch below is an error (E0460) | No hash in the table of packages, by design ("without a hash") | Chosen | An edit below leaves the file | Nobody notices an old one | **change**: write down the key of each package below, compare on load |
| `CrateDep` for all packages of the session | Packages that are named | Happened | Smaller | Finding 4 | **change** |
| Children of a module are finished, with hiding | A link for `*` | Chosen | An edit below leaves the file | Finding 2 | **change**: link with its exceptions |
| Facts for the whole crate in `CrateRoot` | None | Happened | None | Finding 3 | **change** |
| Numbers across files | Paths | Chosen | Records of own packages survive edits | A table, one lookup. Items without a path (in a body) need a rule | keep |
| One hash for a crate | Two, later one for each entry | Chosen | Fewer packages read again | More rules to keep right | keep. The pattern without `..` is a good guard |
| Private functions are in it | Left out | Chosen | The most frequent edit changes nothing | Findings 2 and 3 | keep, after both are closed |
| Reads a body to see whether a hidden type is `Send` | Open, with a cause | Chosen | No bodies | Stays open | keep |
| Made by compiling: macros run, `cfg` is a fact | Made by reading | Decided by the owner | No compiler | 921 calls not expanded | keep |
| Source hashed by `rustc` in the metadata | Only for `std` (MD5 in the `.rmeta`, design-std.md) | Happened | – | For other packages nobody checks that the source read is the source built | unclear: the same check on the `.rmeta` of a few packages would settle it |

## 5. Sources

- **In full:** the page; design-std.md, design-dependencies.md, design-what-counts.md with its review, design-outside-signatures.md; dev guide: `backend/libs-and-metadata.md`, `queries/incremental-compilation.md`, `queries/incremental-compilation-in-detail.md`, `queries/query-evaluation-model-in-detail.md`; Cargo book: features, resolver, build cache, overriding dependencies; Reference: preludes, extern crates. ploke: `known/packages.rs`, `known/make.rs`, `known/file.rs`, `known/tree.rs`, `known/names.rs`, `unresolved/outside.rs`.
- **Only these parts:** `rmeta/encoder.rs` (560–968, 1165–1215, 1495–1772, 1850–1890, 2232–2272, 2345–2470, 2560–2895), `rmeta/mod.rs` (1–760), `creader.rs` (380–1300), `locator.rs` (1–215, 640–960), `hir/map.rs` (1160–1310), `StableCrateId` in `def_id.rs`, `probe.rs` (880–918); Cargo `fingerprint/mod.rs` (1–1040, 1500–1730, 1825–1900), `compute_metadata`, `dep_info.rs` (240–520), `unit.rs`; ploke `lower.rs`, `stored.rs`, `expand/packages.rs`, `expand/features.rs`; design-gate.md (4.8), design-std-bodies.md, design-runs-of-types.md (the places named).
- **Could not get:** `rustc_incremental` is not in the local copy. Issue 158844, PR 156940 and GHC's `Recomp.hs` are only on the web and were not read; what the page says of them is not checked.

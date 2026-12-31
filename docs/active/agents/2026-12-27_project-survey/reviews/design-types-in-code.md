# Review of design-types-in-code.md: the three kinds of types in bodies

rustc 1.101.0 ran the programs (sources in `reviews/frame/`). What ploke does was read on `wren/m-all` (`926048849`) and not run. Kinds: 1 wrong "clear", 2 wrong answer, 3 stays open, 4 slow or complicated. The rules of inference have their own review (`design-inference.md`); here it is the place of this step between the others.

## 1. In short
- **Sound in its three main decisions:** *withheld* beside *known* and *not known yet*; one body at a time from signatures only; a stored fingerprint for each package that a body was read with.
- **What comes out is not enough for the next step.** Type arguments of calls and the questions that a body asked are not in the list (2, 3).
- **"Not known" for old types works for what was found, and not for "nothing runs here"** (1). Today no such row exists. The next planned step makes them.
- The text on what the fingerprint contains is wrong and the code is right (4). Whoever builds from the page would bring a fault back.

## 2. Findings

**1. An old "nothing" cannot be hidden. Kind 1 once `design-unwritten-calls.md` is built as written. rustc ran it (`absent.rs`); the rest is read and argued.**
```rust
fn sum() -> u8 { base::make() + 1 }     // never edited
```
`make` returns `u8`: nothing runs. After an edit in `base` it returns `Lamp`, whose `Add` opens the door. rustc ran both.
- The page: "What a package that is not current says is **not known**, and not at least." `OldTypes::hide_in` (`ploke-db/src/code_uses.rs`) does that by taking the *stored* links away that a type may have led to, and putting a gap for each.
- Today every operator has a link, "one of these or nothing", so it is hidden. In the plan "nothing runs has no row". Then there is nothing to take away, and `sum` is complete. The same holds for drops, conversions and fields.
- When it can happen: while a package above waits (the page's way 1, "do not wait for it"), or when it can no longer be read.
- *Rule:* a body whose types are old is open **as a whole**, by one gap for the owner. Single links by name may stay as extra knowledge. Not a list of what to hide.

**2. The step does not hand on what the steps after it need. Kind 1 or 3. Read in the page and in `CodeTypes`.**
"What comes out" has the type of each expression, what the compiler puts before it, places written to, and the method of each call. Missing:

| Needed | By | Without it |
|---|---|---|
| All type arguments of each call, value and drop, also the inferred ones | Filling in parameters | Review of the call graph, 1 |
| From which type to which each conversion goes, with `T` to `dyn Tr` marked | Groups of `dyn` and `fn` | A member of a group is missing: wrong "clear" |
| Trait goals that were settled, and by what (a bound, an impl, the language) | "As the caller says" | A question of the caller cannot be stated |
| Every question asked, with its answer | Finding 3 | All packages above are read again |

rustc keeps the first three in `TypeckResults` or can make them again from it (`node_args`, `adjustments`). *Rule:* the step ends with the list of steps, made from final types in the same pass, and not with types that somebody walks again. The table with types is dropped with the trees today, so later is too late.

**3. An edit of one signature reads everything above. Kind 4. Measured by the page: 22 s for `ploke-core`, 15 packages.**
- `typed_with` has one fingerprint for a package. It is complete: `used_by` takes the packages below that are reached through others as well, and features, macros and files are compared beside it (`is_crate_current`). I looked for a way around it for stored types and found none.
- But every new private field and each new function changes it. For a loop that edits its own code this is the usual edit.
- Of the page's three ways, only the second removes the cause: **each body keeps its questions with a fingerprint of each answer.** rustc does it (dev guide, `incremental-compilation-in-detail`), and rust-analyzer builds on it.
- Three things the page does not say about it. "**There is none**" is an answer too (`design-package-records.md`, section 5, has it). The questions have to be compared **in the order in which they were asked**, since a later one may only make sense if the earlier ones still hold; rustc does so (dev guide, `incremental-compilation.md`). And they have to be written by the one function through which the solver looks things up, or one will be forgotten.
- *Cheap first step:* a fingerprint for each entry and a list of questions for each *package*, not for each body.

**4. "Not in it: bodies", and "ploke answers hidden there and never looks". Kind 1 for whoever builds from the page. Read in the code.**
`Package::seen_in_code` (`resolve/impls.rs`) already puts in what others see of a body: impls in code, the function behind `-> impl Trait` and `async`, each `const fn`, each macro. The comment there gives the reason. Section A of the page says the opposite.
- It matters twice. Box C5 plans to look behind `impl Trait` (`design-traits-across-packages.md`, section 8, step 6). And with this in the fingerprint, an edit inside of any `async fn` of a library is a signature edit: 22 s. Nobody has counted how often that is.
- *Rule:* the hidden type is an answer of its own, asked for by name, with its own fingerprint. rustc has it so (`type_of` of the opaque type).

**5. "A change in `B` cannot change the signatures of `C`." True for their text, not for what they mean. Kind 1 outside of this page.**
`fn slot() -> b::Slot` in `C` stays the same while the alias `Slot` changes. Here it does no harm, because `D` compares `B` as well. The same sentence stands in `design-package-records.md` as the reason for a key, and there it is a fault (its review, 1, has programs). *Rule:* keep the sentence out, or say "so whoever uses `C` compares all below".

**6. "Bodies only read, so nothing waits for anything else." Not for constants and hidden types. Kind 3 today.**
`[0u8; n()]` with a `const fn n` has the type `[u8; 3]`, and the 3 chose the impl that opened the door (`constval.rs`). ploke doubts there (`Doubt::Consts` in `solve.rs`), which is right. *Rule:* name it as the known limit, with a count.

**7. Smaller.**
- *Several targets: "both answers are kept".* The code has one owner for each target and refuses anything else. What is left open is the build, not the target (review of the call graph, 6).
- *Step 1: "for each `x.name()` the traits in scope".* A path `Lamp::name` needs them too; rustc notes them for both (`rustc_resolve/src/late.rs`, `record_traits_in_scope`). ploke's code uses the same scope for both. Only the text is short.
- *Step 7, the end.* `x as T` and what a closure captures are missing. rustc checks both after unknown numbers are settled (`rustc_hir_typeck/src/lib.rs`: fallback, casts, then `closure_analyze`). `design-unwritten-calls.md` has them, rows 6 and 7.
- *Withheld* needs to know **which** gap it comes from. Otherwise it cannot be taken back when the gap closes (inference review, 8).

**Sound, tried and not broken:** the example with `n` and `v`; the two faults as a judge without rustc; "no way from the interface to bodies"; patterns without `..`, so that a new field needs a decision (`seen_of` in `sign.rs` does it); a package that is gone counts as changed by itself.

## 3. Contradictions

| This page | Other place |
|---|---|
| "Ploke never looks" behind `impl Trait` | Its own code; `design-traits-across-packages.md`, steps 5 and 6 |
| "Where it stands: no unknowns yet", 4 faults | `design-inference.md`: unknowns are built |
| One line in `ploke-core`: 4.7 s in one section, 0.3 s in the other | 0.3 s is the package without its links. `design-from-target.md` quotes only the 0.3 s |
| The key is all packages below | `design-package-records.md`, 4: names of the packages directly below |
| Types are dropped after the run | `design-from-target.md`, 5: keep them by body |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Two kinds of types, and an error type | A third, *withheld* | Chosen | A missing type never becomes a wrong one | One rule more at each place that joins types | **Keep.** The best departure in the plan |
| `typeck` asks questions; each is noted, with red and green (`rustc_middle` query system) | Signatures of all packages first, then bodies; one fingerprint for each package | Happened | Simple; bodies in parallel | 22 s in place of the few bodies that asked | **Change** to questions |
| A crate has one hash for others; it now covers what is written for them (`crate_hash`, `rustc_middle/src/hir/map.rs`) | The same between packages | Chosen | Built and complete | As above | **Keep** as the outer check, which decides when nothing changed |
| `TypeckResults` keeps arguments and conversions by expression | Type and rule for each expression | Happened | Less memory | Finding 2 | **Change** |
| Hidden types and constants are asked for on demand, across bodies | Never asked | Chosen | No circles | Open calls, not counted | **Unclear.** Settled by the count of calls that wait for them |
| Reads a dependency's signatures from metadata, lazily | Graphs of all packages below in memory, or read again: 8 s for `ploke-tui` | Happened | No second form | 294 MB or 8 s | **Change**; the page says that it is decided (way 3) |
| Refuses code in which two types contradict | Withholds the whole body and counts it | Chosen: the code compiles, so ploke is wrong | A judge without rustc | None | **Keep** |

## 5. Sources
- *In full:* this page; dev guide `hir-typeck/summary`, `method-lookup`, `query`, both on incremental compilation; rust-analyzer, architecture; `design-unwritten-calls.md`, `design-traits-across-packages.md`, `design-package-records.md`; the reviews of inference, closures and both trait pages.
- *Only parts:* `rustc_hir_typeck/src/lib.rs` (`typeck_with_inspect`), `late.rs` (one place), `map.rs` (`crate_hash`), `item_tree.rs` (first 140 lines). `TypeckResults` I know by its use and did not read again. Most files in the page's table "How others do it" I did not open: the inference review covers them.
- *Only searched, not read:* `design-inference.md`.
- *Code of ploke, in full:* `typed.rs`, `sign.rs`, `store_member.rs`. *Parts:* `link.rs`, `code_uses.rs`, `store_crate.rs`, `in_code.rs`, `impls.rs`, `types.rs`, `names.rs`.

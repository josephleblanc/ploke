# Review of `design-closures.md` (boxes D11 to D15)

2026-12-31. "rustc ran it" means a program in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/closures-programs/`, run with rustc 1.101.0. Its name is in brackets. ploke was read (`wren/m-all`), not run.

## 1. In short
- **The base is sound.** A type of its own for each closure, unknown parts, parameters before the code, kind and captures last: all as in rustc. I found no fault in the 12 rows of section 3 except things left out.
- **Step 1 can start** once C3 has the way through the expected result (finding 5) and C5 is corrected (finding 6).
- **Before step 3:** a trait method used as a value is not one function (finding 1), and a closure that becomes a pointer needs a rule (finding 4).
- **Before step 4:** C7 may say "certain" too early (finding 2) and does not know the edition (finding 3).
- "Nothing outside names a closure" is true for types and false for what runs (finding 7).

## 2. Findings, worst first

**1. A trait method as a value is taken for one function (C8, and "What it says for calls").** Kind 1.
- *Case* [`default_trait`]: `trait Run { fn run(&self) { /* harmless */ } }`, `Shell` has its own `run`. `let f = Run::run; f(&Shell);` and `iter().for_each(Run::run)` both run the code of `Shell`.
- *What follows:* "The name leads to one item" is true: the declaration in the trait. By the page the call then leads "to that code and to nothing else", so to the harmless default. The page's own test, `it.map(String::from)`, is such a case: which `From<_>` it is depends on what `map` hands in. `Into::into`, `ToString::to_string`, `Default::default` are the same [`pathv`].
- *How sure:* rustc ran it. That ploke would go wrong is an argument from the text of C8.
- *Rule:* A function value is the item, all its type arguments (with `Self` and those of the trait), and its bounds as waiting questions. "Which code" is a second question, answered when the impl is chosen. Until then: all impls, or a gap. `design-calls-through-values.md` has this as `AnyImpl`; C8 has to say the same.

**2. C7 calls captures certain when they are not.** Kind 2, can become 1.
- *Case:* The type of `s` is known, and that it is not `Copy`. `|| s.go()` is `Fn` if `go` takes `&self` and only `FnOnce` if it takes `self` [`kind_method`, `kind_method2`]. The same for operators: `s == t` borrows, `s + "x"` moves, `v[0] = 2` changes [`ops`, `ops2`, `ops3`]. And for hidden steps: `b.push(1)` on a `RefMut` calls `deref_mut`, so the closure is `FnMut` [`ops4`].
- *What follows:* With the condition of the page ("is it `Copy`?", no unexpanded macro), a closure with an unknown method can be called `Fn`. Then an impl for `F: Fn()` is taken by mistake.
- *How sure:* rustc ran the programs. `expr_use_visitor.rs` (`walk_adjustment`, `walk_autoref`, patterns) reads the finished adjustments of each expression.
- *Rule:* Captures are certain only if **each step of each use of an outer name** is known: method, operator, automatic `&` and `Deref`, conversion, how a pattern binds. Also what rustc asks of the types on the way: packed, union, own `Drop`, number of variants. Before that there is a **lower bound**: one sure move means `FnOnce`, whatever else is unknown. "Not `Fn`" may be said from the bound, "is `Fn`" not.

**3. The edition is missing (C7, row 10, alternative 5).** Kind 2. Kind 1 as soon as drops read the exact list, as section 5 plans.
- *Case:* `struct Q { a: String, n: N }`, `N` is not `Clone`. `let c = move || q.a.len(); c.clone();` compiles in edition 2021 and is refused in 2018 [`edclone`]. The same for `Send` with an `Rc` in the other field [`send18`]. With a `Drop` in the other field, 2018 drops it with the closure, 2021 at the end of the function [`ed`]. `move || { let _ = g; }` takes `g` in 2018 and not in 2021 [`repr`].
- *What follows:* For packages of edition 2018 and older the list is too short: `Clone` and `Send` say "yes" where rustc says "no", and a drop is placed in the wrong function or missed. The page's "a larger capture is wrong" holds only from 2021.
- *How sure:* rustc ran it. `upvar.rs:2744`, `enable_precise_capture`, asks the edition of the **closure's own text**, since a macro of another edition can have written it.
- *Rule:* Before 2021 each outer name that is mentioned is taken whole. The edition belongs to the closure, as `MethodCall::edition` already does for calls. Test both editions.

**4. No rule for a closure that becomes a pointer.** Kind 3, in part 2.
- *Case* [`meet`, `clos_ptr`]: `if c { || 1u8 } else { || 2u8 }`, `[|| .., || ..]`, and a `match` with a closure and `S::run`. All compile, and all are `fn` pointers (8 bytes).
- *What follows:* Row 9 says this of functions only, C8 also. C1 says "never equal". So two closures that meet end as two types that cannot be converted, which by R13 withholds the whole body. And `f()` leads to one of several, not to "that code".
- *How sure:* rustc ran it; `coercion.rs`, `try_find_coercion_lub`.
- *Rule:* If two different types out of {closure, function} meet and nothing else is asked, the result is the pointer of their common signature. That is a *consequence*: such code compiles only if none captures anything. So it needs no list of captures, also with an unexpanded macro inside.

**5. C3 misses the way through the expected result.** Kind 3. It is also a wrong "open" in the page's own sense.
- *Case* [`boxlet`, `retcl`]: `let b: Box<dyn Fn(&S)> = Box::new(|x| x.run());` compiles, also as a field, in `vec![..]` and behind `-> Box<dyn Fn(&S)>`. `Box::new(|x| x.run()) as Box<dyn Fn(&S)>` does not (E0282) [`boxcast`].
- *What follows:* The place is the `T` of `Box::new`. No question of the `Fn` family waits for it, so C3 says *open*: "rustc does not know it either". But rustc does: the result that is asked gives a hint (row 8 of `design-inference.md`).
- *How sure:* rustc ran it.
- *Rule:* The place is the declared input **after** the hints of the expected result. *Open* only if both are read and both say nothing. *Withheld* if the expected result is withheld. Add the three programs.

**6. C5 and its example are wrong on the safe side.** Kind 3.
- "`F: Unread + Fn(u8)`: the kind is not certain, `Unread` could ask for more." There is nothing more than `Fn`: `found_kind` in `closure.rs` takes the strongest. So the kind is certain there. Only `FnMut` or `FnOnce` can be raised by something unread.
- "Open for good" gives away more than needed. The code of the closure still gives a bound (finding 2), and if the code needs `Fn` of it, it is `Fn`.
- *How sure:* read in the code. The rule that an asked kind is final (row 5) is right: rustc ran it [`fnbound`].

**7. "Nothing outside names a closure of another body" is false for what runs.** Kind 1 if it is built as written.
- *Case* [`maker`, `rel`]: `fn make() -> impl Fn() { || danger() }`, called as `make()()`. Or `-> impl Run` with `impl<F: Fn()> Run for F`: here nothing at the call shows that a closure is behind it.
- *What follows:* "From there only the written bounds are seen" is right for types. For calls the bound leads to the declaration or to the general impl, and not to the closure. The page about calls through values has `F`, `dyn` and pointers, and no word on `-> impl`.
- *How sure:* rustc ran the programs. The rest is an argument: neither page has a rule.
- *Rule:* For what runs, an `impl` type leads to the type behind it, asked from the body that makes it and replaced with that body. Until then it is a gap at the call, never "nothing" and never only the declaration.

**8. "All others by impls" (C6) gives a wrong "no" for traits that the language gives itself.** Kind 2.
- `AsyncFn(u8) -> u8` holds for the ordinary closure `|x| async move { x }` [`async_ord`]. There is no impl for it, so "by impls" says "no" and rules out an impl. The page mentions `AsyncFn` only for async closures.
- `Sized` always holds. An async block is never `Clone`, never `Copy` and **never `Unpin`** [`unpin`], also with no captures. C6 would answer `Unpin` from the captures: "yes".
- *How sure:* rustc ran it; `structural_traits.rs`.
- *Rule:* A closed list of the traits that rustc decides by itself, with the answer for closure, function and async block. What is not on it goes by impls. `AsyncFn*` stays open until it is built.

**9. The order of captures needs more than "inner closures first".** Kind 2 or 3.
- *Case* [`sibling`, `sibling2`, `deep`]: `let mut inc = || n += 1; let twice = || { inc(); inc() };`. `twice` is `FnMut` only because `inc` is. They are not nested.
- *Rule:* As `InferBorrowKindVisitor`: in the order of the text, inner before outer, and right after each closure its waiting calls `f()` are settled. Row 7 says "at the end", which hides this. How sure: rustc ran it, and read in the code.

**10. A question about a closure cannot always wait (C6).** Kind 3.
- *Case:* `let g = f.clone();` stands before the captures are known. rustc counts the undecided question as fitting and picks `F::clone` at once. If the closure is then not `Clone`, it is an error; it does not fall back to `&F` [`clone_nc`].
- *Rule:* In the search for a method, "waits for the kind or captures" counts as "fits". The code compiles, so it is a consequence. Otherwise these calls stay open although rustc knows them. How sure: rustc ran it; for ploke an argument.

**11. The steps lean on parts that are not built.** Kind 3, and it spoils the measurement after step 1.
- "The parts below it are built", and only D5, B2 and B4 are named. By section 7 of `design-inference.md`, R3 and R9 are not or only partly built. C3 ("also late", "asked again by the late round") needs R9. `|| panic!()` and `|| exit(1)` need R7.
- *Rule:* Name them at each step. Until R9 is there, a late parameter fills nothing, and the count after step 1 is too low for that reason.

**12. Memory and kept answers.** Kind 4, small.
- `is_same_everywhere` (`solve.rs:265`) lets a question about a closure into the answers shared by all bodies. No other body can ask it, so they are kept for nothing. Keep them with the body. The 2 MB leave out these answers, and types such as `Map<.., closure>`. How sure: read in the code; not measured.

**Simpler:** Drops need not wait for C7. `bodies/dropped.rs` already takes whole names, and that only adds drops, in every edition. Then the exact list serves `Clone`, `Copy`, `Send` and the kind only, and a mistake in it cannot hide a drop.

## 3. Contradictions
| One place | Other place |
|---|---|
| Section 5: drops read the exact list of places | Alternative 5 of the same page, and `design-runs-of-types.md:112`: whole names are fine for drops. Choose the second |
| "`f()` leads to that code and to nothing else" | `design-calls-through-values.md:67`: `.map(T::name)` is `AnyImpl`; line 90: closures without captures are members of pointer groups |
| "The parts below it are built" | `design-inference.md`, section 7 (finding 11) |
| `design-inference.md`, section 5, step 4: 12,319 calls | 22,234 here. Probably another basis (records of all packages); one line should say so |
| Reference, function item types: `Fn` only for the ABI "Rust" | rustc gives `Fn` also to `extern "C" fn` [`ext`]. Row 9 follows rustc: right, but say that the Reference differs |

## 4. Departures from rustc
| What rustc does | What ploke does | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Captures by the edition of the closure (`upvar.rs`, `enable_precise_capture`) | Always as in 2021 | happened | none | finding 3 | **change** |
| Function value: item, arguments, bounds that wait (`fn_ctxt/_impl.rs`, `callee.rs`) | "Leads to one item" | happened | none | finding 1 | **change** |
| Closures that meet become a pointer (`coercion.rs`, `try_find_coercion_lub`) | No rule | happened | none | finding 4 | **change** |
| Captures from finished adjustments (`expr_use_visitor.rs`) | From types and "is it `Copy`?" | happened | none | finding 2 | **change** |
| Kind of siblings in the order of the text (`upvar.rs`, `InferBorrowKindVisitor`) | "Inner first" | happened | none | finding 9 | **change** |
| The type behind `impl` is revealed when code is made | Bounds only | chosen, for types | bodies stay apart | finding 7 | **change** for calls, keep for types |
| `AsyncFn*` built in for closures, functions and async closures (`structural_traits.rs`) | Not mentioned for ordinary closures; async closures open | half | little code; 27 async closures | finding 8 | keep open, **change** "by impls" |
| Unknown is an error | Unknown is *withheld*, with its cause, and can be filled late | chosen | honest gaps | a second state in each rule | keep |
| `Send` of async blocks from what is alive at each `.await` | Open | chosen | no data flow needed | few: 274 blocks | keep |
| With `dyn Handler` (`Handler: Fn`), the kind is not taken from the trait above, only the signature (`closure.rs`, `deduce_closure_signature`) | C5 takes it | happened | none | none found: such a closure has to be `Fn` anyway [`dynh`] | keep, say it |
| The body of an `async fn` gets its declared result, an async block nothing [`asyncfnret`, `asyncfnret2`] | Row 12 speaks of blocks only | happened | – | C9 must not be used for `async fn` | keep, say it |

## 5. Sources
- **In full:** `design-closures.md`, `design-inference.md`, `design-calls-through-values.md`, `design-runs-of-types.md`, `design-unwritten-calls.md`. Dev guide: closure, coroutine-closures, coercions. Reference: closure expressions, closure types, function item types, function pointer types, type coercions, the section on async blocks. RFC 2229, 2394, 3668. `rustc_hir_typeck/src/closure.rs`.
- **Only these parts:** `upvar.rs` (not the smallest set of captures and the edition lint, about lines 800 to 1660 and 2420 to 2560); `callee.rs` (60 to 420, `DeferredCallResolution`); `coercion.rs` (240 to 420, 900 to 1535); `expr_use_visitor.rs` (330 to 1260); `fn_ctxt/checks.rs` (180 to 560); `lib.rs` (100 to 330); `candidate_assembly.rs` (closures, function pointers); `structural_traits.rs` (60 to 560). rust-analyzer: `infer/closure.rs` (40 to 420), `closure/analysis.rs` (to 620). ploke: parts of `infer.rs`, `types.rs`, `dropped.rs`, `table.rs`, `solve.rs`, `code.rs`. Other design pages: text search only.
- **Could not get it:** the definition of `is_fn_trait_compatible` for an ABI (`rustc_abi` was not found in the local copy). Only "C" was tried.
- **Not checked:** the numbers of section 1, the 25 programs of the page, and a macro of another edition that writes a closure (read in the code only).

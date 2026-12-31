# Review: design-calls-through-values.md

2026-12-31. Programs: `reviews/work-values/prog/` (`ext.rs` is the outside package, `main.rs` has P0 to P8). rustc 1.101.0 compiled and ran them; each prints `DOOR`. What ploke would say is read from the page and from `wren/m-all`, not run.

## In short

- The form is sound: one group for each erased type, two links, facts stored with the body. The two lists are the textbook's CHA and a coarse RTA.
- **The argument in "Who answers for it" is no proof.** It has a third way (P0), it forgets that protected code may have gaps (P1), and it does not hold for one function alone.
- **The optimisation in it changes no correct verdict.** If all editable pieces must be clear, "both links always" refuses the same children, except for bad makers in outside code that nobody reaches. So default to the link, and shorten only the message.
- **Rule 5 is false in `std` itself.** `{}` and `{:?}` change the type of the pointer by `transmute`. The page's own main example ends in a group without members.
- Before step 2: repair findings 1 to 6. The page says that the conversions are recognised already; those to `fn` pointers and from `dyn` to `dyn` are not.

## Findings

### Wrong "clear"

**1. Pointers change their type in trusted packages, and the group is then empty.** (rustc's MIR shows it)
`argument_new!` in `core/src/fmt/rt.rs` makes `fn(&T, &mut Formatter) -> Result` from `T::fmt`, then `transmute`s it to `unsafe fn(NonNull<()>, &mut Formatter) -> Result`. MIR of `fmt.rs`: `ReifyFnPointer`, next line `Transmute`. The call uses the second type. No conversion to that type exists anywhere, so both lists are empty and "complete": clear. P4 does the same in a small package.
- The maker is still charged. What is lost is every caller link: protected code hands out `format_args!("{}", Bad)` or a value like P4's `Arg`, and an editable function runs it unseen.
- `design-outside-independent.md` (section 4, "What the check does", point 4) has the rule that is missing here: a pointer turned into a number, `*mut ()` or another signature belongs to all signatures. It has a program for it, `ext_pointer_changes_its_type`. This page dropped both without a word.
- **Rule:** a cast or `transmute` with a pointer to code or a `dyn` on either side is a conversion like others: source group joins target group. If one side is not such a type, it joins all groups that something is made into from such a side. **A group that is called and has no member is "can't tell", never clear.**

**2. The argument has a third way: code that runs before `main`, or that nobody names.** (rustc ran it: P0)
A static in an outside package with `link_section = ".init_array"` stores `&FileSink` as `&dyn Sink`. No editable and no protected code ran, and no thread was started. The maker is *known*, so the page's exception "maker not known" does not apply. `log_reg()` in editable code is clear and opens the door.
- No package of ploke's `Cargo.lock` is `ctor`, `inventory` or `linkme` today. `std` uses the section itself. `design-outside-independent.md`, point 7, lists these starts; this page does not.
- P8 (a static made while compiling) is safe only if "run by" also means "named by".

**3. Gaps in protected code are silent, and the caller rule depends on them.** (rustc ran P1; the consequence is an argument)
"By outside code that protected code runs" needs all that protected code reaches. But a gap there "refuses nothing" (`design-clear.md`, section 4). P1: protected `init()` has a macro call that ploke cannot expand, which runs `ext::boot()`, which stores a bad sink. The maker is known, and nobody knows that protected code runs it. No caller link, no charge, clear.

**Rule for 2 and 3, one line:** *keep the caller link for every member, unless it is shown that an editable piece reaches the member as its maker.* Then every doubt falls on the safe side.
- Compare the verdicts. A bad member with an editable maker refuses the child either way. One without has the link either way. So "both always" and the page's rule differ only for a known maker in outside code that is reached from neither side: dead code (the gain), or 2 and 3 (the holes).
- The reason given, that one bad `Debug` "would stop every function of ploke that prints anything", is about the message. That child is refused anyhow. `design-gate.md` 4.8 already says each cause once, "with the number of functions above it".
- How many bad makers sit in dead outside code should be counted before more is built for them.

**4. Rule 6: a parameter can change without an assignment.** (rustc ran it: P3)
`fn run_it(mut f: fn()) { protected::swap(&mut f); f() }`, called with a harmless function. "Never assigns it" holds, so the answer is "as the caller says": clear. The door came from protected code, and rule 6 took the group away. The same with `mem::replace` and with a closure that captures `f` by `&mut`.
- **Rule:** the parameter has to be used only by value or by `&`, and its type may have no `&mut`, `Cell` or `Mutex` around the erased type. An immutable binding of type `fn(..)` or `&dyn T` fulfils this. Everything else asks the group.

**5. Groups that contain a type parameter.** (rustc ran it: P5)
`struct Hook<T> { run: fn(T) }`, and `go` calls `(self.run)(t)`. The call asks group `fn(T)`; the closure joined `fn(u8)`. By equality the group is empty. `Joins.what` may be a parameter; `group` in `Joins` and `Through` needs the same, and the page says nothing of it. The same for `dyn Handler<T>` and `dyn Iterator<Item = X::Out>`. rustc never sees this, since it asks after filling in (`TransformTy::fold_ty` is a `bug!` for a `Param`).
- **Rule:** each caller fills in the group as well. If a caller is not known, the group is all that *unify* with it. Associated types are solved first, or it is a gap.

**6. The first list is not complete as defined.** (rustc ran `impls.rs`, P6)
"Each type with an `impl` of the trait" leaves out all types whose impl nobody writes. An `async` block behind `dyn Future` has no `impl` in any text. Tuples, arrays and `fn` pointers get `Debug` from `std` for all types at once. The page excuses only `dyn Any`, `dyn Send` and `dyn Fn`. `Future` is not mentioned, although `Pin<Box<dyn Future>>` is what `async-trait` makes (in the lock file), and `ploke-rag` writes it by hand.
- For pointers the list "needs signatures only". Not so: a closure's parameters come from inference (Reference: `let add = |x, y| x + y;` becomes a `fn(i32, i32) -> i32`). And a function used as a value in an unread body is on no list.
- **Rule:** the list has written impls, plus the solver's built-in ones (closures, function items, `async` blocks, tuples and so on). An unknown signature fits by number of arguments. That is the textbook's "coarse but sound" set (SPA, 10.3).

**7. The list of "groups in groups" is a list, and it is short.** (rustc ran it: P7)
The page has `dyn T + Send` in `dyn T`. The Reference also allows *adding*: with `trait Sub: Super + Send`, `dyn Sub` becomes `dyn Sub + Send` and `dyn Super + Send`. By the page's relation no member of `dyn Sub` gets there. **Rule:** no such list. `dyn` to `dyn` is a `Joins` with a `dyn` as `what`, wherever it is written. As a first list, use the solver's rule for `Unsize`.

**8. Hand-over is only defined for outside code.** (rustc ran it: P2)
Editable code calls the protected entry point `apply(ext::Opener)`, with `fn apply<T: Run>(t: T) { t.run() }`. `Opener::run` is outside and opens a door. G4 asks at "a call of outside code"; the walk stops at entry points (`design-clear.md`); `design-gate.md` 4.4, promise 5, allows it because "that code is editable and was judged itself". Here it is not. No `dyn` is needed.
- **Rule:** the walk stops at the *body* of an entry point, not at what the caller hands in. All bounds of each call that is not into editable code are solved, and the impls count for the caller. `design-parameters-by-caller.md` has the form (questions of the own parameters).

**9. "One pass over the facts and one over groups in groups" is too little.** (rustc ran `wrap.rs`)
A default method `fn wrap(&self) -> Box<dyn Out> { mk::<Self>() }`: `W<A>` joins `dyn Out` only because `A` joined `dyn Go`. Groups fill parameters, and filled parameters make members. `design-runs-independent.md` says it: "it is one loop that only adds". SPA 11.5 gives the reason. With a fixed number of passes a member is missing. The loop needs the limit for growing types that `design-parameters-by-caller.md` has.

### Wrong or misleading elsewhere

**10. "Clear" stops being a statement about the function.** In section 1, `step` writes a file. By section 4 it is clear, if `install` is editable. That is right for the child and wrong for `step`. `design-clear.md` defines clear as "none leads to a door". So the answer may be used only together with "all editable pieces are clear", never for one function, for search, or for a list of exceptions. If one piece may ever stay "can't tell", all callers of what it makes need the link. The page should state this as the first assumption.

**11. The hand-out line opens the widest groups.** (argument, kind 3, then 1)
A line covers a piece *and a group*, so also every later value of it. `tokio` puts poll, drop and four more behind one `unsafe fn(NonNull<Header>)`. One protected task that uses a door links every editable function that drops a `JoinHandle` to it, and a line for it then frees all of them for all tasks. `design-runs-independent.md` concludes for just this case: "There the rule about fields is needed". Rule 5 here says that the field "plays no role". A protected `Box::pin(async { .. })` does the same to `dyn Future<Output = ()>`.
- **Rule:** the line names the erased *member* (function, closure, type), not the group. Count such members before the format is fixed; the page says itself that nobody did.

**12. What is said to be there is not.** (read in the code) "The conversions are already recognised in `infer.rs` (`unsize`, `unsize_struct`, `convert_pointer`)". `convert_pointer` is the pointer inside a `Pin`. A function or closure to `fn` ends in `Same::No` and is withheld ("a conversion that is not read yet"). `unsize` returns `None` for `dyn` to `dyn`. It is honest today, but step 3 and "Time: the conversions are found already" are not small. `unsize` also says yes to `dyn` without asking whether the type has the trait.

**13. Two judges cannot see finding 1.** "Each `PointerCoercion` has a `Joins`" does not list `Transmute`. And a build with control flow integrity compiles *other code*: `rt.rs` has a second version under `cfg(sanitize = "cfi")`, made because the group rule fails there. Add to the MIR judge: each `Transmute` from or to a type with code in it.

### Tried, and the argument holds

Values that come back out of outside code; threads (each closure is made by somebody); statics filled by protected code first; `Drop` of a protected value (if box F7 finds the drop); a generic maker, called by name; an editable maker that is "can't tell" (it is refused itself); two groups for one value, both made by conversions; `dyn Any` (only the type that went in). A pointer to a generic function holds only if G1 has its type arguments, which the page says are missing.

**What a repaired argument assumes:** (a) every editable piece is clear, without exception; (b) no conversion is missing, also in `std`, packages and made code; (c) a value keeps its group, or the change is a fact; (d) "reaches" uses both links and goes round until nothing is added; (e) each start is known, or its makers count as unknown. Then it is a proof, by induction over the time at which values are erased. "Take the first moment" alone is not enough: the way from the editable piece to the maker can itself go through a `dyn`, and one has to change to the maker of *that* value, which is earlier.

## Contradictions

| Here | There |
|---|---|
| Rule 5: only `unsafe` changes a type, "trusted in packages" | `design-outside-independent.md`, point 4: a changed pointer fits all signatures |
| Rule 5: the field plays no role | `design-runs-independent.md`: for `tokio` "the rule about fields is needed" |
| "There is no third way" | `design-outside-independent.md`, point 7: starts besides `main` |
| Section 9: one pass | `design-runs-independent.md`: one loop |
| Protected code may hand out with a line | `design-gate.md` 4.4, promise 1: a result has "no closure and no `dyn` that can use a door" |
| Step 2: `step` is refused, `File::record` named | Step 7 and section 4: `step` is clear, `install` is refused |
| Rule 1: before erasing "each caller fills in one closure or function. This is exact" | Section 1: `sort_by_key(by)` fills `F` with a `fn` pointer, which is a group |

## Departures from rustc

| rustc | ploke | Chosen? | Gain / cost | Verdict |
|---|---|---|---|---|
| Collector: a call by pointer or table adds nothing (`visit_fn_use`, `visit_instance_use`) | It leads to a group | Chosen | Needed: rustc never asks this question. Cost: the groups | **keep** |
| Collector: the function with the cast uses all methods and the drop | The same, for functions and closures already where they are written | Chosen | Needs no types. Refuses a `map(go)` that nobody runs | **keep** |
| – (nothing to compare) | Caller link only for some makers | Chosen | Shorter messages; findings 2 and 3 | **change**: link by default |
| Asks after all types are filled in (`monomorphize`) | Asks with parameters open | Chosen | No copy for each type. Groups with parameters are forgotten | **keep**, with finding 5 |
| `coerce_unsized`: goes ahead for `Box<$0>` to `Box<dyn T>` if `$0` is `Sized`, and settles the type later (`late.rs`) | Page: rustc "gives up if the type is not known yet"; ploke waits, then a gap | Happened | Open more often than needed | **change**: record it, fill in later |
| `vtable_entries`, built-in impls by the solver | First list from written impls | Happened | Simple; finding 6 | **change** |
| CFI group (`transform_instance`): trait that *defines* the method; no `Send`/`Sync`; one group for all drops; `repr(transparent)` unwrapped; `unsafe` and ABI not in it | "This is the group that section 4 uses": keeps auto traits, `unsafe` and ABI, drops for each `dyn` | Happened, called "as rustc" | Finer. Right only if every conversion between groups is known | **keep** the finer one, **change** the claim |
| CFI needed other code in `std` for `fmt` | Not mentioned | Happened | Finding 1 | **change** |
| `mentioned_items`: drops beside conversions, for each generic body | `Fact` has `Through` with a drop as item, and no rule where drops stand | Happened | Left to box F7 | **unclear**: say where drops come from |
| `collect_roots`: statics and exported functions are roots | Starts besides `main` are not named | Happened | Finding 2 | **change** |
| Everything reached from roots only | All makers in the build | Chosen | Dead code must be clear, no order. Larger groups | **keep** |

## Sources

- In full: the page; `design-clear.md`, `design-gate.md`, `design-parameters-by-caller.md`, `measure-own-steps.md`, `review-call-graph.md`. Reference: type coercions, trait objects, function items, function pointers, closure types. Dev guide: `backend/monomorph.md`, `traits/unsize.md`. rustc: `mentioned_items.rs`, `cfi/.../transform.rs`.
- Nearly in full: `collector.rs`; the designs for outside code and for code that runs unseen (some lines cut); the list of gaps (long cells cut).
- SPA: chapter 10 in full; chapter 11 without parts of 11.2 to 11.4. As text taken out of the PDF, so formulas are partly damaged.
- Only parts: `coercion.rs` (`coerce` to `coerce_to_raw_ptr`, the least upper bound; not the messages; `convert` of closures read without what it calls), CFI `encode.rs` (pointers, `dyn`), Unstable Book on CFI (to figure 12), dev guide on MIR (not read), `rt.rs` and `lifecycle.rs` of `std`, rust-analyzer `is_dyn_method` and `outgoing_calls` (not the interpreter), `design-bodies-independent.md`, `design-from-theory.md`, `infer.rs` and `walk.rs` of ploke.
- Rceus: only answers of a tool about the page. The numbers of the page (30 min, 301 GB, 16 s) agree with it.
- Bacon and Sweeney: the paper's PDF could not be decoded. Read instead: the chapter on the same algorithm in Bacon's thesis (UCB/CSD-98-1017), 4.3 and the start of 4.4. It says that both analyses "rely on the type-safety of the programs", and that RTA then finds "no possible call targets" though one runs. That is finding 1.

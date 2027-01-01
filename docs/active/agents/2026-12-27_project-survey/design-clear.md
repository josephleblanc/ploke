# What "clear" means, and why `unsafe` is refused

2026-12-31. Covers **I4** (refuse `unsafe` outside of the protected places) and **I6** (nearly every function can be judged).
**Built:** a measuring tool with the three answers (`cargo xtask check-reach`). It blocks nothing. **Not built:** the refusal of `unsafe`; several facts that "clear" needs (table in section 4).
Since 2027-01-01 the rule of section 4 for protected code that is no entry point is built too: a certain step to it from outside is `forbidden`, and the way is named ([design-check-reach](design-check-reach.md)).
The other half, who asks, about which files, and what happens after a "no", is in [design-gate.md](design-gate.md).

Words: a **door** is a function on the forbidden list. A **piece** is anything with code that can run: function, method, closure, const, static. A **protected place** is code that may use doors, and an **entry point** is a function there that others may call. **Editable** is all other code of ours. **Outside** code is that of packages and of the standard library.

## 1. The question

```rust
fn tidy(names: &[String], hook: usize) -> usize {
    let run: fn() = unsafe { std::mem::transmute(hook) };  // a function made of a number
    run();
    names.iter().map(|name| name.len()).sum()
}
```

Every call in the last line can be followed. No list of calls says what `run()` does, because `hook` is a number. If a tool says "clear" here, the door is open. Without `unsafe` rustc refuses to build this function.

Both boxes are one question: **what has to be true before we may say that a function cannot reach a door?** A wrong "can't tell" costs one harmless edit. A wrong "clear" costs the whole protection. And it will be found: a loop that keeps the children that pass searches for wrong "clears", without anybody meaning to.

## 2. How Rust defines it

- **`unsafe`:** the Reference lists [where the word can stand](https://doc.rust-lang.org/reference/unsafe-keyword.html): blocks, functions, traits, impls, `extern` blocks, statics, attributes such as `#[unsafe(no_mangle)]`. After [undefined behavior](https://doc.rust-lang.org/reference/behavior-considered-undefined.html) nothing holds that the text says, so also no list of calls.
- **"What can this reach"** is not defined by Rust. rustc has it as code only: [the collector](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_monomorphize/collector/index.html), which finds everything that has to be compiled.
- **A lint that cannot be switched off:** [`forbid`](https://doc.rust-lang.org/reference/attributes/diagnostics.html) "also forbids changing the lint level afterwards".

## 3. How rustc, rust-analyzer and others do it

**`unsafe` in rustc, two parts:**
- *Is it needed here?* `check_unsafety` in `rustc_mir_build/src/check_unsafety.rs`. Each body is judged alone, from the signatures of what it calls. rust-analyzer does the same in `hir-ide/src/diagnostics/unsafe_check.rs`.
- *Is it there at all?* The lint `unsafe_code`: `UnsafeCode` in `rustc_lint/src/builtin.rs` reports blocks, `unsafe fn`, `unsafe trait`, `unsafe impl`, `unsafe extern`, `global_asm!` and `allow_internal_unsafe`. Attributes come from `check_attribute_safety` in `rustc_attr_parsing/src/safety.rs`: each one that rustc counts as unsafe.
- **The lint has a gap that matters to us.** It is not declared with `report_in_external_macro`, and `rustc_middle/src/lint.rs` then stays silent about code that a macro *of another package* wrote. If such a macro is `($e:expr) => { unsafe { $e } }`, our file holds an unsafe operation, no word `unsafe`, and `forbid(unsafe_code)` says nothing. (Read in the source, not tried.)

**Reach in rustc:** `collect_items_rec` in `rustc_monomorphize/src/collector.rs` starts at the roots and follows every *use*. A function that is taken as a value counts as used, and so do all methods of a type that becomes `dyn`. It works after all types are known, so it has no "can't tell".

**Others:**
- [Cargo Scan](https://arxiv.org/html/2602.06466) marks each effect as safe, unsafe or "caller-checked". The last kind moves up to the callers.
- [Capslock](https://github.com/google/capslock/blob/main/docs/caveats.md) (Go) reports unsafe pointers and reflection as powers of their own: where it cannot follow, it says so.
- [Cackle](https://github.com/cackle-rs/cackle) lists which package may use `unsafe`, and says that one should assume that it can be got around.
- [Joe-E](https://en.wikipedia.org/wiki/Joe-E) (Java) and [Wyvern](https://drops.dagstuhl.de/entities/document/10.4230/LIPIcs.ECOOP.2017.20) go the other way: a power is a value that somebody must hand to you. Then types answer and no call graph is needed. Section 6 says why this is not enough here.

## 4. The rule for ploke

### Four answers at each place, three for each piece

Each place in the code that can run something has one of four answers ([design-from-target](/docs/active/agents/2026-12-27_project-survey/design-from-target.md), section 4): *this one*; *one of these* (a closed list); *as the caller says*; *not known*, with the cause. For an editable piece `f`, walk over all it can run. Stop at entry points, and look at all of a closed list.

| Answer | Exactly when |
|---|---|
| **forbidden** | One chain of *this one* steps leads from `f` to a door, or to protected code that is no entry point |
| **clear** | Every place on every way has a complete answer, **and** none leads to a door, to protected code that is no entry point, or to code with `unsafe` in our own editable text |
| **can't tell** | Everything else. It carries every cause: the place, the missing fact, and what could be there if that is known |

- **"Clear" is never the rest.** It needs a proof for each place. A piece that was not read, or that nobody asked about, is "can't tell".
- A closed list with a door in it is "can't tell", with the door named. It is refused all the same; only the message differs.
- **As the caller says** (`fn show<T: Shape>(x: T)`) is a complete answer and no gap. `f` gets the line "clear if `T::area` is". Each caller fills in its type and gets the verdict. If nobody in the build calls it, it stays a question and blocks nothing, since nothing of it is compiled.
- **Protected code** has other words: *allowed*, with the kinds of doors it reaches. What cannot be told there refuses nothing, and the owner sees it (the owner, 2026-12-30).

### What a child needs

**Every editable piece in the build is clear.** Not only those that `main` reaches. By the graph alone, `main` would be enough. But then one forgotten edge would hide a whole piece from the check, and now that piece is judged by itself. Dead code has to be clear too. That is cheap.

So "nearly every" is a target for the tool and not a rule for a child. With some 40,000 pieces, 99% leaves 400, and a single one refuses the child. What is left at the end has two ways out: it is rewritten so that it can be followed, or it moves behind an entry point. There is no third way, such as "known and accepted": a list of accepted gaps is where a child would hide.

### What has to be true for "clear"

Each line is a promise to the next one. A line that does not hold makes wrong "clears", unless the code carries a mark there.

| # | Promise | Box | If it is false |
|---|---|---|---|
| 1 | The code that was read is the code that is built: files, features, target, versions | I5 | Another program was judged |
| 2 | Every item exists, or a mark stands where one may be missing: macros, derives, items in functions | A5 to A8 | A nearer `run` hides the one that was found |
| 3 | Every written call has all its targets | E3, C3, C5 | A call leads to the wrong function |
| 4 | Every call that nobody writes is there: drops, `*x`, `+`, `?`, `for`, `.await` | F7 | A `Drop` opens the door in silence |
| 5 | What a value holds is a closed list: `dyn`, function pointer, closure, and what outside code calls back | G2 to G4 | `sort()` runs our `cmp`, and nobody says so |
| 6 | The same for outside code, down to C functions and instructions | H1 to H4 | A harmless package function starts a process |
| 7 | The list of doors is whole at the bottom | I2, H3 | A door that nobody knows |
| 8 | Memory is as Rust says: no `unsafe` in editable code | **I4** | All lines above |
| 9 | What a program has once is judged once: panic hook, allocator, logger, statics with code in them | R10, R15 in the [list of gaps](/docs/active/agents/2026-12-30_protection-gaps.md) | It runs inside of protected code |
| 10 | Protected code keeps what its entry points promise | I3 | An entry point hands the door on |

**Trusted, by name:** rustc and LLVM; `unsafe` in outside packages of a pinned version, and C code; the kernel. One known fault belongs here: safe Rust can break memory through [rust#25860](https://github.com/rust-lang/rust/issues/25860), open since 2015. No check of `unsafe` sees that.

### `unsafe`: what is refused

In editable code, after macros are expanded:

1. **All that rustc's lint `unsafe_code` reports**, with its list of attributes, since rustc keeps that list: `no_mangle`, `export_name`, `link_section` and those that come later.
2. **An `extern` block without the word.** Editions before 2024 allow it, and the lint reports only `unsafe extern`.
3. **`#![feature(..)]`, `allow_internal_unsafe` and `#[global_allocator]`.** The first two switch rules off. The last is safe to write and puts code under every allocation, also those in protected code.
4. **`unsafe` written by an outside macro**, if a token of the *caller* stands inside of it. That closes the gap of section 3. An `unsafe` that holds only the macro's own tokens is outside code and is judged as such. If ploke did not expand the macro, line 2 of the table already says "can't tell".

**`unsafe` is refused, not followed.** It is not a gap that better analysis closes. The answer comes from the tree of the file alone and needs no types, so it is the first answer that an agent gets.

**Tests are editable code too.** By a text search, outside of `ploke-eval` ploke has `unsafe` only in tests (`set_var`) and in one example. They are in no build of today's loop. As soon as the loop runs tests, they have to go.

### What "clear" does not say

It does not say that the function ends, that it needs little memory, that it does not panic or that its result is right. It does not say that the text it hands to an entry point is harmless. So an entry point treats everything that it is given as hostile. Time and memory are Q1 to Q5 in the list of gaps.

## 5. Form

- `Reason` in `xtask/src/reach/facts.rs` stays the list of causes. `Unsafe` leaves it and becomes a refusal of its own, since "can't tell" invites the agent to explain itself.
- `Step.is_sure: bool` becomes the four answers: `One`, `OneOf(list)`, `Caller(parameter, item)`, `Open(cause, limit)`. Today a closed list and a guess look the same.
- **Order:** the `unsafe` rule runs after names, on expanded code. The rest runs after calls, as the last step. Nothing before the last step knows the list of doors: a stored "harmless" would be wrong on the day the list changes.
- **After an edit:** the steps of the edited bodies are made again. The walk over all pieces runs from the start each time, over groups of functions that call each other ([design-check-reach](/docs/active/agents/2026-12-27_project-survey/design-check-reach.md) says why not from each function on its own).

## 6. Alternatives

| Way | For it | Why it loses |
|---|---|---|
| **Judge each function by its own steps only.** All are checked, so the first wrong step is enough. rustc checks `unsafe` this way | Short messages, one bad function does not spoil 200 callers | Correct only if every step is known, so it needs the same facts. [Measured](/docs/active/agents/2026-12-27_project-survey/measure-own-steps.md): 7% fine without types; and where the maker of a closure or value is charged in place of the one who runs it, eight small programs open a door. **Kept for the message:** the refusal names the piece that takes the first wrong step |
| **Powers as values** (Joe-E, Wyvern): `fs::write` needs a token that only protected code can make | A question about types only | `std` and the 493 packages do not ask for tokens, so somebody has to show that nobody calls them directly. That is this check. Good for the *inside* of entry points, later |
| **`forbid(unsafe_code)` and nothing more** | One line, checked by rustc | It speaks while compiling, which is too late. It has the gap of section 3. A package with one protected `unsafe` cannot have it. **Kept as the second judge** in packages without a protected place |
| **Compare with the parent:** refuse only what got worse | Could run today, with 10.2% judged | An old gap is a hidden way. A child edits what stands *behind* it, no function gets a new cause, and the door is open |
| **Let a proof come with the `unsafe`** | The end state for the protected places (U1) | Needs Verus and people. Not for code that an agent rewrites all the time |

## 7. What it must never do

- Say "clear" about something that it did not read, or in place of an error. A crash of the check is a refusal.
- Count a gap as closed because the name looks harmless. A name is a limit at best, and the report says how much is clear only by one.
- Have a list of exceptions ("this function is fine"). An exception is a new entry point, with a reason, or it does not exist.
- Trust what the child says about itself: a comment, an attribute, a record.

**Stays open:** which `dyn` or function pointer runs. rustc cannot say it either. The list of all that it can be is a complete answer and settles most of them.

## 8. Steps

| # | Step | Test that fails first |
|---|---|---|
| 1 | Refuse `unsafe` on expanded code, rules 1 to 4 | One small program for each form in the Reference, one for each attribute that rustc counts as unsafe, `extern` in edition 2021, and an outside macro that wraps its argument. Each has to be refused; the same words in a string or comment must not |
| 2 | Judge for step 1 | rustc with `-F unsafe_code` on the same programs and on all packages of ploke. We report everything that it reports. The only things that we report in addition are rules 2 to 4 |
| 3 | The four answers in `Step` | A program with `T: Shape`: called with a harmless type it is clear, with a bad one forbidden, and the function itself is neither |
| 4 | A child is clear only if all pieces are | A program whose bad function nobody calls is refused |
| 5 | The ten lines as a list that the tool prints: each line with the count of pieces that rest on it | Take one promise away in a test (one package not read): no piece above it is clear |

**Judges for "clear", all there:** the small programs that try to fool the check (`tests/rustc_reach`, rustc ran them); rustc's MIR for each clear function, where each step has to lead to something clear; the machine code (`--binary`). At the last count (1 January, `ploke-tui`) no clear function reached a door there, of 2,055 that could be compared. 6 of these only make a `dyn`: what they reach stands in tables that they fill, and nothing calls it there. 29 clear closures are listed apart and not judged: ploke does not know which number rustc gives them, and another closure of the same function, or the code of the `async fn` around them, is on the list and not clear either. If all closures of such a function are clear and one is on the list, that is a hole and an error. The programs come first after each merge that makes something new clear. The judge of the machine code has a judge too: `check-reach --binary --programs` follows the same 633 programs, and is an error if a door is missed. Run it after a change of that walk, of `cut.txt`, and for each new program. From 31 December to 1 January it failed and nobody read it: 13 doors, of which one was a hole (an allocator of a package was taken for that of `std`). The small programs are built with the release in `rust-toolchain.toml`; before, it was the default one of the computer if Cargo did not start the check. `--binary <package>` knows nothing of protected code: only the programs judge that rule.

## 9. Cost

- The `unsafe` rule: one look at trees that are in memory anyway. A guess: well below a second for ploke.
- Four answers in place of a bool: some bytes for each step. A guess: a few MB.
- The walk is one pass over the groups. Its time is in the report of `check-reach`; I did not measure it again.
- **The real cost is code that is refused though it is harmless.** Today that is nearly all: 10.2% can be judged. An earlier estimate for the end, before outside code is well known, was 62 to 73% clear, with 15 to 20% that really reach the list. So a part of ploke has to be rewritten to be followed, or moved. How much is known only after lines 3 to 6 are built.

## 10. To decide by the owner

1. **May an editable function stay "can't tell" at the end?** This page says no: it is rewritten or moved behind an entry point. The other choice is a list of accepted gaps that you keep. That is less work and a place to hide.
2. **Tests with `unsafe` in editable code** (`set_var` in tests of `ploke-tui`): rewrite them before the loop runs tests, or keep tests out of the loop? This page assumes the first.

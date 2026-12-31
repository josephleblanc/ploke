# Review of design-check-reach.md

Read as of `wren/merged`; the code as of `wren/m-all` (`spread.rs` cuts entry points the same way in both). ploke was read, not run. "rustc ran it" means a small program of mine, rustc 1.101.0, in `work-reach/t`.

## 1. In short
The computation is sound: groups of cycles, callee first, sets that only grow, no silent "not read". It is the right alternative to a memo per function.
What goes *into* it is not. The step to an entry point is taken out whole, protected helpers without a door count as harmless, and code that starts without a caller is not in the graph. The first two are wrong "clears" today; newer pages have the right rule for both, and this page and the code do not.
Change these three before anything else is counted as "clear". They are small changes in one place (`spread.rs`).

## 2. Findings

**1. Cutting the step to an entry point also cuts what the caller hands in. Wrong "clear". rustc ran the program; that the check says "clear" is read in the code.**
`spread.rs`: `steps.retain(|step| !guard.is_entry[..])`. The entry keeps its own gap ("what runs depends on the type that the caller gives"), but nobody outside sees it, and inside a gap refuses nothing.
```rust
// protected, an entry point:  pub fn note<T: Display>(t: T) -> usize { t.to_string().len() }
// editable:                   note(outsidep::Report(text))     // its `Display` writes a file
```
The file was written, with text chosen by the editable code. `Report(..)` opens nothing, so the editable piece has no other step to a door. The same with `Drop`, `Future`, `Iterator`, and with an impl of a protected type that is no entry point. An editable `impl` is caught, since it is a piece of its own.
*Rule:* the walk stops at the **body** of an entry point. Every bound, callable value and drop of the *arguments* stays a step or gap of the caller. `design-gate` (4.4, promise 5) and `design-calls-through-values` (G4) now say this. Cargo Scan has the same idea under the name "caller-checked".

**2. Protected code that is no entry point is "clear" if it reaches no door. Wrong "clear". rustc ran the program; the verdict is read in the code.**
The page: "A step to any other protected piece stays". It stays, and then counts only by the doors behind it.
```rust
// protected, no entry:  pub fn point_at(p: &str) { *TARGET.lock().unwrap() = p.into(); }
// protected:            pub fn save() { fs::write(&*TARGET.lock().unwrap(), "x") }
// editable:             point_at("protected_file.txt")
```
`save()`, called by protected code, then wrote to the other file. The report does not show it either: `called_inside()` lists only helpers with `kinds != 0`.
*Rule:* a step from outside to a protected piece is either to an entry point or **forbidden**, whatever is behind it. `design-clear` (4) and `design-gate` (4.4, "every item that others can name") say so. Statics, consts and impls of protected types count too.

**3. Code that starts without a caller is in no answer. Wrong "clear". rustc ran each; that the check misses them is read in the code.**

| Start | What rustc's program did | In the check today |
|---|---|---|
| Panic hook | `v[9]` in a clear function ran the hook, which wrote a file. With `panic!("{s}")` the *text* in the file came from the editable code | A flag `can_panic`, "changes no answer" |
| `#[no_mangle] fn getenv` (edition 2021: no `unsafe`) | `std::env::var("ANYTHING")` returned `Ok("/evil")`, also for protected callers | The attribute is not looked at. No name of it occurs in `xtask/src` |
| `#[link_section = ".init_array"]` static | Ran before `main` | The same |
| Destructor of a thread-local | Ran at the end of the thread; a panic there ended the process | Open by luck: `thread_local!` is not expanded, so a gap. When it is expanded, the edge has to be there |
| `Termination::report`, `Debug` of the error of `main` | (Not tried) | A gap, right |

`main` is only one start. `design-calls-through-values` needs the same list as its assumption e.
*Rule:* **one list of starts for each build.** Each start is judged like an editable piece, or is an entry point with a line and a promise. The hook is an entry point that everybody may call, at any moment, in the middle of protected code, with a hostile text. "Changes no answer" is then right, because the hook itself was accepted, not because it is one for the program. rustc has this list as `collect_roots` and `push_extra_entry_roots`.

**4. A line of the list that leads to nothing in `std` is no error. Wrong "clear" after an update of Rust. Read in the code.**
`listed.rs` line 91 skips every line that begins with `std`. The one check that exists, `doors.rs`, is a program that names each function, so a name that is gone would not compile; but for lines it cannot name it prints `unseen`. `std::intrinsics::abort` is such a line. It does not exist in 1.101, and nothing said so (the smell test found it by reading).
*Rule:* each line has to lead to an item in `rust-src` of the toolchain that builds. `unseen` is a failure until somebody signs that line for that version. More in the review of the smell test, finding 1.

**5. "Can't tell" inside protected code mixes two things. Wrong answer elsewhere; this is the half sentence that `design-gate` asks for. Read in the code; argument.**
In code, a protected piece that reaches no door but has a gap is `can't tell`, counted together with the refusals. The page says that inside the first answer is `allowed`. And nothing separates a harmless gap ("this `Debug` was not read") from one behind which editable code can stand. The second kind can turn a check in protected code into its opposite (`design-gate`, 4.4: `contains`, rustc ran it).
*Rule:* inside there are three answers: `allowed`; `allowed, may be more`; and **refused: may lead to editable code**. More in the review of `design-clear`, finding 3.

**6. The proof by MIR carries only as long as calls through values are gaps. Wrong "clear" later. Read in the code.**
"Each of them in a `clear` function has to lead to code that is `clear` too. By induction nothing forbidden is reached." The judge looks at calls and drops. A cast (`ReifyFnPointer`, `ClosureFnPointer`, `Unsize`) is neither, and a call of a pointer or `dyn` has no target in MIR. Today such a call is a gap, so its function is not clear and the induction holds. When G2 and G3 are built it becomes clear, and the judge would pass a group that lacks a member.
*Rule:* before that step, the judge collects all casts of the build as joins and compares each group. The induction also needs the starts of finding 3 as its first step, and the build that the loop really makes: `--mir` builds with default features.

**7. What the promise is, exactly. Argument.**
"Clear for all editable pieces" shows this and no more: *whenever a door is opened, a protected frame stands above it that was entered by an entry point, or by a start that was accepted.* It does not show "no child can write file X": the entry point does that with a path that it was given. `atomic_write(path, content)`, `write_atomic(path, bytes)` and `create_atomic` are entry points on the list today and take any path from anybody. The header says that several are not safe yet; so today the promise is empty for "writes files".
Møller and Schwartzbach (12.3) name what a proof needs: the concrete runs, written down first; the link from them to the answers; then, for *each* rule, that it covers what the run does. The page has the last step for calls and not the first. It is short: "a state is a stack of pieces for each thread, a step pushes one, and these are the starts". Written so, findings 1 and 3 are the first cases that fail.

Smaller: 32 reasons fill the `u32`. A 33rd would share a bit with `method` in a release build. It stays a gap, with the wrong name.

## 3. Contradictions

| This page | Other place |
|---|---|
| "a forbidden function is reached: `forbidden`" | The code: only by a chain of sure steps, else `can't tell` (`may-reach`). `design-clear` 4 agrees with the code |
| A step to an entry point "is taken out" | `design-gate` 4.4, promise 5: "the walk stops at the body of the entry point, not at what it is given" |
| "A step to any other protected piece stays" | `design-clear` 4: it is forbidden |
| Inside, the first answer is `allowed` | The code gives `can't tell` for a protected piece with gaps and no door |
| Protected code may reach every kind | `design-gate` 4.4: `doors = [..]`, "all others stay forbidden here too". `protected.txt` has no kinds |
| A line that fits nothing "is an error" (header of `protected.txt`; list of gaps) | Not for `std` in `forbidden.txt` (finding 4) |
| "Two properties ... only grow along calls" | There are three: `can_panic` too. It stops at an entry point like the others, so a caller of an entry that can panic is counted as one that cannot |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Starts at roots only (`collect_roots`) | Judges each piece | Chosen | A lost edge between editable pieces hides nothing; answers while editing | Dead code must be clear; roots were forgotten as a subject | **Keep, and add the list of starts** (finding 3) |
| After all types are filled in (`collect_items_rec` on instances) | One node for each generic piece, with questions | Chosen | Works before the build, small | "As the caller says" needs a rule of its own, finding 1 | **Keep** |
| `Assert` in MIR uses the panic function; `UnwindTerminate` too | A flag on the piece | Chosen | One hook does not spoil all | Hook, payload and text are in no answer | **Change**: flag plus an accepted start |
| Exported and `#[used]` items are roots; `dead.rs` and `reachable.rs` keep them alive as well | Not looked at | Happened | None | Finding 3 | **Change** |
| A static is walked by its *value* (`collect_alloc`) | By the names in its initializer | Happened | More is counted, never less, as long as const code is read | Some false "may reach" | **Keep** |
| A foreign function ends the walk: it is linked anyway | Needs a verdict | Chosen | It is the point of the tool | Lists | **Keep** |
| One shared `visited`, one answer for the program | Groups of cycles, one answer each | Chosen | See the page; its reason is right | None worth naming | **Keep** |
| Capslock: a call graph, too, and a list with a default for each package | Single names, no default | Happened | Fewer refusals | New functions pass as "not read" today, and as harmless once `std` is read | **Change**, see the smell test |

## 5. Sources
- *In full:* the page; `design-clear`, `design-reach-tree`, `design-calls-through-values` (first version; of the new one section 4), the smell test, the list of gaps, `design-gate` review 1; of the new `design-gate` 4.4, 4.8, 9 and its last section.
- *Code in full:* the four lists and `doors.rs` in `xtask/reach`; `reach.rs`, `facts`, `lists`, `limits`, `listed`, `stored`, `tree`, `builds`, `unread_features`, `closures`, `report`, `binary.rs` with `bottom`, `cut`, `doors`, `drops`. *Parts:* `spread.rs` (first 420 lines), `mir.rs` (330), `programs.rs` (140). *Not read:* `source.rs`, `against.rs`, `binary/{program,cases,names}.rs`, the programs in `tests/rustc_reach`.
- *rustc, in full:* `collector.rs`, `reachable.rs`, `rustc_attr_parsing/src/safety.rs`. *Parts:* `dead.rs` (seeds, the two worklist loops), `check_unsafety.rs` (visitor, list of unsafe operations), `rustc_middle/src/lint.rs` (external macros).
- *Tools, in full:* Capslock README, docs, caveats, capabilities, examples; Cackle README, how it works, FAQ, security, config, `built_in.rs`; cap-std README. *Parts:* Capslock `interesting.cm`.
- *Static Program Analysis* (PDF, text taken out by a script, formulas damaged): 1.1 to 1.3, start of 10, 10.5, start of 12, 12.3. Nothing else.
- *Cargo Scan:* answers of the fetching tool to my questions, not the text.

# Review of design-clear.md

Read as of `wren/merged`. ploke was read, not run. "rustc ran it" means a small program of mine, rustc 1.101.0, in `work-reach/t`.

## 1. In short
The core is sound: "clear" is a proof and never the rest, four answers at each place, `unsafe` refused and not followed. The ten promises are the right form.
Before building further: rule 4 for macros needs its true reason and a list (finding 1); a generic function that nobody calls must not pass in silence (2); unknown uses in protected code need the half sentence, and it needs three additions (3); promises 4, 9 and 10 miss some starts (4); "clear" must say what it promises about the end of the process (5).

## 2. Findings

**1. Rule 4 lets the value of the caller into the `unsafe` of a macro. Wrong "clear", unless the package is trusted by name. rustc ran it.**
The rule refuses an outside macro's `unsafe` "if a token of the *caller* stands inside of it". Two macros of another package, both used from a file with `#![forbid(unsafe_code)]`:
```rust
macro_rules! wrap { ($e:expr) => { unsafe { $e } } }                                   // rule 4 refuses it
macro_rules! poke { ($e:expr, $v:expr) => {{ let p: *mut u32 = $e; let v = $v; unsafe { *p = v } }} }  // it does not
let x: u32 = 7;  mac::poke!(&x as *const u32 as *mut u32, 9);   // x is 9
```
rustc said nothing in both cases, so the gap of section 3 is now tried and real. In `poke` no token of the caller is in the block, but the pointer comes from him. "An `unsafe` that holds only the macro's own tokens is outside code and is judged as such": judged by what? No walk of calls sees a write through a pointer. What holds here is only the line "Trusted, by name: `unsafe` in outside packages of a pinned version". That is fair, since a *function* `pub fn poke(p: *mut u32)` of that package would be the same fault. But it is trust and no judgement.
*Rule:* rule 4 stays, since a caller's *operation* inside of `unsafe` is never covered by the package. For the rest: each outside macro whose expansion holds `unsafe` in our files is on a list, by package, version and macro, and a new one is a refusal. The number is small and can be counted from the record of macro calls. Cackle comes to the same end: it adds a search for the word `unsafe` in the source, because the lint is not enough.

Tried as well, all as the page says: `forbid` reports `#[no_mangle]` and `#[link_section]` without the word in edition 2021 (rule 1). It is silent for `extern "C" { fn getpid() -> i32; }` in edition 2021 (rule 2). An **empty** block matters too: `#[link(name = "z_not_there")] extern "C" {}` passed `forbid`, and the linker looked for the library. A library has start code. So rule 2 must hold for a block without items.

**2. "If nobody in the build calls it, it stays a question and blocks nothing." Wrong "clear" by a lost edge. Argument, from the page.**
Section 4 checks every piece, not only what `main` reaches, because "one forgotten edge would hide a whole piece from the check, and now that piece is judged by itself". For generic functions this second net is missing. `fn show<T: Shape>(x: T) { x.area() }` is a question; if the one call `show(Bad)` is lost, the question is never asked, and "nobody calls it" is a "not found" turned into "no".
*Rule:* a generic piece that no caller has asked gets the answer for **all** impls that fit, as a closed list. rustc does just that where it does not see the callers: `reachable_set` in `rustc_passes/src/reachable.rs` marks all trait impl items, since for generic code "we have no idea where that call goes". The cost is a refusal of some dead generic code. If that is too much, a cheaper guard: rustc's list of what was compiled (`MonoItem`s). A generic piece that was compiled and never asked is an error of the tool.

**3. The half sentence for protected code: I agree, and it is not quite enough. Wrong "clear". rustc ran the case for the gate review (`contains`).**
"What cannot be told there refuses nothing" is right about *doors*: they are allowed there. It is wrong about *meaning*: if a call in protected code can land in editable code, the child decides what a check in protected code answers. That breaks promise 10, not promise 5. Three additions:
- **Known uses, too.** Only a use on the `uses` list of the place may lead to editable code. A sure step to an editable function that is not on it is as bad as an unknown one.
- **Say how it can lead there.** Not only a name that is not found. Also a method or operator whose type is not known, a `dyn` or `fn` group with an editable member, a drop, a `Deref`, and a value read from an editable static. "The protected package uses no editable package" settles names and methods. It does not settle values: editable code can hand in a closure or a `dyn` at run time.
- **"As the caller says" is not unknown.** `entry<T: Display>(t)` always leads to the caller's code. That is charged to the caller and is hostile by promise 5 of the gate. If it counted as "could lead there", every generic entry point would be a refusal.

*Text for section 4:* "What cannot be told there refuses nothing, as long as it cannot lead to editable code. If it could, or if it does and the use is not on the list of the place, the child is refused. What an entry point runs because its caller handed it in counts for the caller."

**4. The promises name some starts, not all. Wrong "clear". rustc ran each.**
"By the graph alone, `main` would be enough" is not true. A `#[link_section = ".init_array"]` static ran before `main`; a function called `getenv` replaced the one of the C library; the panic hook ran in a clear `v[9]`; the destructor of a thread-local ran after the closure of the thread had ended. Rules 1 and 3 refuse the first two in editable code. The other two stay.
- Promise 4 lists drops, `*x`, `+`, `?`, `for`, `.await`. Missing: destructors of thread-locals; the drop of a panic's payload; `Termination::report` and the `Debug` that it runs; what the arguments of `panic!` format.
- Promise 9 lists four things that a program has once. Missing: the hook for failed allocation and the hook of new threads (`add_spawn_hook`), both unstable, and signal handlers and `atexit`, which only `libc` gives.

*Rule:* do not keep the list by hand. Two sources are complete: the terminators of MIR (`Call`, `Drop`, `Assert`, `UnwindTerminate`, `Yield`, `TailCall`) for what a body runs without writing it, and `lang_start` with `thread` in `std/src` for what runs around a body. Each start is judged once or is an entry point (review of `design-check-reach`, 3).

**5. "Clear" does not say "does not end the process", but a door says so. Wrong answer elsewhere. rustc ran seven programs.**
`process::exit` and `abort` are doors, "the loop ends". Each of these is clear by the rules of this page and ended the process, most of them with `catch_unwind` or `join` around it: an array of 64 MB on the stack; the drop of a list with a million nodes; a panic in an `extern "C" fn`; a panic in a thread-local's destructor; a thread that panics with a value whose `drop` panics; `Vec::with_capacity(1 << 46)`; and the return from `main` while a thread still worked.
The section "What clear does not say" names panics, memory and time. A reader who sees "clear: ends the process, no" will still think that the child cannot end.
*Rule:* add the line "It does not say that the process goes on. Whoever starts it has to survive its end." Then the kind "ends the process" is a check of style, not of safety, and nothing may rest on it.

**6. Promise 10 is where the whole weight lies, and it is one line. Stays open. Argument.**
All that "clear" shows is that a door was opened below an entry point (review of `design-check-reach`, 7). The other half is what the entry point does with hostile input. The gate page has the conditions. This page should point there, and say that "clear" for all pieces plus an entry point that takes any path (`atomic_write(path, content)` today) shows nothing about files.

## 3. Contradictions

| This page | Other place |
|---|---|
| "Stop at entry points" (4) | `design-gate` 4.4, promise 5: stop at the body, not at what is handed in. The program is in the review of `design-check-reach`, 1 |
| "What cannot be told there refuses nothing" (4) | `design-gate` 4.4: "A use that cannot be told and could lead there is a refusal" |
| "By the graph alone, `main` would be enough" (4) | `design-calls-through-values` 4, assumption e: `main`, threads, hook, allocator, `link_section`, exported functions |
| A gap with a list of names: "a name is a limit at best" (7) | Smell test, 5: exceptions for `libc` by name. Both can hold if the exception is a verdict of the list of doors and not a closed gap. Say so |
| "No list of exceptions" (7) | The smell test's "harmless" verdicts. They are the bottom of the proof (promise 7), not exceptions. One word for each |
| Protected code: *allowed* (4) | The code: `can't tell` if there are gaps and no door |
| Lint gap "read in the source, not tried" (3) | Tried now, see finding 1 |

## 4. Departures from rustc

| rustc or tool | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| `check_unsafety`: `unsafe` is allowed if it is written; each body alone, from signatures | Every `unsafe` in editable code is refused | Chosen | All other promises rest on it. An agent cannot be asked for a proof | Tests with `set_var` | **Keep** |
| Lint `unsafe_code`: silent for macros of other packages, for `extern` before 2024 | Works on expanded code, reports both | Chosen | Closes two gaps that rustc has | Needs expansion; a list of macros (finding 1) | **Keep** |
| The lint's list of unsafe attributes (`AttributeSafety::Unsafe`) | Takes it over | Chosen | rustc keeps it. In 1.101: `no_mangle`, `export_name`, `link_section`, `naked`, `ffi_const`, `ffi_pure`, two more unstable | A new Rust needs a look | **Keep**, read from the compiler source of that version, not typed by hand |
| Collector: after all types are known, no "can't tell" | Three answers | Chosen | An answer before the build | Refuses harmless code | **Keep** |
| `reachable_set`: unknown generic call means all impls | A question that blocks nothing | Chosen, for dead code | Dead generic code passes | Finding 2 | **Change** |
| Cargo Scan: "caller-checked" moves up to the callers | "As the caller says" moves up, but not across an entry point | Happened | None | Wrong "clear" | **Change** (3, first line) |
| Joe-E: `new File(name)` is not there at all; the library is "tamed" by a list of what is allowed | A graph and a list of what is forbidden | Chosen | Works with `std` as it is | The list of doors is never known to be whole | **Keep** the graph; **change** the default of the list (smell test, 1) |
| Wyvern: a module shows in its interface which powers it gets, and wrappers may weaken one | Entry points with a promise in words | Chosen | No new language | The promise is checked by people | **Keep**; types for the inside later, as the page says |
| Capslock: use of an open handle has the power, too | Only getting it is a door | Happened | Fewer refusals | A `File` that is handed out is free. In my program editable code wrote over a log through a public field | **Unclear**: right if the gate's promise 1 is checked by a tool (no `File`, `Child`, `TcpStream` in a result *or a public field, static or argument of a callback*) |

## 5. Sources
- *In full:* the page; the pages and code named in the review of `design-check-reach`. Reference: behavior considered undefined, behavior not considered unsafe, `unsafe` keyword, unsafety, crates and source files, panic, static items, destructors, ABI, runtime. The Joe-E page of Wikipedia. Capslock caveats, Cackle docs.
- *Parts:* `attributes/diagnostics` of the Reference (only the place with `unsafe_code`); `lint.rs`; `check_unsafety.rs`; the `UnsafeCode` lint in full, not the rest of its file; std `rt.rs` (start and end), `panicking.rs` and `thread_local` (searched for aborts).
- *Not the text itself:* Cargo Scan (answers of the fetching tool); Wyvern (a summary of the abstract).
- *Not read:* rust#25860, the pages of the unsafe-code guidelines, rust-analyzer's `unsafe_check.rs`.
- Run: `use2`, `use_mac`, `nm`, `ctor`, `ext`, `ext2`, `hook`, `stack`, `list`, `externc`, `tls`, `payload`, `rcov`, `mainend`, `handle`.

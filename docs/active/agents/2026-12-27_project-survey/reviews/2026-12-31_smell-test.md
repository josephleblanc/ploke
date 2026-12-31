# Review of 2026-12-31_smell-test.md

ploke was read, not run. "rustc ran it" means a small program of mine, rustc 1.101.0, x86-64 Linux, in `work-reach/t`.

## 1. In short
The verdicts are good work: tried where they can be tried, with a reason each, and honest about what was not read. I looked through the public functions of `fs`, `env`, `process`, `thread`, `net`, `os/unix`, `os/fd`, `os/linux`, `io/stdio` and `alloc` in the source and found **no further stable door in `std`** beyond the page's own "Add" list.
The *form* of the list is wrong for its purpose. It names what is bad, so everything new is harmless by silence. Turn it round before `std` is read (finding 1). Then state for each kind what the list can promise (2), and say who watches open handles (3).
The "Add" list should go in now. Until then `std::fs::set_times_nofollow` is an open door.

## 2. Findings

**1. A list of bad names is open for each new version. Wrong "clear". Read in the code and in `std`; two cases have happened.**
`set_times` and `set_times_nofollow` became stable together in 1.99. One is on the list, the other is not, and the page shows that it makes `cargo` run an old program. `std::intrinsics::abort` is on the list and does not exist any more. Today a new function is "not read", so "can't tell". **As soon as bodies of `std` are read (H1 to H4), only the bottom can catch it, and the bottom does not decide it:** `open64`, `write`, `fcntl`, `ioctl` and `syscall` are "depends". Their verdict holds "with constant values in `std`", which is a statement about the callers in *this* version.
*Rule, in three parts:*
1. **At the top, a default for each module, as in Capslock and Cackle.** `std::fs`, `process`, `net`, `os`, `thread`, `alloc`, `env`, `panic` and `arch` are doors; what is harmless is named. For the free functions of `std::fs` that is 8 names (`read`, `read_to_string`, `metadata`, `symlink_metadata`, `read_link`, `canonicalize`, `read_dir`, `exists`) in place of 15 doors. Cackle's built-in list has whole modules with exceptions, Capslock a default for each package. Joe-E does the same under the name "taming".
2. **At the bottom, three answers and a caller.** A C name, intrinsic or system call that is on no line is "can't tell", never harmless. A "depends" name has the list of `std` functions that may use it with fixed values. Any other caller, in a new `std` or in a package, is "can't tell".
3. **Signed for one version.** The list carries the Rust version. With another toolchain the check refuses until the difference of public functions and of bottom names was looked at. That difference can be printed by a tool, and it is short: a text search of `since` in the same modules finds 6 stable marks for 1.94 to 1.101.

This also needs the third column to be *read* by the check. Today "harmless" stands only in `proposed-harmless.txt` and in the `.tsv`, which no code reads.

**2. The kinds do not promise the same. Wrong answer elsewhere. rustc ran seven programs for one of them.**
"Door: only protected code may reach it" is one sentence for five different claims:

| Kind | Can the list promise it for clear code? |
|---|---|
| Starts a program; network | **Yes**, once `HOME` is set for each child (case 6: else looking up the home folder can ask a server and load a library) |
| Writes or deletes files | **Yes**, but for handles that are already open (finding 3), and for the log behind stdout |
| Starts threads | **Yes** for new threads. No for the work that a running pool gets |
| Changes folder, environment, hook, logger | **Yes**, if all setters are named. Those of packages are only known by looking (`log`, `tracing`) |
| **Ends the process** | **No.** A big array on the stack; the drop of a long list; a panic in an `extern "C" fn`, in a thread-local's destructor, or in the drop of a panic's value; one large `Vec`; the return from `main` while a thread works. All safe, all with no line, all ended it |

The page sees this for memory only (case 1). So `exit` and `abort` are doors "because the loop ends", while every program can do it another way.
*Rule:* write the promise beside each kind in `forbidden.txt`. Keep `exit` and `abort` (they cost nothing), with the note "style, not protection". The protection is that the parent survives the end of the child at any moment. Capslock marks `os.Exit` as safe; Cackle has "terminate" as a kind of its own.

**3. "Harmless, since only a door gives it" is true only if no door is handed out. Wrong "clear". rustc ran it.**
19 C functions and `write` rest on this. The door is `File::create`; `write_all`, `seek`, `set_len`, `write_at` on an open file are named nowhere or only in part. In my program protected code kept `pub struct Log(pub File)`. Editable code got a `&Log`, went back to the start and wrote over the first line. No line of the list was met.
*Rule:* the reason in the `.tsv` becomes a condition that somebody checks: no entry point gives out `File`, `OwnedFd`, `Child`, `ChildStdin`, `TcpStream`, `JoinHandle`, `Command` or a type that contains one: not as a result, a public field, a static, or an argument of a callback. `design-gate` 4.4, promise 1, has the first half ("gives no door back", and statics count as items). Public fields and arguments of callbacks are missing there. Second net, cheap: put `<File as Write>::write`, `FileExt::write_at`, `<ChildStdin as Write>`, `<TcpStream as Write>` on the list. In editable code they have no use without a door. Capslock counts the use of an open handle for this reason.
I looked for a second way to a writable stdout: opening `/proc/self/fd/1` with `File::open` gives a file that cannot be written, but **can be locked** (rustc ran both). So the page's two lines, `try_clone_to_owned` and `lock`, are both needed, and together close its case 2 (3) in `std`.

**4. What protected code does later with what clear code left. Stays open. rustc ran the first one.**
The table "Harmless alone, not together" has five cases. All are of one form: *clear code changes something shared, and protected code trips over it.* More of that form:
- A callback that panics while protected code holds its lock: every later `lock().unwrap()` in protected code panics. The page has the case with a thread, this one needs none.
- Text on stdout that protected code reads later as a result. In `ploke-eval` the output goes to a log, and messages take files of their own, so I saw no case today.
- Secrets: `getenv` is called harmless since "keys can leave only through the network". They can also go into a file by an entry point, or into the log, and leave with a `git push` by protected code. `File::open("/proc/self/environ")` reads them too.

*Rule:* do not collect cases. Say it as a rule for protected code: it recovers from a poisoned lock, it holds no lock while it runs code of others, it reads nothing back that others could print, and keys are not in the environment of a child.

**5. Limits instead of lines: right, and nobody owns them. Stays open.**
Cases 1, 2, 5 and 6 all end with "the core sets a limit". Some verdicts turn into "harmless" only with it: `futex`, `clock_nanosleep` and `malloc` with a limit, `getpwuid_r` with `HOME` set. If the check is switched on before that, they are wrong. *Rule:* a verdict with a condition names the condition by a key (`needs: time-limit`), and the check prints which conditions are not met yet.

**6. Taking `transmute` off is right only with the whole `unsafe` rule. Agreed, with one addition.**
The page says "only together with U1". Rule 4 of `design-clear` lets macros of packages write `unsafe` in our files (review there, 1). So `transmute` goes off when that list of macros exists, too.

## 3. Contradictions

| The page | Other place |
|---|---|
| "The default is no" | The list has no default. What is not named is not a door |
| `File::lock` is a door | The note at the top of `forbidden.txt` says that it needs none. The page is right: a lock holds up others |
| `getenv`: "keys can leave only through the network" | `protected.txt` has `git` and writers of files as entry points |
| `libc` is a door, `libc::getrandom` harmless by name | `design-clear` 7: "a name is a limit at best". Both hold if the exception is a verdict about a bottom function, and only for calls with values that are harmless for *any* argument. The page's own exception ("except those marked value") is that rule. Keep it |
| "A new package is a question of B4", so `axum::serve` goes | `design-gate` lets an approved package in. Then its doors have to be found again. Fine if the bottom catches them, so only after H1 to H4 |
| `rayon::join` harmless once the pool is an entry point | The closure that it gets runs on another thread. Its maker is charged, so this holds, but only with the maker's link of `design-calls-through-values` |

## 4. Departures from rustc and the tools

| They | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Capslock: a default for each package, functions as exceptions, `UNSPECIFIED` to clear one | Names of functions and types | Happened | Few harmless calls refused | New ones pass in silence | **Change** (finding 1) |
| Cackle: whole modules (`std::fs`, `std::env`, `std::net`, `std::process`) with exceptions | The same as above | Happened | | | **Change** |
| cap-std: opening needs a folder handle, so `/proc/self/mem` cannot be reached by a path | `File::open` with any path "depends" | Chosen, for now | No rewrite of 573 places | Endless files, pipes, keys | **Change**, as the page's case 3 proposes: one protected function for reading |
| Miri: a name without a shim is an error; some shims work only when `std` calls them | An unnamed C function is not on a list; "constant in `std`" is a remark | Happened | | Finding 1 | **Change**: Miri has both rules that are needed here |
| rustc has no such list; its nearest is `unsafe`, set by hand for each function | Verdicts by hand, with reason and "tried / source" | Chosen | Can be checked by others | 511 names to look after | **Keep** |
| Capslock: `os.Exit` is safe | A door | Chosen | Clearer code | Looks like a promise | **Keep**, with the note of finding 2 |

## 5. Sources
- *In full:* the page; `forbidden.txt`, `proposed-harmless.txt`, `protected.txt`, `cut.txt`, `doors.rs`; the list of gaps. Capslock and Cackle as in the review of `design-check-reach`; the README of cap-std. Reference: runtime, ABI, panic, destructors.
- *Parts:* the `.tsv` (its head and about 15 rows, not all 530); Capslock `interesting.cm` (`os`, `runtime`, and what is "unanalyzed").
- *`std` 1.101:* the *list* of public functions of the modules named in section 1, not all bodies; `rt.rs` from the start to `lang_start`; every place that aborts, by search; every read of an environment variable, by search. Windows and other systems were left out.
- *Miri:* `src/shims/unix/foreign_items.rs`, names and comments as the fetching tool gave them, not the text. The files for Linux only were not read.
- Run: `stack`, `list`, `externc`, `tls`, `payload`, `rcov`, `mainend`, `handle`, `poison`, `stdoutfd`, `fds`.

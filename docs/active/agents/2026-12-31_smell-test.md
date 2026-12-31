# Smell test: which low-level functions may ordinary code reach?

2026-12-31. A proposal: nothing in `forbidden.txt` or in the check was changed. Rust 1.101.0, x86-64 Linux. "The list" is `xtask/reach/forbidden.txt` on `wren/m-all`. All names, one line each: [2026-12-31_smell-test.tsv](2026-12-31_smell-test.tsv).

**The test (the owner):** could this stop the loop? The default is no.

**Decided by the owner on 2026-12-31:** it stays a list of what is forbidden. The [review](2026-12-27_project-survey/reviews/2026-12-31_smell-test.md), finding 1, proposed the opposite (each module forbidden, what is harmless named); that is not done. A new function can only come with a new Rust, so the version is pinned in `rust-toolchain.toml`, and what changes in a new one is gone through by hand before the pin moves. A process for that comes later.

- **Door:** only protected code may reach it.
- **Depends:** on a value, on how often it is called, or on who holds something.
- **Harmless:** no way found, and a reason why there is none.

## 1. The answer

1. Of the 183 C functions, 79 are harmless, 71 are doors, and 33 depend on something; of the 278 intrinsics, 185 are harmless, 13 are doors, and 80 depend, 75 of these on `unsafe` code being right.
2. The list misses functions that every program can call today: `fs::set_times_nofollow` makes `cargo` run an old program, `File::lock` makes `cargo build` wait, and `alloc::handle_alloc_error` ends the process.
3. A list of functions is not enough, because the simplest ways to stop the loop use things that all code needs: one request for too much memory, printing without end, waiting for a lock.
4. These need three limits that belong to the core: an allocator with a limit, a limit of size for output, and a time limit for every child.
5. `std::arch`, `std::mem::transmute` and `rayon::join` refuse harmless code and can go under conditions given below, and `libc` is right as a default but needs exceptions by name, since locks of `parking_lot` and random numbers go through it.

## 2. The groups

"Tried" means a small program of mine did it. "Source" means I read the code of `std` that calls it.

### C functions (183: the 182 names that `std` needs, and `isatty`)

| Verdict | Names | Which | Reason | From |
|---|---|---|---|---|
| Harmless | 18 | time, numbers and names of the process, environment, random numbers, error texts, `isatty` | They tell something. `HashMap::new` makes one `getrandom` call of 16 bytes per thread and nothing else | Tried, source |
| Harmless | 11 | `free`, `memcpy` and the like, `mmap64`, `munmap`, `mprotect` | Memory of the caller. The maps are made only for a spare stack and for backtraces | Source |
| Harmless | 23 | thread locals, stack of a thread, backtrace, `dlsym` | `std` passes fixed values only. `dlsym` asks for one name | Source |
| Harmless | 8 | `stat`, `readlink`, `realpath` and the like | Look at names, change nothing | Source |
| Harmless | 19 | `close`, `ioctl`, `poll`, `fsync`, waiting for a child or a thread, asking a socket, and others | Need something that only a door gives, or have fixed values | Source |
| Depends | 4 | `malloc`, `calloc`, `realloc`, `posix_memalign` | Amount. Case 1 | Tried |
| Depends | 10 | `write`, `lseek`, `dup`, `fcntl`, `sendfile` and the like | Which file is open. Case 2 | Tried; the last three source |
| Depends | 10 | `open`, `read`, `opendir`, `pipe2` and the like | Path, and how many stay open. Case 3 | Tried; folders source |
| Depends | 5 | a panic | In the main thread it ends the program. A second panic in a `Drop` aborts it | Tried |
| Depends | 4 | `getpwuid_r`, `clock_nanosleep`, `socketpair`, `syscall` | `HOME`; the time; how many; the number | Tried, source |
| Door | 23 | change files, names, rights, dates, locks, stdin and stdout | Overwrite, remove or block what protected code uses | Tried: lock, date, length. Rest source |
| Door | 3 | `chdir`, `setenv`, `unsetenv` | Protected code then works in another folder or starts another program | Source |
| Door | 25 | start or signal programs, users and groups, signal handlers | Something runs that ploke cannot check, or the parent ends | Source |
| Door | 6 | `exit`, `_exit`, `abort`, start of a thread | The loop ends; threads without end | Tried: `abort`. Rest source |
| Door | 14 | network | Can send keys out. Does not stop the loop, except by waiting | Source, documentation |

### The rest

| Kind | Harmless | Depends | Door | Remark |
|---|---|---|---|---|
| Arithmetic of the C library | 51 | | | By name, not read |
| System calls by number (11 different ones) | 4 | 5 | 2 | Doors: `pidfd_send_signal`, `renameat2`. `futex` waits: case 5 |
| Names for `dlsym` | 1 | | | `__pthread_get_minstack` |
| Intrinsics (278 different names; one is counted twice in the 279) | 185 | 80 | 13 | 75 of the 80 can only be called with `unsafe`, 4 run the function they get, 1 is `forget` |
| `std::arch` | 5,682 functions | 628 functions | 3 macros | The 628 need `unsafe`. Counted with a pattern, not read one by one. The macros are `asm!`, `global_asm!`, `naked_asm!` |

### Harmless alone, not together

All five were tried, in programs with `#![forbid(unsafe_code)]`:

| Together | What happened |
|---|---|
| `stdout().as_fd().try_clone_to_owned()`, `File::from`, `write_at` or `seek` | The start of the log was overwritten. No line of the list is met |
| `File::open` and `mem::forget`, again and again | With a limit of 64 open files, nothing could be opened any more after 61 |
| `File::open` for reading, and `lock` | Another program waited for as long as the lock was held |
| `stdout().lock()` and `mem::forget` | `println!` of every other thread waited forever |
| `Mutex::lock` in a thread that panics | Every later `lock().unwrap()` panics, in protected code too |

## 3. The hard cases

### Case 1. Memory

- **What:** every `Vec`, `String` and `Box` asks for memory.
- **How it stops the loop:** `Vec::<u8>::with_capacity(1 << 46)` ends the process at once. `catch_unwind` did not help, since this is not a panic. Small requests that are never given back do the same slowly, and then the whole computer is short of memory.
- **Cost of refusing:** not possible, all code needs it.
- **Recommendation:** no line. An allocator with a limit in the core (Q2 of the gaps), and a limit for the child from outside as an alarm. Where a size comes from input, `try_reserve` gives an error instead of the end.

### Case 2. Printing

- **What:** `println!` writes to a file that was open from the start.
- **How it stops the loop:** (1) `ploke-eval` puts the output of a successor into a log file, and nothing limits its size. A loop filled 64 MB in less than 0.3 seconds. (2) If the output goes into a pipe that nobody reads, `println!` waits forever. (3) The program can make an ordinary file out of stdout and overwrite its own log. The log is opened with `File::create`, not for appending, so this works there.
- **Cost of refusing:** 1,859 lines in our `src` folders print.
- **Recommendation:** leave printing allowed. Refuse `BorrowedFd::try_clone_to_owned`, which a text search finds nowhere in ploke; that closes (3). The parent opens logs for appending and limits their size; that closes (1). The time limit covers (2).

### Case 3. Reading a file by its path

- **What:** `File::open`, `fs::read`.
- **How it stops the loop:** `/dev/zero` never ends, so `fs::read` takes all memory (with a limit it gave an error). A named pipe makes `File::open` wait forever. Some devices do something when they are opened; most of those need the rights of `root`. Files that are never closed use up the limit of the process.
- **Cost of refusing:** 573 places use `File::open`, `fs::read` or `fs::read_to_string`, tests included.
- **Recommendation:** one protected function for reading: inside given folders, plain files only, with a limit of size. Until then "depends", not harmless.

### Case 4. A lock on a file

- **What:** `File::lock` says "nobody else now". It works on a file that was opened for reading.
- **How it stops the loop:** with a lock on `target/debug/.cargo-build-lock`, `cargo build` printed "Blocking waiting for file lock on build directory" until the lock was gone. `ploke-eval` uses the same kind of lock for its journal and its sessions, and waits there without a time limit (`journal.rs`, `lock_ready`; `session.rs`, `lock_journal`). So a child can hold up its parent.
- **Cost of refusing:** nothing that I found. `ploke-eval` calls `libc::flock` for its own locks and not these functions. A text search cannot tell `lock` on a file from `lock` on a `Mutex`, so the check has to confirm it.
- **Recommendation:** door. The note in the list leaves it out because an endless loop does the same. I disagree: an endless loop holds up its own process, a lock holds up others.

### Case 5. Waiting forever

- **What:** `Mutex::lock` twice in one thread, `thread::park`, `thread::sleep(Duration::MAX)`, reading from stdin, a forgotten `stdout().lock()`.
- **How it stops the loop:** the program stands still. No error, no use of the processor.
- **Cost of refusing:** nearly all code with threads.
- **Recommendation:** no line. A time limit for every child, set by the core (Q1). Harmless only with that limit.

### Case 6. The home folder

- **What:** `std::env::home_dir`, `dirs::home_dir`.
- **How it stops the loop:** with `HOME` set, it only reads that. Without it, the C library tried to connect to a local service and read files in `/etc`. Settings there can make it load a library and ask a server.
- **Cost of refusing:** 5 places in ploke name it.
- **Recommendation:** the core sets `HOME` for each child. With that, harmless.

### Case 7. Work for several threads: `rayon` and `tokio`

- **What:** `rayon` starts a fixed number of threads once and gives them work. `tokio::spawn` starts a task, which is not a thread. `spawn_blocking` starts threads, 512 at most unless changed.
- **How it stops the loop:** not by threads without end. Tasks without end take memory.
- **Cost of refusing:** 186 uses of `tokio::spawn`, tests included, and about 20 of parallel loops.
- **Recommendation:** the start of the `rayon` pool is protected, with the pool made at the start. Then `rayon::join` and parallel loops are harmless. `tokio::spawn` stays refused, with one counted entry; `spawn_told` could become that.

### Case 8. `libc`, `nix` and `rustix` as a whole

- **What:** direct access to the functions of part 2.
- **How it stops the loop:** every way in this page.
- **Cost of refusing:** a lock of `parking_lot` calls `libc::syscall`, `getrandom` calls `libc::getrandom`, `num_cpus` calls `libc::sched_getaffinity`. So harmless code counts as reaching a door.
- **Recommendation:** keep the three lines, and add exceptions by name. A C function that is harmless in the `.tsv` is harmless in `libc` too, except those marked "value (constant in `std`)". `futex` only inside `parking_lot_core`.

### Case 9. `std::arch` and `transmute`

- **What:** instructions of the processor, and reading the bits of a value as another type.
- **How it stops the loop:** the safe functions of `std::arch` calculate. The others need `unsafe`, and so does `transmute`. Wrong `unsafe` code can do everything, but so can a plain write through a pointer, which is on no list.
- **Cost of refusing:** 3,815 functions reach the list only through `std::arch` (the gaps page, 2026-12-31).
- **Recommendation:** replace `std::arch` by the three `asm!` macros. Take `transmute` off, but only together with the rule "no `unsafe` in editable code" (U1). Without that rule keep it.

### Case 10. Text that a database runs

- **What:** `run_script` of Cozo takes a program as text; `sqlite` takes SQL.
- **How it stops the loop:** the check reads Rust and not this text. A Cozo script can read any file (`CsvReader` with `file://`), change stored data, and by its rules run without end. The network is off: the feature `requests` is not on in ploke.
- **Cost of refusing:** 245 uses of `run_script`, tests included.
- **Recommendation:** opening, saving and loading a database are doors now. For scripts: fixed texts in the code, values only as parameters, and a time limit in each. That is a rule of its own and needs its own work.

## 4. Where `proposed-harmless.txt` and I differ

I wrote my verdicts from the names alone and compared afterwards. None changed. One slip: my first look at the file showed the verdicts in their order, without names. 442 of 511 names agree, 69 do not:

| Names | They say | I say | Who is right |
|---|---|---|---|
| `malloc` and 3 more | harmless | depends | I. One call ends the process. They name it too, as "outside of this list" |
| `read` and 8 more that read or open folders and pipes | harmless | depends | I for endless files and leaks. They do say that it can wait |
| `lseek64`, `dup`, `fcntl` | harmless | depends | I: with stdout they lead to an overwritten log |
| `futex`, `clock_nanosleep` | harmless | depends | Both: harmless once there is a time limit |
| 5 names of a panic | harmless | depends | Open: ploke reports panics apart, which is enough if somebody looks at that |
| `forget` | harmless | depends | I: it is half of three cases in part 2 |
| `socketpair` | harmless | depends | They, in practice: its module is on the list |
| 14 that prepare the start of a program or thread | harmless | door | They by effect. "Door" costs nothing, as only doors use them |
| `flock` | unclear | door | I: tried, and nothing needs it |
| `dup2`, signals, users and groups, an open socket (16) | unclear | door | I: only doors use them. They write that `StdioExt` has no line; it has one now |
| 10 intrinsics for graphics cards, ARM and nightly | unclear | door | No difference in practice |
| `transmute`, `transmute_unchecked` | door | depends | Depends on U1, case 9 |
| `simd_with_exposed_provenance` | unclear | harmless | I: it makes an address and does not use it |

One reason there is wrong: `poll` waits "at most as long as it is told". `std` tells it to wait without a limit in two places (`random/linux.rs`, `process/unix/common.rs`). The verdict stays harmless.

## 5. Proposed changes to `forbidden.txt`

### Add

| Line | Reason |
|---|---|
| `std::fs::set_times_nofollow` | Stable since 1.99. A changed source with an old date was not built again: `cargo run` ran the old program. `set_times` is there already |
| `std::fs::File::lock`, `lock_shared`, `try_lock`, `try_lock_shared` | Case 4 |
| `std::os::fd::BorrowedFd::try_clone_to_owned` | Case 2. `OwnedFd::try_clone` needs no line: it copies what the caller owns |
| `std::alloc::handle_alloc_error` | Safe and stable. Ends the process, like `process::abort` |
| `std::process::crash`, `std::process::resumable_breakpoint`, `std::arch::breakpoint` | The same. Unstable |
| `std::thread::add_spawn_hook` | Its closure runs for each new thread, in protected code too. Unstable |
| `std::arch::asm`, `std::arch::global_asm`, `std::arch::naked_asm` | In place of `std::arch` |
| `log::set_logger`, `log::set_boxed_logger`, `tracing::subscriber::set_global_default`, `tracing_core::dispatcher::set_global_default` | What is given here runs in protected code that logs, as with `set_hook`. If ordinary code comes first, the `init()` of `tracing_subscriber` panics. They only write a static, so no line further down catches them |
| `tokio::fs::File::set_len`, `tokio::fs::File::set_permissions` | The ones of `std` are there |
| `cozo::DbInstance::new`, `new_with_str`, `backup_db`, `backup_db_str`, `restore_backup`, `restore_backup_str`, `import_from_backup`, `import_from_backup_str`, `cozo::new_cozo_sqlite` | Make, write or load files through SQLite, which is C code, so nothing further down catches them |
| `sqlite` | The same, and it can load a library (`load_extension`) |
| `rlimit::setrlimit`, `rlimit::prlimit`, `rlimit::increase_nofile_limit` | A limit of 0 open files stops everything. `libc` catches them too; the name makes the report clearer |

### Change or take away

| Line | Change | Reason |
|---|---|---|
| `std::arch` | Replace, see above | Case 9. Too wide |
| `std::mem::transmute`, `std::mem::transmute_copy` | Take away, only together with U1 | Case 9. Too narrow for what it wants: one way of many |
| `std::intrinsics::abort` | `std::intrinsics::abort_immediate` | The old name is gone in 1.101. `doors.rs` prints it without a look (`unseen`), so no error showed it |
| `rayon::join`, `rayon::scope`, `rayon::broadcast` | Take away once the start of the pool is a protected entry | Case 7. Until then no change: below them `rayon` calls `std::thread::Builder` |
| `libc`, `nix`, `rustix` | Keep, with exceptions by name | Case 8 |
| `duct`, `portable_pty`, `axum::serve` | Take away | Not in `Cargo.lock`. A new package is a question of B4 |
| The note on `File::lock` at the top | Correct it | Case 4 |

### No line needed

`mpatch`, `tempfile`, `filetime`, `arboard`, `tracing_appender`, `color_eyre`, `miette`, `dotenvy`, `notify`, `swapvec` write files, start threads, or set a hook or a variable. Rust packages that are read down to `std` or `libc` are caught there. A line for them only gives a clearer name. A line is really needed in three cases: C code below, a static that is set, or text that is run.

## 6. Not looked at, or not proven

- **`std`:** I read the list of public functions in about 15 of its files, not in all. The call graph of the compiled `std` has no generic functions, which is why the earlier count missed `set_times_nofollow`. There may be more of this kind.
- **`std::arch`** and the arithmetic of the C library were judged by name and form, not one by one.
- **Packages:** a text search in about 60 of roughly 440 below `ploke-tui` and `ploke-eval`. C code (`ring`, OpenSSL, `onig`, SQLite) was not read. `onig` runs search patterns, which can take very long; I did not try it.
- **Cozo:** that a script reads files is from its source. That one runs without end was not tried.
- **The home folder and name lookup:** that settings can load a library and ask a server is from documentation. Here I saw only the local service and the files. The same for devices that act when opened.
- **The lock on `cargo`** was held by the program `flock`. `File::lock` was tried against `flock`, not against `cargo`. Both use the same call.
- **The loop itself** was not run. That a child holds up its parent follows from the source of `ploke-eval`.
- **Costs** are text counts with tests included, not answers of `check-reach`. I did not run it with these changes.
- `strace` was not there. I used a small tracer of my own.
- Everything holds for Rust 1.101.0, x86-64 Linux with glibc, and one machine.

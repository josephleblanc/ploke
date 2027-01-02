# Review of "The bottom of `std` (box H3)" and `counterexamples-std-bottom.txt`, at `bd61aa96c`

Reviewer of H3 only. rustc 1.101.0, Linux x86-64. My programs are in the last section, each with what rustc printed.

> Answered on 2 January 2027 by the author of the section, below each finding. The programs of findings 1 to 7 were run again with rustc 1.101.0, those under "What I tried and found closed" were not. The page is corrected in place; the new programs are in `counterexamples-std-bottom.txt` (now 49).

## 1. In short

The core is sound: read `unsafe` like other code, keep a name where the source ends, let one list say what each name does, let the record say *which* and never *whether*. I found no way for `std` to run our code that rule 1, 2, 5 or 6 does not catch, once rule 2's closed list is whole (finding 4). What has to change before step 4: rule 9 is incomplete in two ways that give a wrong "clear" (findings 1, 2) and is built one step too late (5); `waits` must cover `read` and its kind (6); drops on the way up have to be steps (7). Step 2 cannot be measured at this commit, `check-reach` refuses the list (8).

## 2. Findings, worst first

**1. Rule 9 misses a name that a package defines without `no_mangle` or `export_name`: `global_asm!`.** (kind 1, wrong "clear". rustc ran it.) `global_asm!(".globl getpid\ngetpid:\n call asm_door\n mov eax, 66\n ret")` in an rlib: `std::process::id()` printed 66. The same with a C file of the package (`int getpid(void) { c_door(); return 77; }`, `ar rcs libstone.a`): printed 77. Rule 9 searches three attributes, so it takes the name for C's and the line for `getpid` (harmless) clears. For C the owner has settled that a package with C code is reviewed with it (Q3); rule 9 should say that it leans on that review. `global_asm!` is Rust text: `design-clear` refuses it in editable code, rule 9 can search for it as for the attributes. Rule: a C line answers only if no package of the build can define a symbol: no `no_mangle`, `export_name`, `#[linkage]`, `global_asm!`; a package with C code or a build script that links code leans on its review, and rule 9 says so.

> **Answer: right.** Both printed what you say. Rule 9 asks for `global_asm!` and `linkage` too, and says that C code leans on its review. `bottom_getpid_assembly` is clear in `reach-rustc`.

**2. Rule 9 changes one name; libc calls the others too.** (kind 1. rustc ran it.) A package defines `#[unsafe(no_mangle)] extern "C" fn malloc`, and records who called it. libc itself called it: before `main` from `__getdelim` and `_IO_file_doallocate` (stdio of libc; `std` sets the guard of the main thread before `main` with `pthread_getattr_np`, which reads a file), in `fs::canonicalize("/tmp")` from `__strdup` (that is `realpath`, a harmless line), in `fs::read_dir` from libc again, and the resolver died in `__resolv_conf_allocate` on it. Rule 9 leads only the name `malloc` to the package; `realpath`, `opendir`, `__cxa_thread_atexit_impl`, `dlsym`, `pthread_getattr_np`, `freeaddrinfo` stay harmless, and their callers clear while the package's function runs. Packages that replace the allocator of C do this (I did not check one). Rule: if a package defines a name that C itself can call (`malloc`, `calloc`, `realloc`, `free`, `memcpy`, `memmove`, `memset`, or any name of the list), no line of the kind *harmless* is answered for that build.

> **Answer: right, and it goes further.** libc called the package's `malloc` in `realpath` and `opendir`. But "any name of the list" is not enough: each panic asks for `_dl_find_object`, which no list has (`bottom_unwinder_asks`). Nor is it enough to hold back the harmless lines: `*a` of a large struct runs a package's `memcpy` without any call in a source (`bottom_memcpy_replaced`), and **today's `check-reach` calls that piece clear, though the door opens**. So nothing is clear in a build in which a package gives the linker any name, until a line for it says why. ploke needs no such line today (Cost).

**3. Step 3: "the value of a const or `const` block runs while rustc compiles, so its name is no step" is true of the initializer only.** (kind 1 if built as worded. rustc ran two of the three.) The value is a value of its type at run time, like any expression. Called: `core/src/slice/sort/unstable/quicksort.rs:124` `(const { inst_partition::<T, F>() })(v, pivot, is_less)` runs our `Ord` (read in the source; `bottom_sort` stays "can't tell" today). Dropped: a value that `std` holds of a type of ours is dropped by the glue of `std`, whatever made it: `drop(Vec<u8, LampAlloc>)` where `LampAlloc: Allocator + Drop` ran `LampAlloc::drop` under `drop_glue::<RawVec<u8, LampAlloc>>`, and a value made by `const { .. }` is one of these. Handed on: `const F: fn() -> u8 = run; LazyLock::new(F)` ran `run` under `<fn() as FnOnce>::call_once`. Rule 6 lists "a field, a static, a number, `transmute`" and not a const. Rule: the initializer is no step; the value is typed, and a call of it, its drop and its being handed on are steps as for any expression. Add "a const" to rule 6. `std` reads no associated const of a trait that a type of ours can implement on stable (`Self::MAX` and `Self::MIN` in `core/src/iter/range.rs` are of `Step`, nightly), so today it reads no const of ours; the rule should still be the general one. An initializer cannot reach a door at run time: C3b, one that panics, is a compile error.

> **Answer: right.** Step 3 and rule 6 are corrected. Today `bottom_const_fn_pointer` is found.

**4. Rule 2's closed list is not whole.** (kind 1. Read in rustc; rustc ran the three programs.) `resolve_associated_item` and `build_clone_shim` run code without source that the list does not name: `Clone::clone` of a closure, a tuple, a coroutine, a `fn` (`ShimKind::Clone`), and `clone_from` of these, which runs the body of the trait (`*self = source.clone()`, a drop); `Fn::call*` on a `fn` item or pointer (`ShimKind::FnPtr`) and on an `Fn`/`FnMut` closure taken as `FnOnce` (`ClosureOnce`); the contents of a `Box`, which `elaborate_drop.rs:1036` drops *before* `Drop for Box`, and 1.101's source of that `Drop` no longer says `**self` ("the T in the Box is dropped by the compiler"). If "no impl fits" turns into "nothing" for these, a door under them clears. Today all three are "can't tell". Rule: the list has a line for each, with what it does (a call of `clone` or `drop` on each part; a call of the pointer; contents, then `Box::drop`, then the allocator), and the test of step 2 plants a door under each.

> **Answer: right.** The list is a table now, each line with its program. Added from `resolve_associated_item`: the bodies of `async` blocks and generators, and `async` closures. Nobody has tried these, so they are not read.

**5. The order: step 4 asks the list (rule 4) with "rules 1 to 8"; rule 9 is built in step 5.** (kind 1 in step 4. Read in the page.) With `unsafe` read, `bottom_getpid_replaced` clears in step 4 exactly as it does in `reach-rustc` (the page's own table). The attribute search of rule 9 needs no body and changes no answer: it belongs to step 1 or 2, and `bottom_getpid_replaced` into step 4's "fails first".

> **Answer: right.** Rule 9 comes first in step 1, before the list.

**6. `waits` has three examples; `read` and its kind are harmless.** (kind 1 against Q1. rustc ran each for 3 s; none ended.) `stdin().read_line()` with an empty pipe (`read`), `mpsc::Receiver::recv()` with the sender alive (futex), `thread::park()`, `Condvar::wait()` (`syscall:202`), `JoinHandle::join()` of an endless thread (`pthread_join`). `bottom.txt` has `read readv pread64 recv recvfrom recvmsg write writev send sendto sendmsg pthread_join clock_nanosleep nanosleep pause flock` under harmless; `stdin` is not on `forbidden.txt`. After step 4 the first is "clear", where the owner's answer so far is "can't tell, waits". Rule: *waits* is every name whose call can block on something outside the program; one program per family has to answer "waits".

> **Answer: right.** Each was still running after 2 s, and so was a `write` to a full pipe. The kind has a rule now, and "To repair" has the names. Four programs `quiet_wait_*`; `reach-rustc` calls all four clear.

**7. A drop on the way up is a step.** (kind 1 if step 4 keeps only drops on the normal way. rustc ran both.) `v.insert(3, Lamp)` on an empty `Vec`: `Vec::insert` fails its assert and the unwind drops `Lamp` inside `std`. `BTreeMap::insert(Lamp, 1)` where our `Ord` panics: the key is dropped in `BTreeMap::entry`. Rule 8 says "no verdict changes" for a panic; the file has no program of a drop on the way up. Rule: a `Drop` on an unwind edge is a step like any other, and the MIR judge counts it. Add both programs.

> **Answer: right as a rule, no fault today.** The steps hold each value that can be dropped and do not ask whether it was moved away, so the way up is in them. The judge reads the MIR line by line and counts these drops. Rule 1 says it now, so that nobody loses it. Both programs are added.

**8. At this commit `check-reach` refuses the list, so no step can be measured with `--against`.** (kind 4, and a contradiction with the page. Ran it.) With `xtask/reach/forbidden.txt` as it is, `check-reach` prints four lines "rustc has no such path, so it protects nothing" (`std::fs::rename_noreplace`, `std::process::crash`, `std::process::resumable_breakpoint`, `std::intrinsics::abort_immediate`: nightly items) and exits 1 (`listed.rs:83`: "A line about `std` that names nothing is an error"). The table "run with today's `check-reach`" cannot be repeated at `bd61aa96c`. With a copy of the list minus those four lines and an empty `--protected`, my 15 programs all say "can't tell" for `start`, none clear, as the page says of its own.

> **Answer: wrong about the commit, right that the page has to say how.** At `bd61aa96c`, `cargo xtask with-std check-reach --programs debug` works and ends with 0. `target/release/xtask with-std check-reach ..` started by hand gives your four lines and 1. The reason: the check asks `rustc` in a folder of its own, outside of the repository, so without cargo it gets the default of the computer. That was 1.100.1 here, and with `RUSTUP_TOOLCHAIN` set to 1.101.0 the same program works. The command stands under "Steps of the bottom".

**9. The test of rule 2 fails on what is built.** (kind 2. Ran a script over `core`, `alloc`, `std`: 46 functions carry their own `#[lang]`.) "Each function with `lang` ... is on the list or counted as not read": `from`, `from_residual`, `branch`, `next`, `poll`, `resume`, `into_iter`, `into_future`, `clone_fn` (`Clone::clone`), `fn_ptr_as_ptr` and five more are trait methods that the record answers at our call today (kind 2), not "not read". Rule: a method of a trait is a question of kind 2, except the ones of finding 4, which go on the list.

> **Answer: right.** My count finds 50 places, 15 of them methods of traits. The test has three answers now: replaced, its body counts, or a method whose impl the types choose.

Smaller: "Both branches of `ub_checks()` and `overflow_checks()` count, since our build decides them": `ub_checks()` is `cfg!(debug_assertions)` of the build of `std`, and the shipped `std` has it on (my first `malloc` run aborted with "unsafe precondition(s) violated: ptr::copy_nonoverlapping ..." from `std`). Counting both stays right. After a change of toolchain a stale line (1.100 had `exchange_malloc` and `box_free`, 1.101 has neither) has to be an error like a missing one. 14,696 − 12,337 is 2,359 (page: 2,357); 15,902 − 12,337 is 3,565 (page: 3,562).

> **Answer: `ub_checks()`: wrong.** Our build decides, as the page says: `RuntimeChecks::value` asks the session that makes the code, and a wrong `copy_nonoverlapping` ends the program without `-O` and runs through with `-O`, with the same shipped `std`. A run without `-O` gives what you saw. **A stale line: right,** the test of step 2 goes in both directions. **The sums: right,** corrected to 2,359 and 3,565.

What I tried and found closed: `#[linkage]` on a function: rustc 1.101.0 crashes (SIGILL), so there is no weak case to decide; `#[linkage = "internal"]` builds and does not interpose (the real pid), so rule 9 is careful there. Two `#[global_allocator]` in two packages: rustc refuses ("conflicts with global allocator in: b"). Two `no_mangle getpid` in two packages: the link fails ("duplicate symbol"). A cdylib linked by the binary: its `getpid` ran for the binary's own `process::id()` too (both printed 55), which rule 9 covers.

## 3. Contradictions

- Rule 2's catch-all ("a function by `lang` ... not on the list is not read") and its test, against the built record and "Built: the steps of a function": the trait methods above are answered at our call (finding 9).
- Step 4 "rules 1 to 8" against rule 4, which needs rule 9 to answer a C name (finding 5).
- Step 3 "its name is no step" against rule 6 ("a call of a pointer ... stays open, wherever the pointer comes from") for a const that holds a function (finding 3).
- "33 small programs, run with ... today's `check-reach`" against the code at `bd61aa96c` (finding 8).
- "One list for both checks": "`[passes]` becomes exceptions of rule 7", and rule 7's own example `File::open(name)`. `bottom.txt` has `File::open`, `fs::read`, `fs::read_to_string`, `read_dir` under `[passes]`; `DECISIONS.md` ("Reading files", form settled 01-01): "reading files outside of protected code is not clear, except through the permission", and "nothing is taken off" of `forbidden.txt`, where `fs::read` stands on this branch.
- "None of its 544 C names and 51 other lines is wrong" against "To repair in the list" in the same section, and `malloc free calloc realloc` under harmless against rule 9 (finding 2).
- Kinds: "`waits` ... until the owner has answered question 1 ... can't tell" against `read` harmless (finding 6).

> **Answer:** all seven are gone. The fourth is finding 8. For the fifth: `[passes]` does not come over, its lines for reading files go away, and the only exceptions are the two for `getpwuid_r`. What `std` opens for itself (`HashMap::new`) is a question for the owner.

## 4. Departures from rustc

| # | rustc (file, function) | ploke, as the page says | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|---|
| 1 | `resolve_associated_item`: `leaf_def`, `is_final`, `still_further_specializable` pick the most special impl once types are known | all impls that fit stay a question (kind 2); `default fn` is not read | yes (H2) | no solver for specialization | about 140 functions ask or stay open | keep |
| 2 | `Virtual(def, idx)`, `ShimKind::FnPtr`, `Reify`: an indirect call | rule 6: open at the call; the maker of a `dyn` is charged (settled 01-01) | yes | sound without vtables | `Formatter`, `io::Error`, `Waker` stay open | keep |
| 3 | `ShimKind::Clone`, `ClosureOnce`, `FnPtr` (`build_clone_shim`, `shim.rs`) | tuple `clone` built (H2); closures, `fn` types, coroutines, `clone_from` not named | no, a gap | | a door under them can clear | **change** (finding 4) |
| 4 | `elaborate_drop.rs:1036`: contents of a `Box` dropped before `Drop for Box` | "the drop of `T`" for `T = Box<..>` is not written down | no, a gap | | the same | **change** (one line in rule 2) |
| 5 | `visit_instance_use` (collector.rs:1017): the body of an intrinsic runs unless the backend replaces it | the body of an intrinsic is never read; its line says what it does | yes | one rule | a new intrinsic whose body calls a trait method would need the right kind: I read the 45 bodies my script found in 1.101; none calls a method that a type of ours can define | keep; the test of step 2 gives an intrinsic with a body its kind from the body |
| 6 | `cfg(debug_assertions)` of the build of `std` (`ub_checks`); `#[rustc_inherit_overflow_checks]` takes the caller's | both branches count | yes | no question about builds | "can panic" on more pieces | keep; the sentence "our build decides them" is half wrong |
| 7 | any crate may define a missing lang item (`#[lang]`) | a closed list; a new one is an error when the record is made | yes | no surprise | a new release needs a look | keep |
| 8 | the linker and the loader decide a C name (`global_asm!`, C of a package, interposition inside libc) | rule 9: three attributes searched | no, incomplete | | wrong "clear" | **change** (findings 1, 2) |
| 9 | none | exceptions (rule 7), `waits` | owner (Q1 open; reading files settled) | fewer pieces open | an exception that takes a door off against a decision | **change**: only exceptions the owner named |
| 10 | `collect_items_rec` walks each function with its types; `inline/cycle.rs` keeps (callee, arguments) with parameters open | steps per function once, questions at our call | yes (H2) | 171,006 walks saved | questions that grow without end are a gap | keep |
| 11 | `Instance::try_resolve` gives `Ok(None)` where a parameter decides | kind 2, asked at our call | yes | | | keep |

> **Answer:** 3, 4, 8 and 9 are changed as you say. 5: the test of step 2 has it. 6 stays as it was, see "Smaller".

## 5. Sources

- **In full:** `design-std-bodies.md` (546 lines); `counterexamples-std-bottom.txt` (211); `DECISIONS.md` (113); `compiler/rustc_ty_utils/src/instance.rs` (445, `resolve_instance_raw`, `resolve_associated_item`; the earlier review could not get it, it is in the local copy); `xtask/reach/bottom.txt` of `reach-rustc` (248, via `git show`); `xtask/src/reach/listed.rs` 60-110 and `std_named.rs` 20-78; `xtask/src/reach/programs.rs` 228-600.
- **Only these parts:** `rustc_middle/src/ty/instance.rs` 1-640 (`InstanceKind`, `ShimKind`, `try_resolve`); `rustc_codegen_ssa/src/mir/intrinsic.rs` 40-140 and `mir/block.rs` 1085-1140; `rustc_codegen_llvm/src/intrinsic.rs` 124-164, 855-885; `collector.rs` `visit_instance_use` (grep); `elaborate_drop.rs` (grep `is_box`); `shim.rs` `build_clone_shim` 510-530; `rustc_mir_build/src/builder/block.rs` (grep `safety_mode`); library 1.101.0: `core/src/ptr/mod.rs` (`drop_in_place`, `drop_glue`), `alloc/src/alloc.rs` 1-200, `alloc/src/boxed.rs` (`new`, `Drop`), `core/src/clone.rs` 225-250, `core/src/cmp.rs` 2285-2320, `intrinsics/mod.rs` (`catch_unwind`, `const_eval_select`, `three_way_compare`); scripts over all `.rs` of `core`, `alloc`, `std`: 46 functions with their own `#[lang]`, 159 `#[rustc_intrinsic]` that the script found (the page counts 279), 45 with a body, each body read for a call on a parameter; `const {` in the three crates (grep). `design-clear.md` lines 26-123 (what it refuses); `design-items-in-code.md` rule 5.
- **Could not get it or not opened:** rustc crashed on `#[linkage]` for a function. Not opened: `design-check-reach.md`, `std-open-steps.tsv`, rust-analyzer `shim.rs`, `rustc_codegen_ssa/src/glue.rs`, Miri, the Reference, the dev guide, the three earlier reviews.
- **Ran:** rustc 1.101.0 on the 29 programs below (`w1` five times). `check-reach` built at `bd61aa96c` (release) on my 15 with `--forbidden` (copy without four lines) and an empty `--protected`, each through `vwt queue run`.

## 6. Programs (rustc 1.101.0, edition 2021; `door` is that of the page with a backtrace; the full code of the 15 is what the lines describe, in the form of the page's file)

`check-reach` today, on the first 15 with `--forbidden` (the list without four lines) and an empty `--protected`: each `start` "can't tell", none clear.

- `mine_insert_unwind`: `v.insert(3, Lamp)` on an empty `Vec<Lamp>`, `Lamp: Drop` with a door → DOOR, then "insertion index (is 3) should be <= len (is 0)"; frames `Vec::insert`, `insert_mut`.
- `mine_btreemap_unwind`: `BTreeMap::insert(Lamp, 1)` twice, our `Ord` panics → DOOR ×2 under `BTreeMap::entry`.
- `mine_clone_from_tuple`: `b.clone_from(&a)` on `Vec<(Lamp, u8)>`, `Lamp(u8): Drop + Clone` → DOOR under `<(Lamp, u8) as Clone>::clone_from`, `drop_glue::<(Lamp, u8)>`.
- `mine_map_clone_closure`: `m.clone()` on a `Map` whose closure holds a `Lamp` by value, `Lamp: Clone` with a door → DOOR under `<{closure#0} as Clone>::clone`.
- `mine_vec_box_nodropimpl`: `Vec<Box<Wrap>>`, `Wrap(Lamp)` without `Drop`, `v.clear()` → DOOR under `drop_glue::<Box<Wrap>>`, `<Wrap>`, `<Lamp>`.
- `mine_arc_slice_last`: `drop(Arc::<[Lamp]>::from(vec![Lamp, Lamp]))` → DOOR ×2 under `Arc::drop_slow`.
- `mine_enum_truncate`: `Vec<E>`, `E::A(Lamp)`, `truncate(1)` → DOOR under `drop_glue::<E>`, `<[E]>`.
- `mine_mpsc_drop`: `tx.send(Lamp)`, `drop(rx)` → DOOR in `Channel::discard_all_messages`.
- `mine_tls_lazy_vec`: a thread local made lazily with a `Vec<Lamp>`, a spawned thread → DOOR under `destroy::<RefCell<Vec<Lamp>>>`, `__call_tls_dtors`.
- `mine_take_array_default`: `mem::take` of a `[Lamp; 2]`, `Lamp: Default` with a door → DOOR ×2 under `<[Lamp; 2] as Default>::default`.
- `mine_vec_array_clone`: `vec![[Lamp, Lamp]].clone()` → DOOR ×2 under `<[Lamp; 2] as Clone>::clone` (an array has an impl with a body).
- `mine_fmt_write_dyn`: `Lamp: std::fmt::Write` with a door in `write_str`; `Write::write_fmt(&mut l, format_args!("hi"))` → DOOR under `<&mut Lamp as SpecWriteFmt>::spec_write_fmt`.
- `mine_io_write_dyn`: the same with `std::io::Write` and a door in `write` → DOOR under `core::io::write::default_write_fmt`.
- `mine_debug_vec`: `format!("{:?}", vec![Lamp])`, `Lamp: Debug` with a door → DOOR under `DebugList::entries`.
- `mine_retain_closure_panic`: `v.retain(|_| false)` on a `Vec<Lamp>` → DOOR ×2 through our closure (a twin that needs no rule of the bottom).

Rule 9 and `#[linkage]`:

- `r1`: two rlibs, each `#[unsafe(no_mangle)] extern "C" fn getpid` → the link fails: "duplicate symbol: getpid".
- `r3`: a cdylib with it, linked by the binary → "in cdylib id=55; in binary id=55".
- `r4`: `global_asm!(".globl getpid\ngetpid:\n call asm_door\n mov eax, 66\n ret")` in an rlib → "1 id=66".
- `r5`: C of a package, `int getpid(void) { c_door(); return 77; }` in `libstone.a` → "1 id=77".
- `r6b`: a package's `malloc` that records its caller → "before main: libc.so.6 :: __getdelim", "_IO_file_doallocate"; "fs::canonicalize(\"/tmp\"): ok=true, calls of malloc from anyone: 17", "caller of malloc not seen before: libc.so.6 :: __strdup"; "fs::read_dir ...: 25", a new caller in libc.so.6; "lookup_host": "Fatal glibc error: resolv_conf.c:412 (__resolv_conf_allocate): assertion failed".
- `r7`: two rlibs, each `#[global_allocator]` → "the `#[global_allocator]` in a conflicts with global allocator in: b".
- `r8`: `#[unsafe(no_mangle)] #[linkage = "internal"] extern "C" fn getpid` in the binary → "id=2115274", the real one.
- `r2, r2c`: `#[unsafe(no_mangle)] #[linkage = "extern_weak"]` in an rlib or the binary, any name → "rustc interrupted by SIGILL".

Step 3, the value of a const:

- `c1`: `Vec<u8, LampAlloc>` made with `Vec::new_in`, `LampAlloc: Allocator + Drop` with a door; `drop(v)` → DOOR under `drop_glue::<RawVecInner<LampAlloc>>`, `<RawVec<u8, LampAlloc>>`.
- `c2`: `const F: fn() -> u8 = run; static X: LazyLock<u8> = LazyLock::new(F); *X` → DOOR under `<fn() -> u8 as FnOnce>::call_once`.
- `c3`: `const N: u8 = { ... a loop over 0..10 ... }` → prints 46; nothing of it at run time.
- `c3b`: `impl Has for X { const N: u8 = { let a = [1u8, 2]; a[5] } }`, read by `T::N` → compile error.

Waits (`w1`, stdin an empty pipe, 3 s): `stdin().read_line()`, `Receiver::recv()` with the sender alive, `thread::park()`, `Condvar::wait()`, `join()` of an endless thread: each "still running after 3 s", "BEGIN" printed and no "END".

## 7. Code of the 15 (`door` as in the page; `main` calls `start` or wraps it in `catch_unwind`)

- `mine_insert_unwind`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } fn start() { let mut v: Vec<Lamp> = Vec::new(); v.insert(3, Lamp); std::hint::black_box(&v); } fn main() { println!("{}", std::panic::catch_unwind(start).is_err()); }
- `mine_clone_from_tuple`: struct Lamp(u8); impl Drop for Lamp { fn drop(&mut self) { door() } } impl Clone for Lamp { fn clone(&self) -> Self { Lamp(self.0) } } fn start() { let a = vec![(Lamp(1), 1u8)]; let mut b = vec![(Lamp(2), 2u8)]; b.clone_from(&a); std::hint::black_box(&b); std::mem::forget((a, b)); } fn main() { start(); println!("END"); }
- `mine_take_array_default`: struct Lamp; impl Default for Lamp { fn default() -> Lamp { door(); Lamp } } fn start() { let mut a = [Lamp, Lamp]; let old: [Lamp; 2] = std::mem::take(&mut a); std::hint::black_box((&a, &old)); std::mem::forget((a, old)); } fn main() { start(); println!("END"); }
- `mine_arc_slice_last`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } fn start() { let a: std::sync::Arc<[Lamp]> = std::sync::Arc::from(vec![Lamp, Lamp]); std::hint::black_box(&a); drop(a); } fn main() { start(); println!("END"); }
- `mine_vec_box_nodropimpl`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } struct Wrap(Lamp); fn start() { let mut v: Vec<Box<Wrap>> = vec![Box::new(Wrap(Lamp))]; v.clear(); std::hint::black_box(&v); } fn main() { start(); println!("END"); }
- `mine_fmt_write_dyn`: struct Lamp; impl std::fmt::Write for Lamp { fn write_str(&mut self, _: &str) -> std::fmt::Result { door(); Ok(()) } } fn start() { let mut l = Lamp; let _ = std::fmt::Write::write_fmt(&mut l, format_args!("hi")); } fn main() { start(); println!("END"); }
- `mine_io_write_dyn`: struct Lamp; impl std::io::Write for Lamp { fn write(&mut self, _: &[u8]) -> std::io::Result<usize> { door(); Ok(0) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } } fn start() { let mut l = Lamp; let _ = std::io::Write::write_fmt(&mut l, format_args!("hi")); } fn main() { start(); println!("END"); }
- `mine_map_clone_closure`: struct Lamp; impl Clone for Lamp { fn clone(&self) -> Self { door(); Lamp } } fn start() { let l = Lamp; let mut m = std::iter::once(1u8).map(move |x| { std::hint::black_box(&l); x }); let mut n = m.clone(); std::hint::black_box([n.next(), m.next()]); } fn main() { start(); println!("END"); }
- `mine_vec_array_clone`: struct Lamp; impl Clone for Lamp { fn clone(&self) -> Self { door(); Lamp } } fn start() { let v = vec![[Lamp, Lamp]]; let w = v.clone(); std::hint::black_box((&v, &w)); } fn main() { start(); println!("END"); }
- `mine_btreemap_unwind`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } impl PartialEq for Lamp { fn eq(&self, o: &Lamp) -> bool { self.cmp(o) == std::cmp::Ordering::Equal } } impl Eq for Lamp {} impl PartialOrd for Lamp { fn partial_cmp(&self, o: &Lamp) -> Option<std::cmp::Ordering> { Some(self.cmp(o)) } } impl Ord for Lamp { fn cmp(&self, _: &Lamp) -> std::cmp::Ordering { panic!("cmp") } } fn start() { let mut m = std::collections::BTreeMap::new(); m.insert(Lamp, 1u8); m.insert(Lamp, 2u8); std::hint::black_box(&m); } fn main() { println!("{}", std::panic::catch_unwind(start).is_err()); }
- `mine_mpsc_drop`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } fn start() { let (tx, rx) = std::sync::mpsc::channel::<Lamp>(); tx.send(Lamp).unwrap(); drop(rx); } fn main() { start(); println!("END"); }
- `mine_debug_vec`: struct Lamp; impl std::fmt::Debug for Lamp { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { door(); Ok(()) } } fn start() -> String { format!("{:?}", vec![Lamp]) } fn main() { println!("{}", std::panic::catch_unwind(start).is_ok()); }
- `mine_enum_truncate`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } enum E { A(Lamp), B(u8) } fn start() { let mut v = vec![E::B(1), E::A(Lamp)]; v.truncate(1); std::hint::black_box(&v); std::mem::forget(v); } fn main() { start(); println!("END"); }
- `mine_tls_lazy_vec`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } thread_local! { static X: std::cell::RefCell<Vec<Lamp>> = std::cell::RefCell::new(Vec::new()); } fn start() { X.with(|x| x.borrow_mut().push(Lamp)); } fn main() { let _ = std::thread::spawn(start).join(); println!("END"); }
- `mine_retain_closure_panic`: struct Lamp; impl Drop for Lamp { fn drop(&mut self) { door() } } fn start() { let mut v = vec![Lamp, Lamp]; v.retain(|_| false); std::hint::black_box(&v); } fn main() { start(); println!("END"); }

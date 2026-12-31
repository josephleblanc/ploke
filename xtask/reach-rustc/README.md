# reach-rustc

Says for each function of ploke whether it can reach something on the deny list, with rustc's own types. It does the same job as
`cargo xtask check-reach`, which works from ploke's own graph and is meant to take over later. It only reports, and blocks nothing.

    cd xtask/reach-rustc && cargo build
    ./target/debug/reach-rustc ../.. --package ploke-eval --bin ploke-eval     # judges ploke
    ./target/debug/reach-rustc --programs                                      # judges the programs in tests/rustc_reach

It needs the parts `rustc-dev`, `llvm-tools` and `rust-src` of the pinned toolchain (`rust-toolchain.toml` here names them). The first run
compiles all of ploke and `std` into `target/reach-rustc`, about 3 minutes. Later runs take about a minute.

## The rule

A loop edits ploke for generations while nobody watches. No edit may stop the loop or harm the machine, and that is decided before a child
runs. So:

- `xtask/reach/forbidden.txt` names what code can do harm with: the doors.
- `xtask/reach/protected.txt` names code that may use doors, and its entry points. The loop cannot change that code.
- All other code must not come to a door except through an entry point, even if nobody calls it. It has no `unsafe`.

| Answer | Meaning | Allowed |
| --- | --- | --- |
| `clear` | nothing in it leads to a door or into protected code | yes |
| `protected` | code that may use doors; the loop cannot change it | yes |
| `forbidden` | calling it can run a door, or protected code past its entry points | no |
| `holds a door` | it makes or passes on something that can do that, as a future, a closure or a value that is printed; whether it is run is not known | no |
| `can't tell` | it runs what others gave it and some fitting value leads to a door, or the way ends in C code or assembly that nobody judged, or it has `unsafe` | no |
| `not judged` | runs while the program is compiled | no |

If a function fits several, the first of `forbidden`, `holds a door`, `can't tell` is given.

`answers/pieces.txt` has a line for each function: answer, name, place, marks, and then each step of the way to the problem.

## How it works

Whoever makes a closure, a function value or a `dyn` is charged with all that it can run, as its type is known there. So the only calls
that need a guess are those of values that a function got from somebody else. For these the types say what can be in there, and all fitting
values of the program are judged by the same rule.

| File | What it does |
| --- | --- |
| `launch.rs` | drives Cargo, compiles `std` with all its code, starts the judge |
| `compiler.rs` | runs rustc as a library, in place of `rustc` |
| `record.rs` | writes down `unsafe` and its like while a package is compiled |
| `collect.rs` | all that one body uses, after rustc's `rustc_monomorphize/src/collector.rs` |
| `given.rs` | which values a function can have got from somebody else |
| `judge.rs` | the walk, the values that fit, the answers |
| `lists.rs` | the lists; `xtask/reach/bottom.txt` belongs to this tool and has a reason on every line |
| `programs.rs` | the programs with known answers |

## What it does not say

- **Code that runs in the build.** Macros and build scripts run with all rights before anything is judged. Those of ploke are `not judged`.
  Until that is solved, the loop must not edit them, nor `Cargo.toml`, `.cargo` or other settings of the build.
- **Too much of something.** Endless loops, memory, a full disk, also by `println!`. Whoever starts a child has to set limits.
- **What is trusted and not read:** C code, assembly in `std`, and that `unsafe` in outside packages keeps its promises. Known holes there:
  function pointers that a package reads back from raw memory (`ptr::read`, `transmute_copy`), casts of them that are worked out in constants,
  and `Box::from_raw` on a `&mut dyn`.
- **Code that cannot run**, as what stands behind a `todo!()`. rustc drops it. It is judged as soon as it can run.
- **New or changed protected code.** A gate has to compare it before and after an edit; this tool judges one state.
- **Other builds.** The answer holds for this program, platform and set of features.

The insides of rustc change with each version, so an upgrade of Rust can need work here. The judging run uses no stored results of rustc;
normal builds of ploke stay as they are.

## Programs

`tests/rustc_reach` has small programs that were really run, so it is known which open a door. `MISSED` or `no answer` is a failure. A door
that is only called `holds a door` or `can't tell` is fine, as both are a no. The cases in `handed.txt` bring their own `protected.txt`.

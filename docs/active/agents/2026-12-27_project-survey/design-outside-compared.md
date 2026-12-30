# What code outside of ploke does: the two designs compared

2026-12-30, by the orchestrator (rule 12). First: `design-std-bodies.md` (lane `std`, with measurements, on `wren/m-std`). Second: [design-outside-independent.md](design-outside-independent.md), by an agent that had not read the first. It knew two results from other documents: a panic is an edge that a program has once, and the check of the list of doors against the compiled `std`. On these two points the agreement proves nothing.

## What both found by themselves

- Keep **steps and not bodies**: for each function whom it calls with which types, what it asks of its own type parameters, what it drops, which pointers to code it makes and calls.
- The parameters stay open. A call from ploke fills them, and only the questions are asked. No copy of a function for each type.
- A file of its own beside the project's database, no rows in Cozo.
- What runs through a `dyn` is a question about the whole program: which types become this `dyn`.
- A person judges the C functions at the bottom, not the thousands of functions above them.
- rustc's MIR and the machine code are judges, not the source.
- The largest risk is the same: how many types ploke can find out inside of foreign bodies. Nobody has measured it.

## Where they differ

| | First | Second | Taken |
|---|---|---|---|
| For what | `std`. Packages are not discussed | One form for `std` and packages, a file for each package, named by a hash of all that was read | **Second.** Versions and features need no change of IDs |
| Questions that grow (a function that calls itself with a larger type) | A gap | Cannot happen: an answer is a set of pairs (own parameter, item of a trait), and there are only so many | **Second**, with the arguments of the trait left out of the pair on purpose. That is an upper bound |
| A function pointer or closure that is the function's own parameter | A question to the caller, like `T: Ord`. Measured: 46 of the 101 open functions of `std` need it | Falls under the set for its signature | **First.** The set of all `fn()` of a program is far too large |
| A `dyn` in the arguments, such as a `Formatter` | The set of the whole program | Only what is in the arguments, if nothing below touches a static that can hold code | **Second**, as a step of its own later. Without it one `Display` with a door spoils every `format!` |
| A type that is not known in a foreign body | A gap | Everything of that name in the package and those below, and all that the bounds allow | **Second, but counted in a line of its own**, and only after the judges have run on it. It is the easiest place to be wrong |
| Special impls in `std`, `if` on a const parameter | Each choice stays a question; both branches are kept | All forms count | The same in effect. First for the branches, which the second does not mention |
| The bottom | 181 C names, 279 intrinsics, 15 system calls by number, names for `dlsym`, lang items; a name without a line is open | C names; a name that the program itself defines (`#[no_mangle]`) leads there | **Both.** The second found programs that replace a C function under `std`; the first lists what is not a C name |
| Functions that are harmless by a value (`File::open`) | A reviewed exception for one version of `std` | A file, each line with the hash of the function's text | **Second** |
| Who makes the files | Not said | The parent, never the child, where a child cannot write | **Second** |

Neither has an answer for C code, for `unsafe` that lies about a type, and for system calls in assembly. These stay trust, line by line.

## Order

1. **Types, traits, impls and signatures of each package in a file**, in the form that `std` has now. Lane `calls` measured that 57% of the method calls in ploke wait for this: with `use serde::Serialize;` in a file, `vec.len()` stays open, because `Serialize` could have a `len`. rustc has the same order: metadata of what is below comes first.
   For packages that are read in the same run, such as the members of a workspace, their graphs are used directly and no file is made.
2. The bottom of `std` as a list, and the machine code as a test of the list of doors.
3. Types inside the bodies of `std`. **Stop and decide** if more than 5% of the steps stay unknown.
4. Steps of `std`, answers for groups, asked by `check-reach`.
5. Steps of packages, the same way.
6. Statics and arguments, then what really becomes a `dyn`.

Before 2 and 4 the owner decides on the lists of what is harmless (questions 27 and 28).

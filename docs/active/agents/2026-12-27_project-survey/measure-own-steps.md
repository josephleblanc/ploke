# Can each function be judged by its own steps alone?

Lane `runs`, 2026-12-30, on `1f0d08858`. A side question, measured with throwaway code that is not in the repo.

**The idea:** a function is not asked what it reaches, but only whether it takes a forbidden step itself: a call out of our code to
something on the list, or into protected code. Who makes a closure, a function pointer, a `dyn` or a value with `Drop` is charged for it, and not
who runs it.

**The answer: it does not replace types.** Without types it judges 7% of our functions as fine (11% with `unsafe` and other builds left aside), and charging the maker lets eight small programs
through that all open a door. With types it could be a second question to the full graph.

## 1. Outside functions

By the machine code of `ploke` and `ploke-eval` and of the shared library of `std`:

| Outside functions | |
|---|---|
| In the programs | 59,443 |
| of these, reach something on the list | 6,243 |
| of these, reach `std::arch` and nothing else on the list | 1,292 |
| of these, reach only something unknown (a pointer, foreign code) | 8,554 |
| Written in the sources, and in no program | 152,229 |

What a function reaches only because its caller handed it in is not counted for it, as far as the type arguments show it. The 152,229 are "unknown", never harmless.
118 source files could not be read.

## 2. Our functions, by the worst of their own steps

37,023 functions, methods, closures and values with code, tests left out, nothing protected. A call without a known target is compared by name: it is open if
any outside function with this name, that the package can know, is bad.

| Rule | Fine | Only names that are in no program | Open | Bad |
|---|---|---|---|---|
| Today: what has no target is open | 1,848 | 0 | 34,699 | 476 |
| Compared by name | 1,904 | 59 | 29,074 | 5,986 |
| And the maker charged | 2,670 | 464 | 27,903 | 5,986 |
| And `std::arch` harmless | 2,670 | 467 | 27,916 | 5,970 |
| And `unsafe` and other builds left aside | 4,127 | 652 | 26,274 | 5,970 |

- With `protected.txt`, 29,914 functions are left to judge. The third row is then 2,205 / 292 / 23,082 / 4,335.
- **"The maker charged" is too good here.** Running such a value is counted as fine, but the makers were not charged for it.
- "Bad" grows from 476 to 5,986 because a call into a package or `std` now counts by what it reaches. Some of it is the caller's own type again, as with `new_display` below.
- 16,826 further pieces are not in the table (derived code, statics and others that the check does not count). None of them is fine by any rule. I did not look into why.

**Against the machine code** (14,415 of the names are in the programs, 766 of them reach a door by themselves):

| Rule | Fine, but reaches a door | Not fine, and reaches none |
|---|---|---|
| Compared by name | 0 | 13,338 |
| And the maker charged | 2 | 12,961 |
| And the last row above | 5 | 12,448 |

The two are `EmbeddingRuntime::new` and `from_shared_set`. They take a value and store it. My reading, not traced: they drop it if something fails, and its `Drop` reaches a door.
The other three were not looked at.

## 3. What is left

With the maker charged and `std::arch` harmless, nothing protected. "Alone" are functions that nothing else holds back.

| Kind of step | Places | Open or bad | Functions with such a step | Alone |
|---|---|---|---|---|
| `Deref` | 151,688 | 151,688 | 27,617 | 4,513 |
| Method | 139,689 | 79,508 | 22,383 | 2,184 |
| Code of another build | 10,896 | 10,896 | 10,879 | 1,457 |
| Operator | 22,346 | 16,171 | 7,290 | 249 |
| Call of an outside function | 412,102 | 207,395 | 6,408 | 6 |
| `?` | 11,793 | 11,793 | 4,135 | 1 |
| Name | 142,811 | 71,156 | 2,846 | 6 |
| Item of a trait | 66,629 | 65,473 | 2,751 | 50 |
| `for` | 3,279 | 3,279 | 1,912 | 2 |
| `.await` | 1,809 | 1,809 | 724 | 1 |
| On the list itself | 1,157 | 1,157 | 476 | 6 |
| Drop | 206,306 | not counted: the maker | | |

"Functions with such a step" also counts those whose name is in no program.

**The names that hold the most** (functions with an open or bad step): `Deref` 27,617, text for another build 6,454 and 2,996,
`Argument::new_display` 5,153, `?` 4,135, `to_string` 4,017, `clone` 3,295, `map` 3,227, `iter` 2,895, `==` 2,449, `for` 1,912, `collect` 1,742, `<=` 1,582,
`build` 1,414, `as_ref` 1,413, `push` 1,389, `map_err` 1,382, `len` 1,316, `metadata` 1,303, `is_empty` 1,215, `filter` 1,129, `as_str` 1,111, `name` 1,096, `[]` 1,073,
`into` 1,060, `get` 1,053, `new_debug` 926, `!=` 885, `From::from` 865, `into_iter` 828.

A name alone says nearly nothing: 21 outside `deref`, 113 `clone` and 102 `from` reach a door, and one is enough to open every call with this name.
What closes these steps is the type of the receiver.

## 4. What it does not see

Eight programs, built and run. All open a door. Today's rule says "can't tell" for all of them. By own steps, judged by hand from the rule:

| Program | What happens | By name | Maker charged |
|---|---|---|---|
| protected_closure | runs a closure that protected code hands out | open | **fine** |
| protected_drop | drops a value that protected code hands out | open | **fine** |
| protected_impl | `to_string` of a protected type, whose `Display` opens the door | **fine** | **fine** |
| protected_static | runs a hook that protected code has filled | open | **fine** |
| protected_callback | a package keeps a callback of protected code and runs it | open | **fine** |
| outside_type_given | hands a type of a package to a generic function of this package | **fine** | **fine** |
| outside_drop | drops a value of a package | open | **fine** |
| outside_table | calls a function pointer from a static of a package | open | **fine** |

To be sound it would need three more rules: protected code that hands out closures, values or statics is named like an entry; who names or hands on a type
with a bad impl or `Drop` is charged; so is who uses an outside static that holds pointers. The second one needs types again.

## Apart from the idea: calls that stay open when every type is known

`dyn`, stored function pointers and closures, callbacks that a package keeps. In the machine code each is a call through a pointer, so the three cannot be told apart.

| Functions of ours, with closures | `ploke` | `ploke-eval` |
|---|---|---|
| In the program | 15,725 | 40,285 |
| Call through a pointer themselves | 1,256 (2,354 places) | 3,458 (6,079 places) |
| Only through `std` | 405 | 705 |
| Only through the drop of a value | 504 | 1,073 |
| Only through a package | 1,936 | 7,777 |
| None of these | 11,624 | 27,272 |

- A function counts for its own steps, without what other functions of ours do. Places are those of the version with the most.
- So 8% to 9% of our functions have such a call themselves, and 26% to 32% have one with `std` and the packages below them.
- This does not say that they have to stay open: for a `dyn`, the types that become this `dyn` can be listed.

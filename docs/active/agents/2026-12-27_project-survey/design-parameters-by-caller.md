# Type parameters filled in for each caller

Lane `runs`, 2026-12-30. Status: proposal, nothing built. Step 6 of `design-runs-compared.md`.

`fn keep<T: Shape>(x: T) { x.area() }` runs another `area` for each caller, and drops another type. Today such a call is open.
In an earlier estimate with the types that rustc knows (`check-reach --limits`, four packages, 3,734 functions), 641 functions
stay open if all other work is done and this is not.

## Measured in the machine code of `ploke` and `ploke-eval`

`check-reach --binary` reads debug builds, where each version of a function stands on its own. Its graph was changed as each way
would see it. "Lost" is a function of ours that reaches nothing today and then no longer does.

| Way | Lost in `ploke`, of 8,407 | Lost in `ploke-eval`, of 19,896 |
|---|---|---|
| A. Each version on its own | 0 | 0 |
| B. All versions of a function of ours as one | 28 (0.3%) | 43 (0.2%) |
| C. The same, also for functions of packages | 505 (6%) | 640 (3%) |
| D. The same, also for `std` | 2,935 (35%) | 5,777 (29%) |
| E. No callers: a bound means all its impls, for traits of ours and of packages | 517 (6%) | 3,288 (17%) |
| F. The same, also for traits of `std` | 1,462 (17%) | 4,759 (24%) |

- **Number of versions.** `ploke` has 2,937 functions of ours with type arguments (their own or those of their impl), in 8,381
  versions. 2,014 of them have one version, the most is 260. `ploke-eval`: 7,390 in 37,842.
- **Limits of this.** No unknown types are in a binary, so it cannot show what one unknown caller does. Only code that is used is
  there. A `dyn` call is unknown in all ways alike.

## Choice: A for our code, with B as the brake

B loses little, but it must find the same list of versions first, so it saves almost nothing. It also has a fault that the table
cannot show: one caller with an unknown type would make the function open for all callers. With A it is open for that caller only.
`std` keeps its own way (`run_by_std` takes the types at the call), and D says why it must. Bodies of packages can use C at first.

## How

- **A version** is `Instance { piece: PieceId, args: ArgsId }`, two numbers and `Copy`. Lists of types are stored once.
- **A body is read once.** What does not depend on a parameter is answered once, as now. The rest is kept as a question with the
  parameters in it: a method, an operator, a drop, a conversion.
- **Start:** each function without parameters. A step to a function with parameters names the version, with the types at that
  place. A new version gets its questions with the types put in. Equal questions are answered once.
- **The answer of a function without parameters** is then exact for its callees, and needs no list of all callers.
- **A function with parameters, asked alone,** stays "can't tell" with the cause `parameter`. The report adds how many versions
  were found and what they reach. It is not called `clear` because the versions that ploke found are, as a version can be missing.

**Never silent:** a type at the call that is not known gives a version with a gap, for this caller. An associated type (`T::Out`) that
does not get solved is a gap. So is a chain of versions deeper than the limit of rustc (128).

## Cost: an estimate, not measured

A method lookup takes 70 to 148 microseconds (`compare-rustc --methods` on `regex-automata` and `petgraph`, `xtask` without
optimization). The versions with type arguments have 32,109 calls in `ploke` and 128,546 in `ploke-eval`, so at most about 5 and 19
seconds on one thread. Only calls that depend on a parameter are asked, and equal ones once, so it should be less. Memory: about 38,000
versions and 270,000 steps of a few numbers each, some megabytes, plus the types, which I cannot estimate.

**Brake:** if it adds more than 10 seconds or 100 MB on ploke, functions with more than 50 versions become one (B), and the report
says which.

## Order and judge

1. It needs the types of arguments and receivers at each call. Those come from lane `calls`. Before that only the list of versions
   and the filling in can be built and tested, with types that are written in the text (`keep::<L>(x)`).
2. Small programs first, judged by rustc and by running: two callers with other types, pairs of types that never meet (`(A, C)` and
   `(B, D)`), a parameter of the impl, `Self` in a default method, a constant as parameter, `T::Out` that is dropped, a closure as
   argument, one unknown caller beside a known one, a chain of versions.
3. **The binary judges the list:** a version of ours that it has and ploke has not, in code without a gap on the way, is a fault.
4. `check-reach` before and after with `--against`, and `--binary` must show no hole.

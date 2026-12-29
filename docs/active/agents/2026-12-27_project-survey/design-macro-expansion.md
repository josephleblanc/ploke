# Design: expanding macros as a pass after parsing

**Superseded 2026-12-29 by [design-macros.md](design-macros.md).** "Higher target" at the end still holds: it is what the owner agreed to. The counts hold too.

Proposal for task 10 in [RUN-2026-12-28.md](RUN-2026-12-28.md), 2026-12-28. Nothing here is built. It needs the owner's answers at the end.

## What it is for

A macro call can define items, and even modules with files of their own. Today ploke records that the call is there (`MacroCall`) and nothing of what it makes. On 12 pinned crates that is nearly all of what rustc sees and
ploke does not ([rustc-comparison.md](rustc-comparison.md)): 719 of 930 items in `reqwest`, about 2,000 of 3,605 in `syn`. A rule such as "nothing may edit this function" cannot be drawn around an item that is not in the graph.

## What is known

From the experiment of 2026-12-27 on 881 crates ([compilation-model.md](compilation-model.md), local branch `nomon/mbe-experiment`):

- Expanding only `macro_rules!` of the crate itself finds 98.9% of the files that rustc compiled, up from 90.4%. With `cfg_if!` it is 99.4%. No file was found that rustc did not compile.
- 572 of the 881 crates have nothing to expand. 735 needed one pass, and none more than four.
- In `serde_core`, the 23 traits, 600 impls and 1,682 methods matched rustc by name.
- It took about 10 ms for a typical crate, and a few seconds at worst, with everything parsed again on each pass.

Settled earlier: files are parsed alone and in parallel, and expansion comes after that (owner, 2026-12-28). Expansion inside the visitor was rejected in March, because the definition can be in another file.

## How it fits the pipeline

1. **Parse each file in parallel, as now.** Two things are added to a file's result: each `macro_rules!` as parsed rules, and the tokens of each call that stands where an item could.
2. **Walk from the target's root, as now** (`ModuleFiles`, ADR-026). The walk goes through a module in source order, because the scope of a `macro_rules!` is textual: from its definition to the end of the module, into child modules
   that come later, and out of a module only with `#[macro_use]`. A macro with `#[macro_export]` is also found by path.
3. **Expand the calls whose definition is known.** An expansion is a function of the rules and the tokens, so all calls of one pass can run in parallel. The result is parsed as items and goes through the same visitor, with the module or impl of the call as
   its place. It comes back as a small `ParsedCodeGraph`, which is merged like a file.
4. **Repeat** for calls, definitions and `mod` lines that the expansion brought. The files are already parsed, so a new `mod` line only continues the walk. A limit on depth ends it with an error, as in rustc.

`crates/ingest/ploke-mbe` already reads the rules. The experiment added the matcher and the transcriber, about 350 lines, without new dependencies.

## An item made by a macro is not the same as one in a file

Every node has one `span` today, and an edit replaces those bytes. For an item from a macro there is no such place. This must be impossible to get wrong, so it belongs in the type:

```rust
enum Origin {
    /// Written in the file, at these bytes.
    Source(Span),
    /// Made by a call at `call`, from the rules of `definition`.
    Expanded { call: Span, definition: MacroNodeId },
}
```

An edit takes a `Span` from `Source` only. For the other case the tool answers with the call and the macro to edit instead. In the database this is one more column on each item table.

- **IDs** need nothing new. An item's ID comes from its module path, kind and name, and impls are numbered for each header. The file is that of the call. If two calls make the same item twice, the check for shared IDs (F52) reports it.
- **Hygiene** can wait. In `macro_rules!` it covers local variables, labels and `$crate`, and not the names of items. `$crate` becomes the root of the crate that defines the macro.
- **Protection:** a protected item that comes from a macro is protected only if the call and the macro are too. The graph has both, so this can be a rule.

## What it leaves out

| Not expanded | Calls in 881 crates | Then |
|---|---|---|
| `macro_rules!` from another crate | 1,849 in 121 crates | Reported as now. Needs the source of the dependency (question 2) |
| Procedural macros | 327 | Reported. ploke does not run them |
| `#[derive]` | not counted | The attribute is on the item. Built-in derives could become impl nodes later: 1,380 items on the 12 crates |
| Macros in function bodies | not counted | Not needed for items. The [call graph](design-call-graph.md) needs some of them |

## Order of work, and how each step is checked

1. Matcher and transcriber into `ploke-mbe`, with rustc as the judge: tests compare with saved expansions of small macros.
2. Scope of definitions in the walk. Check: each call of a local macro finds the definition that rustc uses.
3. `Origin` on the nodes and in the database, before any expanded item exists. Check: no change in the graph; edits only accept `Source`.
4. Expansion of items. Check: `compare-rustc` shows less missing and nothing more extra; the 936 packages lose nothing.
5. Expansion of `mod` lines. Check: files against rustc's own list, as in the experiment.

## Correction, 2026-12-29: much of it is written in the file

The section on `Origin` treats every item from a macro as having no place in a file. That is wrong for calls that wrap ordinary code. Counted by reading the source, without expanding:

| Crate | Calls of its own macros, where an item can stand | Their content is plain items | Items written there | Of them `mod name;` |
|---|---:|---:|---:|---:|
| tokio 1.52.3 | 359 | 291 | 689 | 180 |
| syn 2.0.100 | 229 | 163 | 163 | 0 |
| reqwest 0.13.3 | 8 | 6 | 17 | 13 |
| serde_core 1.0.228 | 121 | 0 | 0 | 0 |

"Plain items" means that the content parses as items; whether the macro passes them on unchanged was not checked. So three cases, not two:

- **Written in the call** (`cfg_rt! { pub fn spawn() {} }`): the item has bytes in the file. It can be shown, embedded and edited like any other.
- **Made by the macro** (`int_to_int!(i8: visit_i8)` in `serde_core`): no bytes of its own. It points to the call and the macro.
- **Mixed**: a written struct with an impl made next to it, or a made function with a written body. Each item is judged by itself; an item is editable only if all of its tokens come from one unbroken piece of the call.

To check before building: that positions survive matching and transcribing. `proc_macro2` keeps its source map per thread, and files are parsed on several.

`pin_project!` (dependency `pin-project-lite`) wraps structs in tokio (40 calls), hyper (15) and reqwest (9). Those structs are not in the graph today, and need question 2.

Not solved by macros at all: `rustix` misses about 400 items because of `cfg`s that its build script sets.

## Questions for the owner

1. **A call that is not expanded may hide a module.** Should the crate then be refused, or stored with the gap reported? Refusing would hit about 34 of 881 crates (an estimate from the text). Recommended: refuse in runs that protect code, report elsewhere.
2. **Macros of dependencies.** May ploke read the source that Cargo has already downloaded, to expand `cfg_if!` and others? It would be the first time that one package's graph depends on another package's files.
3. **Search.** Should expanded items be embedded and shown as results? They are real, but their text is not in any file. Recommended: in the graph and in lookups, and not in the search index at first.
4. **`Origin` changes every item table.** Is that acceptable in one step, with test databases made again?

## Higher target, 2026-12-29 (agreed by the owner the same day)

**Done means:** on the 12 pinned crates every item that rustc sees is in the graph, or is named with its cause, and that list holds no `macro_rules!`. In the first comparison rustc had 13,595 items and ploke 7,701; 1,380 were derived
and 4,578 missing. Then the same for all downloaded packages.

Counted on 1,174 packages (without the generated `windows*`, `winapi*`, `web-sys`, `js-sys`), calls outside function bodies, matched by name only:

| Macro | Calls |
|---|---:|
| `macro_rules!` of the package itself | 30,803 |
| `macro_rules!` of another package that is on disk | 19,339 |
| Built into Rust | 895 |
| No `macro_rules!` found | 559 (1.1%) |

Derives that are not built in: 2,913 with 48 names. `Serialize`, `Deserialize` and `Error` are 2,331 of them (80%).

1. **Dependencies are parsed as packages of their own**, once for each locked version, marked as dependency and not editable. Their macros come with that, and links can cross packages. Limits on low-level calls such as spawning a process need
   this too. It ends the deferral in ADR-003 (owner, 2026-12-29).
2. **A `macro_rules!` call that is not expanded is a fault in ploke**, with a failing test, and not an accepted gap.
3. **Items made by a macro can be found**, grouped by their call so that they do not crowd the results. An edit shows every item that a change of the macro would touch.
4. **Procedural macros are never run, but the common derives are modelled:** a rule for each says which impl it makes. The derive's path must lead to the real package first, and tests compare the rule with rustc's output. All others are named as gaps.
   Built-in derives are part of the first version.
5. **Macros in function bodies are expanded too**, as the call graph needs them.
6. **Build scripts are never run, but their last result is read** if Cargo has left it on disk (`rustix`, `anyhow`, `thiserror`). Open: how to tell that it is current.

# Review of the edit-surface drafts, claim by claim

2027-01-01. Beside [edit-surface.typ](edit-surface.typ) ([PDF](edit-surface.pdf)), which says the ideas without the old notation. Reviewed:
the drafts below `docs/workflow/evalnomicon/` and the module comments of `ploke-eval`. Line numbers are those of `7b3d38513`.

**In short.** Most of the symbols rename something simple, and most formulas are definitions. Two claims do build on each other: the
induction over generations, and "the immutable text is unchanged". The induction is valid for what it says, the *hash* of a package. It was
read as if it said that the *rules* stay the same. That step is missing in all drafts, and ten small programs below show that it is false.

Verdicts: **right**; **renames** (right, and a word would do); **vague**; **unused** (no later claim needs it); **wrong**; **outdated** (the design changed).

## `drafts/formal/edit-surface.md`

| Line | Claim | Verdict | Reason |
|---|---|---|---|
| 4 | The graph of one exact artifact has nodes, edges and places in files | Right, edges unused | "The graph belongs to one exact source tree" is needed. No rule here uses the edges, and they are what the safety depends on |
| 12 | Each editable node has a span | Renames | A new or a deleted node has none, so the rules cannot speak of it |
| 26 | A grant has a readable, a writable and a forbidden set | Outdated, one part unused | The code has no readable set (`edit_surface/surface.rs`, `MaterialScope`). Now one list: immutable. The rest is editable |
| 48 | A proposal is contained if it reads what is readable, writes what is writable, and writes nothing forbidden | **Wrong** as a safety rule | (1) The third part follows from the second and line 28. (2) It says nothing of new nodes. (3) An edit within the writable set can change what a forbidden node does (children 1 to 8) |
| 54 | The file still has the expected hash | Right | Also in the code. It says only that the edited *file* is fresh, not the graph |
| 60 | An edit can be applied if both hold | Renames | A definition |
| 73 to 89 | A history record has these fields; an attempt is applied or rejected | Renames; the second is right | A Rust `enum`, and it exists |
| 99 to 152 | A record is not evidence until a rule for this decision admits it | Right, five symbols for one sentence | One gap: the last sentence says that the mechanisms of self-observation may stay editable. That is true only if the rule that admits is immutable and closed, and if no editable code made the numbers that it admits |
| 156 | "Everything else is implementation detail" | **Wrong** | Where names lead, new nodes and a stale graph are in "everything else", and the argument breaks there |
| 178 | Readable is the "context closure" of the writable set | Vague | The closure is never defined. It is not the closure that is needed either: that one starts at the *immutable* set |
| 180 | Forbidden is all below `crates/ploke-eval/` | Outdated | Nodes, not paths |
| 191 | Seven steps, with the check before the edit is applied | **Wrong** order | What counts is the graph after the edit |
| 205 | "Not a path list" | Not so in the code | What refuses an edit today is a path list (`backend/mod.rs:36`) |

## `drafts/edit-surface/model.md`

| Line | Claim | Verdict | Reason |
|---|---|---|---|
| 52 to 98 | Basic sorts and core relations | Renames | Most are used once or never |
| 101 to 104 | A proposal, a preview or a click in the UI is not authority | Right | Plain sentence, still needed |
| 115 | A surface is a relation of operator, substrate, mode and policy | Vague, unused | Nothing is concluded from it |
| 138 | There is no writable surface over the running program | Right, and too short | The state of the process matters all the same: statics, environment, current folder |
| 154 | Who may read and write what, for each role | A wish | Each process has the rights of the same user. The deny list could make it true |
| 261 | If only files are known, containment of files is enough | Outdated | |
| 272 | A graph of another artifact may be used if the hashes of the files and nodes concerned still match | **Wrong** | The same file means something else when another file changes (children 4 to 6). Correct in `design-gate.md`, 4.8: an answer counts while all the questions that it asked still have the same answers |
| 311 | Every live runtime has exactly one role and state | A rule, not a fact; unused here | A type can enforce it inside one process only |
| 427 to 433 | What is granted and what was changed are two things | Right | |
| 556 | The immutable surface is unchanged between the artifacts | Right, and the important one | It stands as one line among four. It is the only rule here that looks at the result, and it compares text only |
| 564 | A named target leads to exactly one node | Right | Kept in rule *same-text* |
| 580 to 760 | Scores, distributions, credit for patches | Unused | Not about what may be edited |
| 938 | The editor must not authorize its own writes | Right | |

## `drafts/edit-surface/proof-index.md`

| Line | Claim | Verdict | Reason |
|---|---|---|---|
| 5 | The tests *prove* something | **Wrong** word | A test shows one case. The index is useful as a list of tests |
| 48 | A test without a formal counterpart is a design smell | **Wrong** | The programs below have no counterpart in the drafts, and they are what shows the gap |
| broad surface | What touches the protected core is rejected | True for the tested case only | The tests use a mock graph and the exact span. `Area::contains` (`surface.rs:89`) asks whether a forbidden span *covers* the edit. An edit of the whole module *around* a forbidden function is then not forbidden, and it is writable. I ran these two functions copied into a small program, not the crate. The live path gives this check no forbidden spans at all |
| 778 | "Formal gap: none for the positive transition path" | **Wrong** | `backend/surface_admission.rs:120` to `:213` makes the graph and the writable area from the proposal itself, so containment always holds. The check of paths at `:56` is what works |
| apply | Applied as a whole or rejected | Right | |

## The induction: `prototype1_state/history/mod.rs:148` to `:186`, `prototype1_state/mod.rs:111`, `drafts/history/crown-authority-background.md:78`

| Claim | Verdict | Reason |
|---|---|---|
| Start: the first parent is admitted with digest D | Right as an assumption | No code compares D with an approved value. Generation 0 asks only that there is no history yet (`parent.rs:772`) |
| Step: a parent runs a child only after showing that it has D too | Right for the text of `ploke-eval`, if that code runs as written | It is compared before the build, after the commit, at the handoff and at the start of the successor. This last one is the child checking itself |
| So every descendant has D | Valid | Equality is passed on. It is about a hash |
| So the same rules hold in every descendant (said in words around it) | **Wrong** | `ploke-eval` uses eight editable packages directly. Example: `!=` on `GitCommit` at `harness_ingestion.rs:122` is defined in `ploke-records/src/ids.rs`. I found no way to use this one |
| The rule itself has to be inside the immutable surface (`history/mod.rs:230`) | Right, and not enough | Also all that the rule uses: the parser and the deny-list check |
| Programs that somebody else starts are not covered | Right | |
| A successor that runs implies that its predecessor gave up authority (`:121`) | Not shown | Only if nothing but the handoff can start a program. That needs the deny list |
| At most one ruling carrier for each lineage (`:127`) | Right inside one process | The comment says so itself: two processes can run from one artifact |

## Context documents

| Place | Claim | Verdict | Reason |
|---|---|---|---|
| `src/prototype1/edit-surface.md:10` | The artifact is immutable + mutated + ambient | **Wrong** in the code | `Cargo.toml`, `Cargo.lock`, `.cargo` and the toolchain file are in none of the three. The third is always empty (`git_worktree.rs:1021` to `:1047`) |
| same, and `mod.rs:103` | Mutated is the text of the tool descriptions | Outdated | It is the whole workspace without the forbidden paths, plus these texts (`backend/mod.rs:934`) |
| same, line 23 | What bears the policy is the code for creation, handoff and checks | Incomplete | Parser and deny-list check are missing |
| `drafts/runtime/authority.md:59`, `:72` | A runtime can do only what its role and state allow | A wish | Types guard their own functions, not `std::fs`. The deny list could make it true |
| `:91` | Children write to separate places | Right, needed | It belongs into the promises: two entry points that write and read the same file can be harmful together |
| `:109` | Shared reading does not mean shared writing | Renames | |
| `:145` | A file and a socket are the same surface | Vague | "The same" is not defined. It means: program against the interface |
| `drafts/formal/procedure-notation.md` | | Not reviewed in detail | It is about metrics and procedures. The surface drafts take only `Exec(e, x, s)` from it, which is a function call |
| `design-gate.md`, 4.4 | A protected place is a whole package | Outdated | Nodes, by decision of 2027-01-01 |

## The programs

rustc 1.101.0, edition 2024. The immutable text was one file, brought into each module with `include!`, so it is the same by construction.

| Program | Result |
|---|---|
| 1 `is_plain` returns `true` | Wrote outside of `data/` |
| 2 New `quick` beside `Name` builds it | Wrote outside |
| 3 New method writes `self.0` | Wrote outside |
| 4 New `mod std` with its own `fs::write` | No file, no error |
| 5 New `macro_rules! assert` above | Wrote outside; without it: refused |
| 6 New method with the name of the trait's | Wrote outside; without it: refused |
| 7 `-C debug-assertions=off` | Wrote outside; without it: refused |
| 8 `use std::fs::copy as write;` | Copied a file to a place that the caller chose |
| 9 `impl AsRef<str>` that answers twice differently | Wrote outside, past the `assert!` |
| 10 `save` and `run_tool` together | Ran the command that was saved |
| Generations | g0 starts g1, g1 starts g2; g0 refuses g2 |
| `==` that always says yes | Two different commits count as the same |
| `.gitignore` of ploke, new `src/router/mod.rs` | Neither `git status --untracked-files=all` nor `git ls-files` names it |

Number 8, the shortest may pass the checks decided so far: `child` calls no editable function (the changed `use` line would have to count as one), and `save` has the same text in both:

```rust
mod approved { use std::fs::write;         include!("save.rs"); }
mod child    { use std::fs::copy as write; include!("save.rs"); }

// save.rs
pub fn save(name: &str, text: &str) {
    assert!(!name.contains('/') && !name.contains(".."));
    write(format!("data/{name}"), text).unwrap();
}

child::save("ok.txt", "eight.txt");   // copies data/ok.txt to eight.txt
```

## Not checked

- I ran no build or test of ploke and not the loop. What the code does is read, not tried.
- Whether an agent in the loop can really place a file below an ignored folder.
- The test names and line numbers inside the proof index, and its claims on request receipts.
- `harness-adapter-plan.md`, `tui-approve-deny-pipeline.md` and `pipeline-function-index.md`.

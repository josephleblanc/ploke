# From Rust to our design: names

The owner of ploke wants to know if our design for names is complete and as precise as rustc. Until now we started from our design and looked for a source that fits. That always finds something, and it feels like skimming, because it is. **This time you start from Rust, go through all of it, and ask of each rule what our design does with it.** Thoroughness is the point of this task, not speed. A smaller part that was really read is worth more than a full table with guesses: if you cannot do all of it with care, stop at a clean border, say where, and leave the rest marked as open.

ploke reads Rust source without compiling it into a graph of items, types and calls. A check then says if a function can reach a forbidden one. The worst mistake is a wrong name that looks certain: then the check judges another function than the one that runs. "Can't tell" is safe, but useless.

## The material: read all of it, in full, in this order

Everything is for Rust 1.101.0, the version that we use. `ref` is `/tmp/claude-1000/s/148249410440/scratchpad/ref`.

1. **The Reference** (`ref/reference-1.101/src/`): `names.md`, `names/namespaces.md`, `names/scopes.md`, `names/preludes.md`, `names/name-resolution.md`, `paths.md`, `items/modules.md`, `items/extern-crates.md`, `items/use-declarations.md`, `visibility-and-privacy.md`, `expressions/path-expr.md`, `patterns.md`. About 40,000 tokens.
2. **The rustc dev guide:** `ref/rust/src/doc/rustc-dev-guide/src/name-resolution.md`. **RFC 1560:** `ref/rfcs/text/1560-name-resolution.md`.
3. **rustc's name resolution** (`ref/rust-1.101/compiler/rustc_resolve/src/`): `lib.rs`, `def_collector.rs`, `build_reduced_graph.rs`, `imports.rs`, `ident.rs`, `macros.rs`, `late.rs`, `late/lang_items.rs`, `late/weak_lang_items.rs`, `effective_visibilities.rs`. About 190,000 to 230,000 tokens. Left out on purpose, because they only write error texts or serve rustdoc: `diagnostics/`, `late/diagnostics.rs`, `check_unused.rs`, `rustdoc.rs`. If one of the files above calls into them for a *decision*, read that part too and say so.
4. **Only then our design**, in `docs/active/agents/2026-12-27_project-survey/` of your worktree: `design-names.md` and `design-items-in-code.md`. Not their reviews in `reviews/` before your table is finished: they would lead your eyes. Afterwards compare, and say what they had that you missed.

Read files with the Read tool in pieces, to the last line, and keep it all in context: no summaries by others, no sub-agents, no searching for keywords in place of reading. Before you open our design, write down for yourself (`notes.md` in the folder below) what the rules for names have to be.

## The table

`/tmp/claude-1000/s/148249410440/scratchpad/audit-names/inventory.tsv` has one line for each numbered rule of the Reference (342, `R`) and each function in those rustc files (511, `F`). It was made by a script. Write `table.tsv` beside it, with **one line for each line of the inventory**, separated by tabs, no tab or line break inside a field:

| Column | Content |
|---|---|
| 1 `id` | exactly as in the inventory, column 2 |
| 2 `verdict` | one of the words below |
| 3 `source quote` | the words of the rule, or the line of code that decides, copied exactly from the file. For a function that decides nothing: its first line |
| 4 `design quote` | the words of our page that deal with it, copied exactly, with the file name and `: ` before it. Empty for `missing`, `heading`, `not ours` and `helper` |
| 5 `what` | one or two sentences of your own: what the rule says, and what our design does with it |
| 6 `program` | name of the program in `programs/`, if one belongs to it |

Verdicts:
- `same`: our design has this rule and means the same. Only if you can quote it. "It follows from the general rule" is `implied`.
- `implied`: no sentence of ours names it, but a rule of ours gives the same result. Quote that rule and say how it follows.
- `departs`: our design does something else. Say what, whether the page gives a reason, and what can go wrong.
- `open`: our design says "can't tell" here, on purpose.
- `missing`: our design says nothing, and it can change which item a name means.
- `not ours`: it cannot change which item a name means in code that compiles (only an error message, a lint, speed). Say why. When in doubt it is `missing`.
- `heading`: a rule of the Reference that only holds other rules.
- `helper`: a function that only does a part of another one; name that one. It must exist and have a verdict of its own.

One id can only have one line. If a function decides several things, take the most serious verdict and name each thing in column 5.

## Programs

For every `departs`, every `missing`, and every place where the text is vague, contradicts the code or calls itself a placeholder: a small program that shows which item rustc really takes. Two functions of the same name that print different words are usually enough. Write them to `programs/<name>.rs` (or a folder with `run.sh` for several packages), run them with `~/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/rustc` (small programs are fine here, one at a time) and put what they printed into `programs/<name>.out`. Do not write what a program "would" print.
For each of these also look at what ploke's *code* does (`crates/ingest/syn_parser/src/resolve/` and the parts of `crates/ingest/syn_parser/src/parser/` for module trees; branch `wren/merged`), with file and line. The code can be right where the page is silent. Read, not run: say so. `cargo` is refused on this machine.

## Second check: rustc's own tests

`ref/rust-1.101/tests/ui/` has `imports/`, `resolve/`, `use/`, `privacy/`, `modules/`, `hygiene/`, `shadowed/`: about 1,100 small programs. Those that compile (`//@ check-pass`, `build-pass`, `run-pass`) each show a case that somebody once found important. When the table is done, go through all of these passing ones, and list in `tests.md` each that shows something your table has no line for. That is how we see what the numbered rules and you have missed.

## Check yourself

`REF=/tmp/claude-1000/s/148249410440/scratchpad/ref perl /tmp/claude-1000/s/148249410440/scratchpad/audit-names/check.pl` compares the table with the inventory and looks up every quote in its file. It has to end with 0 problems. It cannot tell if an answer is *right*. Another agent will check that afterwards with the same material, and the owner will read the result.

## The report

`report.md` in the same folder, at most 200 lines, in plain English with short sentences: the owner reads on a phone.
1. The counts by verdict.
2. Each `departs` and `missing` that can give a wrong name, the most dangerous first: the rule, a small example, what rustc printed, what our page says, what ploke's code does as read, and the *general* rule that would cover it (no exception for a single case).
3. Where the Reference and rustc do not agree, or the Reference is silent.
4. What in the design is right but nowhere explained.
5. What you did **not** read or not check. Exactly, by file and line. If you read everything, say that. Never write that you read something in full if you did not.

Answer in at most 40 lines with the same order. Change nothing in the repository. Everything you write goes into `/tmp/claude-1000/s/148249410440/scratchpad/audit-names/`.

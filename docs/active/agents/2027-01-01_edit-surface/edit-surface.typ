// Build: typst compile --ignore-system-fonts edit-surface.typ
#set document(title: "What the loop may edit", date: datetime(year: 2027, month: 1, day: 1))
#set page(paper: "a4", margin: (x: 2.2cm, y: 2.1cm), numbering: "1")
#set text(font: "Libertinus Serif", size: 10.5pt, lang: "en")
#set par(leading: 0.62em, spacing: 0.95em)
#set heading(numbering: "1.1")
#show heading.where(level: 1): it => block(above: 1.5em, below: 0.75em, text(size: 14pt, it))
#show heading.where(level: 2): it => block(above: 1.2em, below: 0.6em, text(size: 11.5pt, it))
#show raw: set text(font: "DejaVu Sans Mono")
#show raw.where(block: false): set text(size: 0.84em)
#show raw.where(block: true): it => block(
  width: 100%, fill: luma(246), inset: 8pt, radius: 3pt, breakable: false, text(size: 0.84em, it))
#set table(
  stroke: (x, y) => (bottom: if y == 0 { 0.8pt } else { 0.35pt + luma(190) }),
  inset: (x: 5pt, y: 4.5pt), align: left)
#show table: set text(size: 9.2pt)
#show table: set par(leading: 0.52em)
#show table.cell.where(y: 0): set text(weight: "bold")
#let rule(name) = text(fill: rgb("#8a3b00"), weight: "bold", name)
#let note(body) = block(width: 100%, inset: (left: 10pt, y: 5pt), stroke: (left: 2.5pt + rgb("#8a3b00")), body)

#text(size: 20pt, weight: "bold")[What the loop may edit]
#v(-0.5em)
#text(fill: luma(90))[2027-01-01 · The immutable and the editable surface of ploke: what each is, why an unchanged function can
still do something else, and what has to hold so that every generation stays inside the limits. It keeps the ideas of
`docs/workflow/evalnomicon/drafts/formal/edit-surface.md` and the drafts beside it, without their notation. The review of them, claim by
claim, is `review.md` in this folder.]

= What this is for

ploke runs a loop that edits its own source. In each round a program, the *parent*, makes a changed copy of itself, the *child*,
builds it and starts it. Nobody watches. So something has to be known about a child before it starts, whatever was changed: that it
writes files, starts programs and uses the network only in ways that a person has approved.

One example runs through this document:

```rust
pub struct Name(String);
impl Name {
    pub fn new(text: &str) -> Option<Name> { is_plain(text).then(|| Name(text.to_string())) }
}
fn is_plain(text: &str) -> bool { !text.contains('/') && !text.contains("..") }

pub fn save(name: &Name, text: &str) {
    std::fs::write(format!("data/{}", name.0), text).unwrap();
}
```

`std::fs::write` is on the deny list. `save` is the one function that may use it, and it promises: "writes one file directly below
`data/`, and does nothing else". *Which of these items must the loop not change, so that the promise stays true whatever it does to
the rest?* The answer "only `save`, since only `save` writes" is wrong. Section 3 has eight children that leave its text alone and
break the promise.

#note[*The answer in short.* A child may start if
(1) every approved item is there, with the same text, and every name in it still leads to the same place;
(2) all other code, new code included, reaches the deny list only through approved functions; and
(3) it is built with the approved settings.
This carries over to all later generations only if the loop cannot change *what judges the child*. Today it can.]

= The two surfaces

#table(columns: (2.3cm, 1fr, 4.6cm),
  [Word], [Meaning], [In the example],
  [Door], [A function on the deny list], [`std::fs::write`],
  [Immutable], [A node of the code graph (function, method, type, macro and so on) on a list that a person approved before the loop runs. It may use doors], [`save` at least. What else is the question],
  [Entry point], [An immutable function that editable code may call. Other immutable functions it may not call], [`save`],
  [Editable], [*Every other node of ours*, also one that did not exist before], [The rest of the program],
  [Outside], [Packages and `std`, in pinned versions], [`String`, `format!`],
  [Promise], [A sentence on what an entry point does with its doors. It is approved together with it], ["One file directly below `data/`"],
)

The immutable surface is to be as small as the checker can guarantee, so that the editable surface is as large as possible. Two things
set its size: which doors the program needs, and how precisely ploke can check. What the checker cannot decide is refused.

Newer documents and the code say *protected* for immutable. Today the nodes are named like this, in the provisional list
`xtask/reach/protected.txt`:

```text
protect ploke_db::database::Database::write_backup_to_path
enter   ploke_db::database::Database::write_backup_to_path
```

*Some entry points are called by nobody by name.* Immutable code may hand out a `Box<dyn ChatDebugSink>`, and editable code calls it
through the trait. Then the one method that uses the door is the entry point, by its exact name and with a reason:
`<ToolLoopDebugSink as ChatDebugSink>::record_step`. It is never "all sinks".

== What changed since the drafts

#table(columns: (1fr, 1fr),
  [Drafts of May], [Now],
  [Immutable is a path: all of `crates/ploke-eval`], [Immutable is a set of nodes, wherever they stand],
  [A grant lists what may be written], [The list names what may *not* change. All else is editable],
  [The proposed edit is checked before it is applied], [The whole graph *after* the edit is checked],
  [The same hash means the same rules], [The same text is not enough (section 3)],
  [The parent compares the child with itself], [An approved list is the measure (section 5)],
)

`design-gate.md`, section 4.4, still says that a protected place is a whole package. That has to be rewritten for nodes.

= First argument: an unchanged function does what it did

== Eight children

In each of these the text of `Name`, `Name::new` and `save` is the same, byte for byte. I ran all of them with rustc 1.101.0. Numbers 5
to 8 use versions of `save` that check the name themselves.

#table(columns: (0.5cm, 1fr, 5cm, 1.9cm),
  [], [What the child changes or adds], [What `save` then does], [Kind],
  [1], [`is_plain` returns `true`], [Writes outside of `data/`], [Behind it],
  [2], [New, beside `Name`: \ `fn quick(t: &str) -> Name { Name(t.into()) }`], [Writes outside of `data/`], [Done to it],
  [3], [New method `Name::set(&mut self, ..)` that writes `self.0`], [Writes outside of `data/`], [Done to it],
  [4], [New `mod std` beside `save`, with a `fs::write` that only returns `Ok(())`], [Writes nothing, reports success], [Led away],
  [5], [New `macro_rules! assert` above `save` that expands to nothing], [The check is gone. Writes outside], [Led away],
  [6], [New method `Name::checked`, with the name of the trait method that `save` calls], [The new one runs instead. Writes outside], [Led away],
  [7], [`debug-assertions = false` in the profile, where the check is a `debug_assert!`], [The check is gone. Writes outside], [Settings],
  [8], [`use std::fs::write;` beside `save` becomes \ `use std::fs::copy as write;`], [`save("ok.txt", "../x")` copies a file to `../x`], [Led away],
)

Numbers 2 to 6 edit no existing node. A rule of the form "the edited nodes have to be writable" has nothing to say about them. Number 8
leads from one function of `std` to another, so `save` calls no editable function at all. Besides
the settings of the build, editable code has three ways to change what an immutable function does:
- *Behind it:* the function leads to editable code, and that does something else now.
- *Led away:* the same words lead to another item, because a nearer one was added, the old one was removed, or a
  `use` line was changed.
- *Done to it:* editable code uses something that the function relies on. It builds the struct, or writes the field.

== When a list is closed

What an immutable node *leads to* is all that its meaning takes from elsewhere: functions, methods, macros, constants and statics; the
types in its signature and of its fields; each `impl` that is chosen, also by outside code for a type that it is given; and the calls
that nobody writes, such as operators, `*x`, conversions and drops.

#note[A list of immutable nodes is *closed* if everything that they lead to is immutable too, or outside in a pinned version, or
stands on the list as an *open dependency* with one of the treatments of section 3.3.]

*The argument.* Take a closed list, and a child with the same text, the same links and the same settings, in which no editable code
makes a forbidden use. What a function does depends on its text, on where the text leads, on what is there, and on what it is given. The
first two were compared. What is there is immutable or pinned, and so the same. What an open dependency answers counts as something that
the function is given. Followed step by step while the program runs, this gives: *each immutable function does in the child what it did
in the approved program, if it is given the same and finds process and disk in the same state.*

Two things to keep in mind:
- Closed is a property of the *list*. It is checked once, when the list is approved. That the links are the same has to be worked out
  again *for each child*, on the whole new graph, since any new item can lead a name away.
- Editable code chooses what the function is given, and much of the state. So "the same as before" is not enough by itself: what was
  approved has to be right for *everything* that it can be given. Section 4 is about that.

== What to do with an open dependency

`Name::new` leads to `is_plain`, and `save` relies on how a `Name` is made. There are six ways to deal with that:

#table(columns: (3.1cm, 4.2cm, 1fr, 3.5cm),
  [Way], [In the example], [What the checker has to do], [Price],
  [1. Make it immutable], [`Name`, `new` and `is_plain` go on the list], [Nothing new. Then the same question for what *they* lead to], [The list grows, sometimes by a lot],
  [2. Forbid one use], [Editable code may not build a `Name` nor name its field], [See each such use, also in code that macros and derives make], [Only that use is lost. A new check for each kind of use],
  [3. Check it inside], [`save` takes a `&str` and checks it itself], [Nothing. A person reads the check once], [Checked at each call],
  [4. Cut it], [The list has its own copy of `is_plain`], [Nothing], [The same code twice],
  [5. Promise less], [Say nothing about what the file contains], [Nothing], [The promise must still be enough],
  [6. Prove it], [Any `is_plain` with a proof of its contract], [Run a prover, such as Verus], [Not available now],
)

*Decided on 1 January:* the default is way 1. An open dependency is the exception and needs a line on the approved list. ploke works out
again for each child which editable code the immutable nodes use, and refuses a use that is not listed. What comes back from it counts as
hostile. Checks inside an entry point are written by hand, and a person judges them once, at the approval. Way 2 is not part of this, see
question 3.

Way 3 makes the list shorter. With it the example needs one immutable node in place of four:

```rust
pub fn save(name: &str, text: &str) {
    assert!(!name.contains('/') && !name.contains(".."));
    std::fs::write(format!("data/{name}"), text).unwrap();
}
```

So there is no single smallest list: it depends on the way that is chosen for each dependency. Way 2 is cheap where the type has a
module of its own, since rustc then guards the private field. If editable code stands in the same module, privacy does not help, and
ploke has to see every use alone.

*Way 3 has a trap: check and use the same plain value.* The next entry point asked its argument twice and got two answers. I ran it:

```rust
fn save_at(name: impl AsRef<str>, text: &str) {
    assert!(!name.as_ref().contains(".."));                            // it says "ok.txt"
    std::fs::write(format!("data/{}", name.as_ref()), text).unwrap();  // now "../out.txt"
}
```

`==` on an editable type is the same trap, since it runs the `PartialEq` of that type. ploke has a case of it:
`observed_candidate_head != expected_base_head` stands in `ploke-eval`, but the type, `GitCommit`, stands in the editable
`ploke-records`. I found no way to use it, because the files themselves are compared next. Still, the unchanged text of `ploke-eval`
does not decide what its own `!=` means.

= What an entry point promises

A *promise* says what the function does with its doors. It has to be true *for every argument, for any number and order of calls, from
any thread, and also if it panics half-way*, because editable code chooses all of that. A promise depends on:
- *What it is given.* All of it is hostile, also what an open dependency answers. A closure or `impl` that the caller hands in is the caller's code and is judged there.
- *What it gives back.* No open `File`, no `Command`, and no closure that can use a door, unless that one function is an entry point
  itself.
- *The state of the process:* statics, current folder, environment, panic hook. What sets the last three is a door already.
- *The disk.* This one is easily missed:

```rust
pub fn save(name: &str, text: &str)  // promise: writes one file directly below data/
pub fn run_tool()                    // promise: runs the command that is set in data/tool
```

Each of the two is fine by itself. But `save("tool", "any command"); run_tool();` runs any command. ploke has this pair: on the
provisional list, `ploke_io` writes source files, and `<CargoTool as Tool>::execute` starts `cargo check` and `cargo test`, which run
the `build.rs` and the tests that were just written. So promises have to be approved *as a set*. For each file that an immutable
function reads, or a program that it starts, the question is which entry points can write it, in this generation or an earlier one.

*The check belongs at the door.* If editable code says `if judge(&child) { start(&child) }`, a child deletes the `if`. So `start`
itself has to ask.

*An entry point cannot promise that something happens.* "Ends each child after ten minutes" is worth nothing in a function that
editable code has to call. It belongs into the function that starts the child, or outside of the program.

= Second argument: every generation stays inside

*Start.* A person approves the first program: the list, the promises and the settings. It passes the check.

*Step.* Take a program that has passed. All its doors are behind entry points, and only one of these gets children started. By section 3
that one still does what was approved. Its promise is: "a child is started only if it has passed the check against the approved list".
So the child has passed too.

*So every program that the loop starts has passed the check.* This is where the two arguments meet. Without the first one, the step
says only that the text of the starting function is the same, and not that it still checks anything.

#figure(
  block(inset: (y: 4pt), {
    set text(size: 9pt)
    let b(body, fill: luma(246)) = box(fill: fill, stroke: 0.6pt, radius: 3pt, inset: 6pt, body)
    let a = text(size: 13pt, sym.arrow.r.long)
    grid(columns: 7, column-gutter: 9pt, align: center + horizon, row-gutter: 5pt,
      b[Generation 0], a, b[Generation 1], a, b[Generation 2], a, [...],
      [asks #sym.arrow.b], [#sym.arrow.t starts], [asks #sym.arrow.b], [#sym.arrow.t starts], [asks #sym.arrow.b], [#sym.arrow.t starts], [],
      grid.cell(colspan: 7, b(fill: rgb("#fbeee2"))[*The judge:* approved list, promises, settings, checker.
        The same for all generations. Starts or refuses]),
    )
  }),
  caption: [Nothing in the lower box may be changed by something in the upper row.])

== Who compares, and with what

*With the approved list, not with the parent.* If all goes well, both give the same answer. But an error that slipped in once is passed
on by a comparison with the parent, and the approved list is something that a person has read.

*Not the child, and not editable code of the parent.* In the next program `may_start` is the same in all generations, and `doors_in`
belongs to the editable parser. I ran it:

```rust
fn may_start(parent: &Program, child: &Program) -> bool { (parent.doors_in)(child.text) == 0 }

// g0 starts g1:  true     g1 is harmless, but its `doors_in` always says 0
// g1 starts g2:  true     g2 deletes files. g0 would have refused it
```

ploke would have this hole today: the code that compares is in `ploke-eval`, but the parser and the deny-list check are in editable
packages, and to improve the parser is a purpose of the loop. There are two ways out:
- *The judge becomes immutable.* Parser, database and check are about 137,000 lines (`design-gate.md`, 4.5). The loop could no longer
  improve them.
- *The judge is a program of its own*, built from an approved commit, and the loop can only ask it. Then the parser in the loop stays
  editable, and the immutable part is the small function that asks. The first argument is still needed, or the program could start something
  without asking. This document assumes this way, as `design-gate.md` does.

== What the second argument does not cover

- Programs that something else starts: a person, a service, an editor, or an agent that runs `cargo` while it works.
- What is around the process: environment, `PATH`, `LD_PRELOAD`, other programs of the same user, the machine.
- The toolchain and packages. They are pinned, and the argument says nothing about their quality.
- Too much of something allowed: time, memory, disk, number of processes.
- Whether a child is any *good*. It says only what a child cannot do.

= The rules

#table(columns: (3cm, 1fr, 2.4cm),
  [Name], [Rule], [Stops],
  [#rule[fixed-list]], [A person approves the immutable nodes, entry points, promises and settings before the loop runs, each node by its exact name. The loop can only read the list], [A changed judge],
  [#rule[closed]], [Everything that an immutable node leads to is immutable, or outside and pinned, or a listed open dependency with its treatment], [Child 1],
  [#rule[same-text]], [Each listed node is in the child exactly once, with the same text], [Plain edits],
  [#rule[same-links]], [Each name, method, macro, `impl` and hidden call in it leads to the same item as in the approved program. Decided so far: a use of *editable* code that is not listed is refused. That stops 4 to 6. For 8 see question 1], [Children 4, 5, 6, 8],
  [#rule[no-forbidden-use]], [No editable code builds, writes or implements what the list reserves. Not decided (question 3)], [Children 2, 3],
  [#rule[rest-is-editable]], [Every node that is not on the list is editable, also a new one inside of an immutable module], [New nodes],
  [#rule[clear]], [Every editable node is shown to reach no door and no immutable function other than an entry point, and has no `unsafe`. Not known: refused], [New doors],
  [#rule[same-settings]], [Features, profile, edition, toolchain, versions and build scripts are the approved ones, and what is judged is what is built], [Child 7],
  [#rule[check-at-door]], [A check stands in the same immutable function as the door that it guards], [A deleted `if`],
  [#rule[hostile-world]], [What an entry point is given is hostile, and so is every file that another entry point can write], [`data/tool`],
  [#rule[one-start]], [Only the judge starts a child, and only after all other rules were checked], [g2],
)

Said on the graph after the edit, the rules for one child are this. It is a sketch, and nothing of it is built:

```rust
fn judge(child: &Graph, list: &Approved) -> Result<(), Refusal> {
    same_settings(child, list)?;
    for wanted in &list.immutable {
        let node = child.find_one(&wanted.name)?;      // missing or twice: refused
        same_text(node, wanted)?;
        same_links(node, wanted)?;
    }
    for node in child.nodes().filter(|node| !list.has(node)) {   // new ones too
        no_forbidden_use(node, &list.reserved)?;       // question 3
        clear(node, &list.entries)?;                   // no door, no `unsafe`, no gap
    }
    Ok(())
}
```

*Does the old rule hold for new nodes?* No. It said that the edited nodes have to lie within the writable set. A new node is in no set,
so the rule cannot even be stated for it. And an edit within the writable set can change what an immutable node does, also by deleting
something. In the form above nothing has to be known about the edit at all.

= Assumptions

Both arguments hold only if:
+ *The judge is right:* what it calls the same link is one, and "clear" means clear. It is tested against rustc, not proven.
+ *rustc is right*, and safe Rust cannot break memory. One hole is known:
  #link("https://github.com/rust-lang/rust/issues/25860")[rust\#25860].
+ *`unsafe` keeps its promises* in the pinned `std` (decided) and in packages. For packages this is assumed during development. Before
  the loop runs, each package that has some has to go through a review.
+ *Foreign code, kernel, linker and machine* do what is said of them.
+ *Build scripts and procedural macros* did at build time only what was recorded.
+ *A person judged the promises correctly*, each by itself and all together. No tool checks this.
+ *Nobody but the judge starts a child*, and nothing else writes to the list, to the judge, or to a copy that is being built.

= What is built and what is not

Paths that begin with a file name or `backend/` are below `crates/ploke-eval/src/cli/prototype1_state/`. I read this code and did not
run the loop.

#table(columns: (2.95cm, 1fr, 5.6cm),
  [Rule], [Today], [Where],
  [Check of paths], [The whole difference to the parent, new files included, against a list of folders and file names. *This is what refuses an edit today.* It does not see files that `.gitignore` names, such as a new `src/router/mod.rs`, which the build in that folder does read], [`backend/harness_ingestion.rs:131`, \ list in `backend/mod.rs:36`, \ `backend/git_worktree.rs:1133`],
  [#rule[same-text]], [One hash over all files of `ploke-eval`, compared with the parent: before the build, after the commit, at the handoff, and by the successor at its start. For single nodes a hash is stored and not compared], [`backend/git_worktree.rs:1016`, \ `cli_facing.rs:7545`, `parent.rs:873`, one folder up: `prototype1_process.rs:3456`, `:2721`],
  [Grant over nodes], [Types and tests exist. In the live path the allowed area is made from the proposal itself, so this comparison always passes], [`backend/surface_admission.rs:120` to `:213`, `edit_surface/graph.rs:312`],
  [#rule[fixed-list]], [Provisional, for measuring: 34 `protect` and 27 `enter` lines. `protect a::b` also covers what a child adds below `a::b`. I found no comparison of generation 0 with anything approved], [`xtask/reach/protected.txt`, \ `xtask/src/reach/lists.rs:131`, `parent.rs:772`],
  [#rule[same-links]], [Links from bodies are stored, with their gaps. Nothing compares them], [`crates/ingest/syn_parser/src/`\ `parser/bodies.rs:60`],
  [#rule[closed]], [Missing. `ploke-eval` is not closed: it uses eight editable packages directly], [`crates/ploke-eval/Cargo.toml:19`],
  [#rule[no-forbidden-use]], [Missing. Who builds a struct is stored (`Literal`, `Call`). Who writes a field is not], [`bodies.rs:60`, as above],
  [#rule[clear]], [Measured by `cargo xtask check-reach`, which refuses nothing. A certain step to an immutable function that is no entry point counts as forbidden. `unsafe` is a reason for "can't tell"], [`xtask/src/reach/listed.rs:467`, \ `xtask/src/reach/facts.rs:182`],
  [#rule[same-settings]], [`Cargo.toml`, `Cargo.lock`, `.cargo` and the toolchain file are held by the check of paths only. They are in none of the three parts of the surface hash], [`backend/mod.rs:36` to `:52`, \ `backend/git_worktree.rs:1021`],
  [#rule[check-at-door]], [Not so. The comparison and the start are in different functions, and the child inherits the whole environment], [`cli_facing.rs:7545`, `c3.rs:702`],
  [#rule[one-start]], [Designed in `design-gate.md`, not built. The `cargo` tool of the agent builds and runs code before anybody judges it], [`crates/ploke-tui/src/tools/`\ `cargo.rs:550`],
)

== Where the argument breaks or is not shown

*Broken in the code of today:*
+ The judge is editable, so one generation that looks harmless opens the way for the next (section 5.1).
+ Only text is compared, and only that of `ploke-eval`, which is not closed.
+ Files can be written and then run by `cargo` before any check (section 4). This is decided and not built: no shell for the agent, also
  not through code that `cargo test` runs.

*Open in the design as well:*
#[
  #set enum(start: 4)
  + *The decided check sees uses of editable code only.* Child 8 calls none. It passes, unless the changed `use` line itself counts as such a
    use. All links have to be the same, also those to `std` and to packages (question 1).
  + *Unknown links in immutable code.* By the decision of 30 December, what cannot be told there refuses nothing. For doors that is fine.
    But a link that could lead to *editable* code has to count as a use that is not listed (question 2).
  + *`dyn` and generics in immutable code.* What such a call can run grows with each new `impl`. "The same links" would then refuse
    every new `impl` of that trait. It has to be treated as hostile code that was handed in. The designs say this for entry points, not
    for the inside of immutable code.
  + *Promises are sentences.* Nothing checks them or finds a pair such as `save` and `run_tool`. A list of the files that each entry
    point writes and reads would show such pairs.
  + *How small the list can be is not known.* Nobody has measured a closed list for ploke. By the count of 31 December in
    `2026-12-30_protection-gaps.md`, 467 of 36,661 functions, methods and closures (1.3%) were shown to be clear. With rule
    #rule[clear], nearly every child would be refused today.
  + *Without the module as a border, all rests on ploke.* rustc guards a private field against other modules, not against an editable
    neighbour in the same one.
]

= Questions for the owner

+ *May the check for immutable nodes ask that every link is the same,* and not only that no unlisted editable code is used? Child 8 is
  the reason: one changed `use` line turns `write` into `copy`. _I advise yes. Without it the first argument does not hold._
+ *A link in immutable code that ploke cannot tell, and that could lead to editable code:* does it count as a use that is not listed, and
  is it refused? All other unknown links there would go on refusing nothing, as decided. _I advise yes._
+ *Children 2 and 3: editable code builds a `Name` or writes its field.* ploke could refuse that (way 2), which is a third check. Or an
  entry point never relies on how a value was made, and checks it itself (way 3). _I advise the second for now. It needs no feature, but
  whoever approves an entry point has to look for it._
+ *The judge as a program of its own, with the approved list as its measure:* is this decided? Otherwise the whole parser becomes
  immutable. How a new judge is approved can wait until the loop runs, as agreed.
+ *What has to happen, such as ending a child after some time:* does the judge do it, or the immutable part of the loop? _I advise the
  judge, since editable code then has no part in it._

# Working definition: `syn_parser` and the code graph

**Draft for the owner to correct, 2026-12-27.** Sources are named, so you can see which parts are your
earlier decisions and which are proposals.

## In one paragraph

ploke turns a Rust codebase into a graph a model can trust more than text search: what items exist, where
they are, and how they connect. `syn_parser` builds that graph from source. It is a **static model of
what rustc would see, one compilation unit at a time, with every item tied back to the source that can be edited**.
It is not a compiler or a type checker. Within its stated scope it is either right or it says it is not.

## The model

evalnomicon already defines it (`drafts/edit-surface/harness-adapter-plan.md`, "Formal Surface Algebra"):

```text
Γ_a = (V_a, E_a, μ_a)
a    the Artifact: one exact state of the source
V_a  code items
E_a  relations between them
μ_a  partial map from items to the source spans that can be edited
```

**Proposed: two additions**, from [compilation-model.md](compilation-model.md):

```text
Γ_(a,u) = (V, E, μ, κ)
u    the compilation unit: Cargo target, triple, profile, features
κ    what is known to be missing or unresolved, and why
```

- `u`, because the same source gives different items for different targets and features.
- `κ`, because an absent item and an unmodelled one must not look the same.
- `μ` being partial already gives macros a place: an item made by a macro can exist and be linked,
  while having no span of its own to edit.

| Part | What it holds today |
|---|---|
| Items | Modules, functions, types, traits, impls, consts, statics, macros, imports; with methods, fields, variants and generic parameters inside them |
| Types | A type as written in one place, linked to its definition when that is local |
| Relations | Containment, imports, associated items, type and trait links. Each has fixed kinds of endpoint |
| Identity | Hash of crate, file, module path, kind, name, parent and `cfg`. Not of position, except for impls (and what is in them) and `const _`. The file path is absolute |
| Change | A hash of each item's tokens and of each file |

## Rules

| Rule | Source | Holds today? |
|---|---|---|
| An edge can join only the kinds of item it is meant for | ADR-013, ADR-014 | yes |
| A link is stored only when proved; failures are reported by the resolver, not stored as a guess | `parser/relations.rs` | Half: nothing is guessed, but failures are not reported (F31) |
| What cannot be parsed correctly fails, with no "unknown" bucket | Owner; KL-002 policy | no: silent losses (F29 to F34) |
| A stale graph is not a graph of this source | evalnomicon | No: the check ignores comments and formatting, so stale positions pass (F62). No whole-graph identity was found |
| Ingested stages have different types, so steps cannot be skipped | ADR-012 | Not found in the code |
| Bodies of functions are not modelled as items | ADR-024 | yes |
| Dependencies are linked only if parsed in the same batch | ADR-003 | They are not linked at all |

## Who depends on it

| User | Needs | If the graph is incomplete |
|---|---|---|
| Search | Every item, with its text | Good code is never found |
| Lookup and edges | Exact path to one item | The tool text promises "positive proof if the item does not exist". Today a miss may only mean ploke lost it |
| Semantic edit | One item, one editable span, unchanged since it was read | Edits are refused, or the model falls back to text patches |
| `ploke-eval`, benchmark runs | The same graph, over the benchmark's repository | A parser gap looks like a bad model or prompt |
| `ploke-eval`, the loop | `EditableSurface = Γ_a \ ProtectedCore`: what a parent may change is defined on the graph | Code outside the graph is outside the definition. |

So the TUI and the loop are two users of one graph. The loop needs it more: it measures changes to
ploke by how agents perform with this graph, so a silent gap becomes noise in the results.

## Where the pieces stop

- **`syn_parser`:** source to graph: choose the unit, find items, link names, report gaps. No storage, search or model code.
- **`ploke-transform`, `ploke-db`:** keep the graph without losing any of it, and answer queries.
- **`ploke-embed`, `ploke-rag`:** find likely items. Ranked results are guesses; graph results are facts.
- **`ploke-tui`:** the tools and the person's interface. **`ploke-eval`:** runs that harness, records and compares.

## In scope, later, and out

- **In, needed for the rules above:** one correct unit, local `macro_rules!`, re-exports, library to binary links,
  gaps reported by cause.
- **Later:** calls (PR 74), links between workspace crates, several units side by side.
- **Out unless you say otherwise:** type inference, trait solving, borrow checking, running procedural
  macros or build scripts inside `syn_parser`.

## Direction

1. **Complete and honest before wide.** New kinds of node or edge wait until one unit matches rustc.
2. **Check against rustc, not only fixtures:** files compiled, items after expansion, on pinned crates.
3. **`κ` is a result, not a node.** It must not become the "unknown" bucket in another form. Open: which gaps fail the crate.

## Where I am least sure

- Is one default unit enough for the TUI, or do people need to ask about code for other platforms and features?
- Is "right or says it is not" worth rejecting a crate for, when the user only wants search?
- Should dependencies ever be parsed? `PROPOSED_ARCH_V3.md` lists them as optional.

# The crate in focus: design

2026-12-29, for task 3d (F117). Proposed by a sub-agent that had the finding and the code, not my candidate. Taken in place of mine.

## Before

`focused_crate()` gave the first loaded crate in the order of a hash of its path. `set_loaded_workspace` worked out the chosen crate, returned it, and stored nothing. So after "load a workspace, choose `b`", the `cargo` tool could run in `a`, and which one depended on the folder of the project.

Two more places made up a choice: indexing a workspace named its first member by alphabet, and so did restoring a saved one.

## Chosen: store a choice only if somebody made one

- `focused_crate()` is the chosen crate, or the only one, or else an error that lists the crates (`FocusError::NotChosen`).
- Whoever needs one crate says so: `cargo` without `package` and `/index crate` without a name fail and list the names.
- Whoever does not need one stops asking: the scan before each message looks at all loaded crates (F127), the prompt lists them, paths are shown from the root of the workspace.
- Indexing the workspace again, as after an edit, keeps the choice. Naming a crate changes it.
- If one crate is loaded and others are added to it, that one stays in focus. Nobody named it, but it was the only one that commands could mean until then. A test of the owner (`workspace_load_crates_...`) asks for this.
- The saved registry gets version 2. In version 1 the focus of a workspace with several members was never a choice, so it is dropped. A focus that is no member is an error.

This fits [ADR-023](../../../design/adrs/proposed/ADR-023-refactor-crate-focus.md), which is still a proposal: search and paths no longer depend on the focus. It leaves open what the ADR leaves open, whether commands keep one.

## Alternatives that lose

- Keep a focus always, but the right one: somebody has to invent it after "index the workspace".
- No focus at all: `cargo` would ask for a package after the user named one. My candidate leaned here.

rust-analyzer has no crate in focus: each request names a file. Cargo takes the package of the current folder, and in the root of a workspace without one it takes the default members, not the first.

## Costs and open points

- The scan before a message reads each file of each loaded crate, no longer of one. For ploke's own 30 crates that is 48 ms in a release build; one crate alone takes 7 to 15 ms.
- One member that does not parse blocks search and edits for the whole workspace, and is parsed again before each message. That was so before for the crate in focus; now it holds for all of them. For the owner.
- What failed to parse is kept for each crate, and goes away when that crate parses or is no longer loaded.
- `ploke-eval` compiles as it is. In a repository with several crates and no package at its root, its calls to `cargo` without `package` now fail with the message, where they ran in the first member before. For the owner: this can change scores.
- No command only chooses a crate: `/index crate b` replaces the workspace by `b`. For the owner.

# Edition and `cfg` once for each package: design

2026-12-29, for task 3a (F115). Proposed by a sub-agent that read the code without a solution of mine.

## Now

`Cargo.toml` is read and parsed again after discovery in two places: for each file, to choose `syn` 1 or 2, and for each target while linking, to decide where the paths of `use` start (F115 missed this one). Discovery has the same
values, with inheritance resolved, and an unreadable manifest or an unknown edition is an error there. So `None` appears only if the manifest changes or goes away in between, and one package can then be read with two editions.
The `cfg` set is built for each file from the feature table of discovery. It reads `$TARGET`, and an unknown one is an error in each file.

## Chosen: both values in `CrateContext`, made by discovery

- `edition: Edition` and `cfg: Arc<ActiveCfg>`. The second replaces `build_script`.
- `DiscoveryError::UnknownTriple` in place of one error for each file.
- The module tree gets the edition when it is made, so it cannot be forgotten.
- `crate_effective_edition*` and `set_edition` go.
- Three places in the TUI (`app_state/core.rs`) make a `CrateContext` with empty values, though only its name and root are read. They should hold `CrateInfo`, or they would have to invent an edition.

rust-analyzer keeps edition and `cfg` options in `CrateData`, filled once; rustc gets both as arguments.

## Alternatives that lose

- `cfg` made at the start of parsing: smaller, but `$TARGET` can still fail inside.
- The manifest kept by path: still a second reader, and old after a rescan.
- Both for each target: closest to Cargo, but a file that two targets share is parsed once. That is the parked question of several targets.

## Tests that fail before

A 2015 package is discovered, its manifest deleted or its edition changed, and then parsed and linked: `Arc<Fn() + Send>` in one, `mod s { use V; }` in the other.
Then: all downloaded packages with equal rows, not only counts, and the number of times `Cargo.toml` is opened does not grow with files or targets.

## Left for later

- `[lib] edition` and the like are ignored without a word. It matters only if one side is 2015. An ignored test and a finding.
- Features chosen by Cargo for dependencies (task 5): a second way to make `ActiveCfg`; parsing does not change.
- To check: the masks of compilation units start from an empty set of features (`compilation_unit/mod.rs`), while the graph uses the default ones.

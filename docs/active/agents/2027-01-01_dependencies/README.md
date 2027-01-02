# Dependencies of ploke: who stands behind them, and what to decide

Date: 2027-01-01. Lock file and `Cargo.toml` files unchanged; this is a report, not a change.
Everything below was read from files or printed by a script in `scripts/` (`scripts/make.sh` runs the whole chain);
`packages.tsv` has one row per outside package and version of the lock file (928 rows) with every fact used here.
Where something is a judgement rather than a measurement, it says so.

Words: **built** = compiled on this machine by `cargo check --workspace --tests` (x86_64 Linux): the groups
program, build, tool and test. **Review** = a full audit or a chain of delta audits of the exact version in one of the
nine public cargo-vet registries. **Wildcard** = an audit of a publisher, not of code. Numbers of `unsafe` are what
the compiler saw (`unsafe_code` lint, forced to warn), not a text count.

---

## 0. Decisions, in order of what they buy

| # | Decision | Packages that go or change | `unsafe` compiled that goes | Why it is first |
|---|---|---|---|---|---|
| 1 | **TLS: `reqwest` with `default-features = false, features = ["rustls-tls", "json", "charset", "http2"]` instead of the default `native-tls`** | 9 packages leave the program, native-tls included (openssl, openssl-sys, openssl-probe, openssl-macros, foreign-types, foreign-types-shared, vcpkg, syn 3.0.15) | 1,759 | Nobody has audited the openssl bindings (1,564 `unsafe`, 31 extern blocks) in any registry; rustls is already in the tree for the tools. Cost: the system certificate store is replaced by webpki-roots (rustls 0.23.40 itself has 4 advisories, all with compatible fixes, 0.23.45 and 0.23.46: update it first). **Added in review:** it also brings `ring` 0.17.14 into the program, which is only in the tools today: 115 `unsafe`, 37 extern blocks, 135 C and assembly files compiled by a build script, no audit, packed from a dirty tree. So this trades unaudited bindings to the system's OpenSSL for unaudited cryptography that is compiled in. |
| 2 | **`mpatch` without its logger: a fork, a pull request, or our own patch code** | 16 packages leave the program beside it (clap, clap_builder, clap_derive, env_logger 0.11, env_filter, jiff, anyhow, anstream, clap_lex 0.7, colored 2.2, ...) | 184 | A patch library that brings a logger, a CLI parser and a date library into the program. **Corrected in review:** `similar` is no replacement. It computes differences; `mpatch` applies a patch that a model wrote, also where the lines do not match exactly (`crates/ploke-io/src/write.rs`, `validators.rs` and `rag/tools.rs` of ploke-tui). mpatch itself has 0 `unsafe`, so only what it brings is the problem. |
| 3 | **`config` with `default-features = false, features = ["toml"]`** | 18 packages leave the program (rust-ini, yaml-rust2, ron 0.8, json5, erased-serde, serde-untagged, ordered-multimap, dlv-list, const-random, tiny-keccak, ...) | 500 | ploke-tui reads `config.toml` only (`crates/ploke-tui/src/lib.rs`, `File::with_name(".../config.toml")`); erased-serde alone is 315 `unsafe`. |
| 4 | **`syntect` with `default-features = false, features = ["default-fancy"]`** | 6 packages leave the program: onig, onig_sys, yaml-rust, linked-hash-map, plist, quick-xml 0.38 (bincode stays: cozo needs it too) | 128 | The default brings Oniguruma, a C library (onig_sys: 219 extern blocks into 86 C files, compiled by a build script), the unmaintained yaml-rust and quick-xml 0.38 with an advisory that has no compatible fix. fancy-regex is in the tree, 0 `unsafe`. |
| 5 | **Update what has a compatible fix** | anyhow 1.0.100 -> 1.0.103, bytes 1.10.1 -> 1.11.1, crossbeam-epoch 0.9.18 -> 0.9.20, rand 0.8.5 -> 0.8.6 and 0.9.1 -> 0.9.3, h2 0.4.10 -> 0.4.16, rustix 1.1.2 -> 1.1.6, tokio 1.52.3 -> 1.53.3, serde_json 1.0.149 -> 1.0.157, url 2.5.7 -> 2.5.9, event-listener 5.4.1 -> 5.4.2, and in the tools memmap2 0.9.5 -> 0.9.11, rustls 0.23.40 -> 0.23.46, rustls-webpki, webpki-roots, webbrowser, zbus, zvariant; and the two yanked versions in the program (pin-project-lite 0.2.16, spin 0.9.8) | 0 | 18 packages built here have an advisory of RustSec with a fix in the same major (or same minor for 0.x). Compatible by version number only: none was built or tested, and tokio 1.53 and serde_json bring other changes too. It removes every "vulnerability" hit that can be removed. |
| 6 | **Drop second and third copies** | crossterm 0.28 (ratatui 0.29), rustix 0.38, linux-raw-sys 0.4, mio 0.8 (notify 6), getrandom 0.2, thiserror 1 (ploke-db, cozo, miette), itertools 0.12 and 0.13 (cozo, ratatui), hashbrown 0.14 with zerocopy 978 and ahash 0.8, syn 1 (198 `unsafe`, no audit) | about 2,100 | 80 names are in the built set in several versions, 91 extra copies. Every copy is its own code to trust; the copies above are there for one old dependency each. |
| 7 | **`cozo` 0.7.6: the owner looks** | nothing goes without a decision | 15 in cozo, 1,794 in the 41 packages that are there only for it (84 packages) | The database of ploke: no audit in any registry, last release 2023-12-11, 7 crates on crates.io depend on it, the packed commit has no tag, and it brings crossbeam-epoch 0.9.18 (vulnerability), chrono and chrono-tz (unmaintained), syn 1, ndarray (422 `unsafe`), five versions of hashbrown. Nothing else in the set concentrates as much unreviewed code. Alternatives are a decision for the owner (pure-Rust storage of cozo, a maintained fork, or accepting it with eyes open). |
| 8 | **`uuid` without the feature `atomic`, or bytemuck out of ploke-common** | bytemuck (620 `unsafe`), atomic (80) | 700 | bytemuck is named by ploke-common for egui, which is not in the program; in the program only uuid -> atomic needs it. |
| 9 | **`arboard` behind a feature `clipboard` (off by default), or accept it** | 10 packages, 4 with `unsafe` compiled (x11rb, moxcms, pxfm, image), 380 `unsafe`, nothing audited | 380 | The clipboard is one feature of the program; nothing of it is reviewed. |
| 10 | **Replace by std** | lazy_static (6 members, 54 lines), once_cell (66 `unsafe`), fxhash (unmaintained advisory) | 68 | LazyLock, OnceLock and the std HashMap's SipHash do the same on Rust 1.89. |

What the owner has to look at, before the decisions above: 124 packages of the program with `unsafe` compiled and no
review (7,885 `unsafe`), listed in `packages.tsv` by the column `proposal` = "owner has to look". The twenty largest
of them are 5,136 of those `unsafe`: hashbrown 0.17.1 (650), memchr (470), ndarray (422), lock_api (388),
linux-raw-sys 0.11 (340), aho-corasick (282), crossbeam-utils (226), socket2 (218), hashbrown 0.15.2 (206),
byte-slice-cast (201), syn 1.0.109 (198), encoding_rs (192), allocator-api2 (191), pxfm (186), ppv-lite86 (185),
hashbrown 0.12.3 (163), parking_lot (160), generic-array (160), syn 2.0.100 (156), moxcms (142).

The proposal column, by group:

| group | nothing to decide (no unsafe compiled, no C, no build script, no macro) | trust (reviewed) | update first | drop or replace | owner has to look |
|---|---|---|---|---|---|
| program (384) | 140 | 62 | 13 | 43 | 126 |
| build + macros (38) | 7 | 11 | 0 | 2 | 18 |
| tools (221) | 104 | 14 | 8 | 2 | 93 |
| tests (73) | 44 | 11 (a review for what tests ask; safe-to-run suffices) | 0 | 0 | 18 |

"Trust" means a review of the exact version for safe-to-deploy exists in the nine registries, with no advisory and not
yanked. It is not a proof: anyhow 1.0.100 had four reviews for safe-to-deploy and still an unsoundness advisory
(RUSTSEC-2026-0190, fixed in 1.0.103).

---

## 1. The set

928 outside packages and versions in the lock file, in five groups (`scripts/set.py`, from `cargo metadata` and 13
`cargo tree` dumps, all `--locked --offline`):

| group | what it is | packages | with `unsafe` compiled | `unsafe` compiled | C or assembly files | build scripts | proc-macros |
|---|---|---|---|---|---|---|---|
| program | what `-p ploke-tui` builds: normal and build edges, x86_64 | 384 | 210 | 16,519 | 8 | 52 | 0 |
| build | proc-macro crates and build-time tools of the workspace | 38 | 2 | 12 | 1 | 2 | 27 |
| tool | what the other members pull in without their tests (xtask, ploke-egui, ploke-ty-mcp, ...) | 221 | 90 | 17,858 | 9 | 29 | 16 |
| test | only through dev-dependencies | 73 | 27 | 730 | 1 | 2 | 1 |
| other-system | only on other targets (Windows, macOS, wasm, ...): in the lock file, not built here | 165 | 0 | 0 | 5 | 42 | 11 |
| unreached | in the lock file, reached by nothing under `--all-features` on x86_64 | 47 | 0 | 0 | 0 | 8 | 4 |

"via ploke-eval only" is a cross-cut of the groups, not a group: `scripts/exclusive.py` and the `through` column
name the member that pulls each package in; the rows whose only chain goes through ploke-eval are the ones the
owner said to leave alone.

Commands (`scripts/make.sh`, step 1):
```
cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-unknown-linux-gnu
cargo metadata --format-version 1 --locked --offline                      # every target
cargo tree --locked --offline --target x86_64-unknown-linux-gnu -p ploke-tui -e normal,build
cargo tree --locked --offline --target x86_64-unknown-linux-gnu --workspace -e normal,build,dev
cargo tree --locked --offline --workspace --exclude ploke-eval -e normal,build,dev
cargo tree ... --prefix depth --no-dedupe                                    # the edges, for the chains
RUSTFLAGS="--cap-lints allow --force-warn unsafe_code" cargo check --workspace --tests --locked --offline --message-format=json
```
The check compiled 795 libraries, 51 proc-macros, 95 build scripts (run 95 times), 5 binaries and 14 test targets;
`scripts/unsafe_rustc.py` counts the `unsafe_code` lint per package (unsafe functions, methods, traits, impls,
extern blocks, blocks, and `no_mangle`/`export_name`/`link_section` attributes; not raw pointers, `static mut` or
unions, which the lint does not report). A text lexer (`scripts/unsafe_text.py`, comments and strings stripped)
gives the upper bound over every file of a package: 547 packages and 1.11 million `unsafe` tokens when tests,
examples and other targets of the packages are counted too; for the program 243 packages instead of 210.

One package is not on crates.io: `graph_builder 0.4.1`, a fork pinned by `[patch.crates-io]` to one commit of a git
repository (cozo needs it; 36 `unsafe`; nobody audited it; 15 packages are there only for it).

---

## 2. The public audits (cargo-vet)

Run: cargo-vet 0.10.5 itself (cloned from mozilla/cargo-vet, commit 540fa98 of 2026-12-14, built and installed
under `target/`), twice: once with the default policy (safe-to-deploy), once with a policy that asks safe-to-run of
every package. Read: its source for the rules (`src/resolver.rs`, `criteria.rs`, `storage.rs`, `format.rs`), the nine
audit files of its registry (`audits/*.audits.toml`, fetched by `scripts/fetch_audits.py`). Written and checked:
`scripts/vet.py` re-implements the rules; `scripts/vet_compare.py` compares its answer with cargo-vet's on all 927
crates.io packages for both criteria: **0 differences**.

The rules, as cargo-vet applies them (and `vet.py`):
* A full audit (`version = "x"`) is an edge from nothing to x; a delta (`delta = "a -> b"`) an edge from a to b. A
  version has a criterion when a chain of deltas with that criterion leads back to a full audit with it.
* A foreign criterion counts only when it is `safe-to-deploy`, `safe-to-run`, or mapped by the project. Google's
  `ub-risk-0..4` (0 = no unsafe code, 1 = excellent soundness, 2 = negligible, 3 = mild, 4 = extreme unsoundness;
  each level implies the next) and `does-not-implement-crypto`, `rule-of-two-safe-to-deploy`; zcash's
  `crypto-reviewed`, `license-reviewed`: not mapped here, read apart. They say that the unsafe code itself was
  looked at, which safe-to-deploy does not require.
* A `wildcard-audits` entry audits a **publisher** (crates.io user id, or a trusted publisher) for a date range:
  every version that this source published between `start` and `end` gets a full audit with the entry's criteria
  (cargo-vet reifies them per version; `vet.py` does the same, so that a delta chain may start at one of them).
* A `trusted` entry of a foreign file vets nothing in 0.10.5 (`AuditGraph::build` reads `trusted` from the
  project's own audits.toml only); imported ones only feed the hints of `suggest`. Counted here as a hint apart.
* A `violation` makes cargo-vet refuse the whole crate. None of the violations in the nine files hits a version of
  the lock file.
* Non-importable audits (`importable = false`, or a git revision) are dropped on import.
* A delta audit certifies nothing unless a full audit sits at the start of its chain. Counted as entries, ring has two
  (google 0.16.12 -> 0.16.20, mozilla 0.17.11 -> 0.17.14) and bytes two for safe-to-deploy (bytecode-alliance
  1.10.0 -> 1.10.1, zcash 1.7.2 -> 1.11.1); neither has a full audit anywhere, so neither version is certified. The
  rule in section 7 says "update first, then trust" only when the version one updates to is itself certified.
* What is asked of a package: safe-to-deploy when a root member reaches it over a normal or build edge on any
  target; safe-to-run when only dev edges reach it (`resolve_requirements`; the default `dev-criteria`). So a
  package only tests and tools pull in passes with a safe-to-run review. `vet-graph.json` (`cargo vet dump-graph`)
  is the graph; 1,079 nodes, 10 roots, 1,010 reached by normal or build edges, 69 by dev edges only.

The nine registries (entries as published; what applies to the lock file is in `packages.tsv`):

| registry | own criteria | audit entries / packages | violations | wildcard entries / packages | trusted entries / packages |
|---|---|---|---|---|---|
| google | ub-risk-0..4, -thorough variants, does-not-implement-crypto, rule-of-two-safe-to-deploy, crypto-safe | 2,201 / 947 | 0 | 0 | 0 |
| mozilla | none | 1,614 / 610 | 0 | 124 / 70 | 270 / 187 |
| bytecode-alliance | none | 811 / 309 | 0 | 227 / 118 | 180 / 163 |
| zcash | crypto-reviewed, license-reviewed | 974 / 378 | 0 | 0 | 272 / 84 |
| isrg | none | 245 / 86 | 0 | 3 / 1 | 50 / 48 |
| embark-studios | none | 130 / 98 | 1 | 45 / 45 | 26 / 26 |
| ariel-os | none | 95 / 48 | 0 | 0 | 100 / 99 |
| fermyon | none | 7 / 6 | 0 | 0 | 0 |
| actix | none | 0 / 0 | 0 | 38 / 38 | 0 |

Result for the lock file (default mapping, 928 packages): safe-to-deploy by review 226; by a publisher wildcard
alone 10; by a wildcard plus a reviewed delta 3 (core-foundation 0.9.4, core-graphics-types 0.1.3 and 0.2.0); only
safe-to-run 55; nothing 634. Google's level for the unsafe code: ub-risk-0 for 22 packages, ub-risk-1 for 11,
ub-risk-2 for 29, ub-risk-3 for 5, ub-risk-4 for 1 (owo-colors 3.5.0); no level for 860.

| group | packages | safe-to-deploy by review | by wildcard | safe-to-run only | nothing | trusted-publisher hint | of those with `unsafe` compiled: review / wildcard / safe-to-run only / nothing | google ub-risk 0, 1 or 2 |
|---|---|---|---|---|---|---|---|---|
| program | 384 | 133 | 6 (all by a wildcard alone) | 34 | 211 | 116 | 66 / 3 / 26 / 115 (of 210) | 23 |
| build | 38 | 14 | 0 | 0 | 24 | 13 | 1 / 0 / 0 / 1 (of 2) | 0 |
| tool | 221 | 29 | 1 | 6 | 185 | 19 | 13 / 1 / 2 / 74 (of 90) | 1 |
| test | 73 | 17 | 0 | 12 | 44 | 8 | 7 / 0 / 5 / 15 (of 27) | 3 |

Who reviews: mozilla (70 packages alone, more with others), bytecode-alliance (25 alone), google (32 alone), then
isrg, zcash, embark-studios, ariel-os and fermyon in combination. The reviews concentrate on the crates that need
none of the owner's attention anyway: of the 210 program packages with `unsafe` compiled, 115 have no audit at all
and 26 only safe-to-run. No review for safe-to-deploy of the versions in the lock file: tokio (797 `unsafe`),
serde_json, libc, memchr, socket2 and aho-corasick (safe-to-run only), syn 2, hashbrown 0.14 to 0.17, ndarray,
lock_api, openssl, ring, blake3, dashmap 6.1.

Two findings about the tool itself: (a) after a `cargo vet regenerate imports` here, `imports.lock` held the audits
of 194 of the 495 audited packages of the graph (it prunes to what it needed at that moment, `prune_imports`), and a
`--locked` run with it failed 28 packages more than the unlocked one; the runs here were made unlocked against a local
copy of the crates.io index (`scripts/vet_cache.py`), and cargo-vet wrote nothing. (b) The reviewer's name in an audit
(`who`) is free text; `packages.tsv` keeps the importing registry and the origin repository (`aggregated-from`), not
the person.

---

## 3. RustSec

Run: `scripts/audit.py` over a clone of rustsec/advisory-db (commit 2323c63 of 2027-01-01, 1,709 advisory files).
A version is hit when it matches none of `versions.patched` and none of `versions.unaffected` (the rules of the
database, RUSTSEC.md); withdrawn advisories are skipped. A fix is "compatible" when the lowest patched version has
the same major (the same minor for 0.x). The functions at fault (`[affected.functions]`) were searched by name in
the code of the workspace and in the sources of the packages: text only, so "used" means "named", not "reached".

220 advisories concern 120 packages of the lock file; **60 hit** (33 vulnerabilities, 10 unsound, 17 unmaintained),
52 in the built groups:

| group | hits | packages | vulnerability / unsound / unmaintained | compatible fix |
|---|---|---|---|---|
| program | 26 | 22 | 10 / 7 / 9 | 11 |
| build | 2 | 2 | 0 / 0 / 2 | 0 |
| tool | 23 | 15 | 15 / 3 / 5 | 14 |
| test | 1 | 1 | 0 / 0 / 1 | 0 |
| unreached | 8 | 2 | 8 / 0 / 0 | 8 |

Vulnerabilities with a compatible fix (built here): bytes 1.10.1 (RUSTSEC-2026-0007, integer overflow in
`BytesMut::reserve`, 1.11.1), crossbeam-epoch 0.9.18 (2026-0204, 0.9.20), h2 0.4.10 (2026-0258, 0.4.16), url 2.5.7
(2026-0592, stack overflow in `Url::origin`, 2.5.9; ploke-llm uses url, ploke-tui names it and uses it nowhere),
serde_json 1.0.149 (three, 1.0.157), rand 0.8.5 and 0.9.1 (unsound with a custom logger that calls rand; the one
call is `rand::thread_rng()` in `crates/ploke-ty-mcp/src/manager.rs`), rustix 1.1.2 (unsound `xattr`, 1.1.6),
tokio 1.52.3 (unsound `AsyncFd`, 1.53.3; not named in our code), anyhow 1.0.100 (unsound `downcast_mut`, 1.0.103;
not called), memmap2 0.9.5 (tools, 0.9.11), rustls 0.23.40 (four, tools, 0.23.46), rustls-webpki, webpki-roots,
webbrowser, zbus, zvariant (tools).

Without a compatible fix (built here): lru 0.12.5 (two unsound, RUSTSEC-2026-0253 and 2026-0002; there only for
ratatui 0.29: update ratatui), memmap2 0.5.10 (program, unsound, RUSTSEC-2026-0186; no fix in 0.5), lz4_flex 0.10.0
(program, RUSTSEC-2026-0041, memory exposure), quick-xml 0.38.4 (program; goes with syntect's default features) and
0.39.4, rmcp 0.3.0 (two; tools), and the 17
unmaintained: chrono (2026-0543), chrono-tz and chrono-tz-build (cozo), fxhash, paste (ratatui), bincode and
yaml-rust (syntect), proc-macro-error (ploke-test-macros), adler, async-std, humantime, pin-utils, rustls-pemfile,
ttf-parser, zbus_names, zvariant and zvariant_derive.

A finding about the method: anyhow 1.0.100 is reviewed for safe-to-deploy by four registries and is unsound all the
same; the reviews are older than the advisory. A review is one signal, RustSec another, and neither covers the other.

---

## 4. Who stands behind each package

Run: `scripts/cratesio.py` (crates.io API, 2,292 requests at one per second, 48 minutes, a generic User-Agent,
nothing about the owner or the project sent), `scripts/vcs.py` (`git ls-remote --tags` of each repository: 546
repositories, 20 not reachable as given). Read: 764 crates with 29,389 versions, owners, reverse dependents.

| group | facts of crates.io | published through trusted publishing | yanked | owned by a team | tag checked | at a tag | no tag for the packed commit | downloads of our version: 10M+ / 1M..10M / <1M | dependents 1,000+ |
|---|---|---|---|---|---|---|---|---|---|
| program | 383 | 1 (plist) | 2 | 114 | 373 | 325 | 48 | 353 / 17 / 13 | 158 |
| build | 38 | 2 (cc, find-msvc-tools) | 0 | 12 | 36 | 30 | 6 | 34 / 3 / 1 | 8 |
| tool | 221 | 2 | 1 | 77 | 220 | 196 | 24 | 158 / 55 / 8 | 43 |
| test | 73 | 0 | 0 | 27 | 70 | 59 | 11 | 68 / 4 / 1 | 20 |

360 users and 51 teams own the built packages. Trusted publishing (a CI publishing under a GitHub repository's name)
is rare: 5 of 716 packages. The version of a package is packed from the commit of its tag in 610 of 699 checked
cases; "no tag for the packed commit" means the package was made from a commit that no tag points at (a later
commit, a branch), which is not wrong, only not checked.

What stands out:
* **Packed from a dirty tree** (the working tree had uncommitted changes when the package was made): ring 0.17.14
  (tools; also no tag for the packed commit), idna 1.1.0, percent-encoding 2.3.2, form_urlencoded 1.2.2,
  http-body-util 0.1.3, simd-adler32 0.3.8 (program); codespan-reporting 0.13.1, egui_tiles 0.15.0 (tools). The
  package is then not any committed source. idna, percent-encoding and form_urlencoded share one publisher.
* **Without vcs information** in the package (17 built): pest and its four companions, cassowary, foreign-types,
  fxhash, quadrature, tiny-keccak, chrono-tz-build, blake2b-rs, oorandom, precomputed-hash, serde_regex,
  unicode-linebreak, graph_builder (git).
* **Yanked and built**: pin-project-lite 0.2.16 and spin 0.9.8 (program), owned_ttf_parser 0.25.1 (tools). A yanked
  version can only be had through the lock file; update.
* **Last release more than two years ago**: 57 crates of the program, among them cozo (2023-12-11), cassowary
  (2017), quadrature (2017), fxhash (2017), fnv (2020), linereader (2019), foreign-types (2019).
* **Few dependents**: cozo has 7 crates depending on it, mpatch 4, chrono-tz-build 1, castaway 28: little use
  outside means little scrutiny from outside.

Publishers of the versions in the lock file are in the `publisher` column (crates.io login); owners in `owners`.
Nothing was sent to crates.io about ploke.

---

## 5. What ploke needs each package for, and the redundancy

Run: `scripts/usage.py` (the shortest chain from a member to each package; the lines of the workspace that name
each crate, `name::` or `use name`), `scripts/exclusive.py` (the packages that are there only for a direct
dependency: reach(D) minus what the other roots reach without D), `scripts/graphs.py`.

27 members have direct dependencies that are built; ploke-tui names 43, syn_parser 28, ploke-eval 21,
ploke-common 19, ploke-io 18, xtask 17, ploke-llm 16, ploke-db 15. Twelve of ploke-common's are pins that no code
names (bytemuck, futures-core, futures-sink, getrandom 0.3.1, miniz_oxide, mio 1.2.0, regex-automata, rustix 1.1.2,
serde_core, simd-adler32, tracing-core, winnow 0.7.13): version alignment and feature choice, not use.

What each direct dependency of ploke-tui brings exclusively (packages, `unsafe` compiled in them, packages with
`unsafe`): cozo 84 / 1,794 / 41; reqwest 33 / 1,973 / 20; url 25 / 489 / 14; config 19 / 500 / 9; mpatch 17 / 184
/ 7; ratatui 15 / 911 / 7; arboard 10 / 380 / 4; sha2 7 / 200 / 3; syntect 7 / 128 / 3; tracing-subscriber 7 / 119
/ 5; bm25 7 / 4 / 1; toml 0.9 6 / 84 / 1; notify 6 / 43 / 3; time 5 / 151 / 3; color-eyre 5 / 63 / 1;
cargo_metadata 0.18 4 / 82 / 2; crossterm 0.29 4 / 1 / 1; pulldown-cmark 4 / 0 / 0; uuid 3 / 105 / 3;
blake3 3 / 67 / 2; dirs 3 / 2 / 1.

Lines of the workspace that name a crate, the most named: serde_json 2,405, tokio 1,747, syn 1,673 (both
versions), tracing 1,054, tempfile 884, time 579, serde 577, cozo 555, uuid 491, toml 159, clap 146, reqwest 115,
chrono 102, itertools 104, log 92, thiserror 85 (both), proc-macro2 83, crossterm 61, ratatui 118, tracing-appender
45, config 37, sha2 49, env_logger 51. Named and not used (0 lines): url in ploke-tui (ploke-llm uses it, 5 lines).

Redundancy:
* **Several versions of one crate, built**: 80 names, 91 extra copies. The most: hashbrown 5 versions (0.12.3,
  0.14.5, 0.15.2 and 0.17.1 in the program, 0.16.1 in the tools), itertools 5 (three in the program: 0.12.1
  for cozo, 0.13.0 for ratatui, 0.14.0), syn 3 (1.0.109 for syn_parser, 2.0.100, 3.0.15 for openssl-macros), toml 3 (0.8.20, 0.9.5, 1.1.2), bit-set, bit-vec, toml_datetime 3 each; two versions each of
  crossterm, rustix, linux-raw-sys, mio, getrandom, thiserror, winnow, colored, clap_lex, indexmap, owo-colors,
  ahash, rand, ron, cargo_metadata, ...
* **Crates that do the same job**: three date libraries (chrono 102 lines, time 579, jiff 0 lines: only for
  env_logger, only for mpatch); two random libraries (rand 0.8 for ploke-ty-mcp, 0.9 for ploke-tui);
  lazy_static and once_cell beside std; fxhash and rustc-hash beside std's SipHash; three hash maps with
  interior mutability (dashmap 6.1 named, dashmap 5.5 under cozo's graph_builder, lock_api/parking_lot);
  two highlighters' regex engines (onig for syntect, regex-automata for tracing-subscriber, fancy-regex for
  egui); two config readers (config 0.15 for ploke-tui, toml 0.9 for five members); two HTTP clients' stacks
  (reqwest 0.12 native-tls in the program, rustls in the tools); blake3 beside sha2; similar beside mpatch.
* **Features nobody asked for**: config's five formats (section 0), syntect's Oniguruma and dumps, uuid's
  `atomic` (bytemuck 620 `unsafe` into the program for one feature), reqwest's native-tls, arboard's clipboard
  always on.

---

## 6. The proposal per package

`packages.tsv`, columns `proposal` and `reason`, for every package with something to decide (421 of the 716 built:
`unsafe` compiled, C or assembly files, a build script, or a proc-macro). By rule (`scripts/table.py`) unless
`scripts/proposals.json` names the package (101 entries by hand, each with its reason).

Removal costs, as far as the scripts can see them: a package that is a direct dependency costs the lines that
name it (`lines_in_code`); a transitive one costs nothing in code and the packages that are there only for it
(`exclusive*.json`). What the scripts cannot see: API differences in a replacement (mpatch -> similar,
onig -> fancy-regex have different regex dialects; native-tls -> rustls changes which certificates are trusted),
and build-system effects (openssl-sys's build script goes away with it, which is a gain).

---

## 7. The rules, tested

The trust list is the set of packages marked "trust" in `packages.tsv`. The rules that put one there, in order:

1. Nothing to decide: no `unsafe` compiled, no C or assembly file, no build script, no proc-macro. (Program: 140.)
2. RustSec vulnerability or unsound that hits the version: update first when a compatible fix exists, then apply
   the rules again to the fixed version (trust only if that version is reviewed: anyhow 1.0.103 and rand 0.8.6 are,
   bytes 1.11.1, rand 0.9.3, pin-project-lite 0.2.19 are not); without a fix, the owner looks.
3. RustSec unmaintained that hits the version: the owner looks (drop or replace).
4. Yanked on crates.io: update first.
5. A review of the exact version for the criterion that applies (safe-to-deploy for what a build pulls in,
   safe-to-run for what only tests and tools pull in), by any of the nine registries, with no advisory and not
   yanked: trust.
6. Only a wildcard, or only safe-to-run where a build pulls it in: the owner looks.
7. No audit: the owner looks, with the signals: `unsafe` compiled, C files, extern blocks, build script,
   downloads, dependents, publisher, tag, Google's ub-risk level.

On the crates named in the task (rows of `packages.tsv`):

| crate | `unsafe` compiled | C / asm | audit | RustSec | rule says |
|---|---|---|---|---|---|
| bytes 1.10.1 | 177 | 0 | safe-to-run only (bytecode-alliance, google, mozilla, chain 1.4.0 -> 1.10.1); trusted publisher. The safe-to-deploy deltas (bytecode-alliance 1.10.0 -> 1.10.1, zcash 1.7.2 -> 1.11.1) start at versions nobody audited in full | RUSTSEC-2026-0007, fix 1.11.1 (compatible) | update first, then the owner looks: 1.11.1 is covered only by that rootless delta |
| tokio 1.52.3 | 797 | 0 | nothing after 1.29.1 (safe-to-run); trusted publisher | RUSTSEC-2026-0386 unsound, fix 1.53.3 | update first, then the owner looks: the largest unreviewed `unsafe` in the program, on reputation alone |
| serde_json 1.0.149 | 21 | 0 | safe-to-run up to 1.0.145; trusted publisher | three vulnerabilities, fixes 1.0.156 and 1.0.157 | update first, then the owner looks |
| anyhow 1.0.100 | 82 | 0 | reviewed for safe-to-deploy by bytecode-alliance, fermyon, mozilla, zcash | RUSTSEC-2026-0190 unsound `downcast_mut`, fix 1.0.103 | update first, then trust (rule 2 before rule 5: the review is older than the advisory) |
| crossbeam-channel 0.5.15 | 58 | 0 | safe-to-run only (google) | none | the owner looks |
| crossbeam-deque 0.8.6 | 41 | 0 | nothing | none | the owner looks |
| crossbeam-epoch 0.9.18 | 108 | 0 | safe-to-run only (google) | RUSTSEC-2026-0204, fix 0.9.20 | update first, then the owner looks |
| crossbeam-queue 0.3.12 | 20 | 0 | nothing | none | the owner looks |
| crossbeam-utils 0.8.21 | 226 | 0 (build script) | safe-to-run up to 0.8.18 | RUSTSEC-2022-0041 does not hit 0.8.21 | the owner looks |
| openssl 0.10.83 | 1,564 | 0 (31 extern blocks; the C is the system's) | nothing | none | replace: reqwest with rustls-tls; with native-tls, 9 packages and 1,759 `unsafe` leave |
| ring 0.17.14 (tools only) | 115 | 17 C files, 90 assembly files | nothing certifies any version: only two deltas exist (google 0.16.12 -> 0.16.20, mozilla 0.17.11 -> 0.17.14) and no full audit | none | the owner looks; packed from a dirty tree with no tag for the packed commit; rustls above it needs the update first |
| lru 0.12.5 | 77 | 0 | nothing | two unsound, no compatible fix | the owner looks; update ratatui, which alone needs it |
| memmap2 0.5.10 (program) | 22 | 0 (2 extern blocks) | nothing | RUSTSEC-2026-0186 unsound, no fix in 0.5 | the owner looks |
| memmap2 0.9.5 (tools) | 35 | 0 | nothing | same, fix 0.9.11 | update first |
| sqlite 0.32.0, sqlite3-sys 0.15.2, sqlite3-src 0.5.1 | 32 | C source compiled by a build script (sqlite3-sys: 23 extern blocks) | nothing | none | the owner looks: cozo's storage; the reputation is SQLite's, not the bindings'; no tag for the packed commit |
| onig 6.5.1, onig_sys 69.9.1 | 55 | 86 C files, 219 extern blocks (build script) | nothing | none | replace: syntect with `default-fancy` |
| cozo 0.7.6 | 15 (1,794 in the 41 packages under it that have `unsafe` compiled) | 0 | nothing | none itself; crossbeam-epoch under it | the owner looks (decision 7) |

Where the rules are weak, said plainly: a review is one organisation's opinion of one version (anyhow); "no
advisory" is the absence of a report, not of a fault (tokio's 797 `unsafe` carry no advisory); the wildcard and
`trusted` entries are trust in a publisher, not in code (encoding_rs: 192 `unsafe` "safe-to-deploy" by mozilla's
wildcard alone); "used" for a function at fault is a text search.

---

## The earlier count, and its mistakes

The previous, unchecked count (the scripts `vet.py` and `audit.py` of the task folder) said: 383 packages for
ploke-tui, 241 with unsafe. What the two scripts do, and where they go wrong (read, not run):
* The set: lines of a `cargo tree -p ploke-tui` output, with every line containing "proc-macro" dropped. That is
  the program's normal and build edges only, on x86_64, without the proc-macro crates (which are built and run at
  build time). Here: 384 packages in the same group (the difference is one package), and 928 in the whole lock file
  with the groups of section 1.
* "With unsafe": the regex `\bunsafe\b` over every `.rs` file of the package (tests, examples, benches, other
  targets included), with `//` comments removed but not `/* */` blocks or strings. That counts the token, not
  what the build compiles: the same count here gives 243 packages for the program (text) against 210 whose
  compiled code contains `unsafe` (16,519 lint hits). 241 and 243 agree; neither is the number that matters.
* The audits: `trusted` and `wildcard-audits` are lumped together as "publisher only", and wildcards are never
  reified per version (publisher and date range), so a package whose only support is a wildcard that really
  applies is under-counted; `implies` is expanded but safe-to-deploy does not give safe-to-run; versions are
  compared as strings (`v in s`), which works until a `+` build metadata or a `@rev` shows up; violations are
  skipped rather than checked against the versions; foreign criteria (`ub-risk-*`) are matched by regex on the
  names rather than read as the scale they are.
* The `extern "C"` count is a regex for `extern "C" {` (a block with a brace), which misses `extern "C" fn`
  declarations and `#[link(name = ...)]` forms.
* `audit.py`: a hand-written version-requirement matcher (`^`, `~`, `>=`, ...): it does not handle `1.*`
  wildcards, compares pre-release identifiers as strings, and treats a version as safe when it matches any
  `patched` or `unaffected` range (correct) but without the `[affected.functions]` ranges; it also runs over the
  whole lock file without the groups, so its hits cannot say what is built.

---

## How it was made, and what is not in here

* Scripts: `scripts/make.sh` (the chain, in order), `set.py`, `unsafe_text.py`, `unsafe_rustc.py`, `fetch_audits.py`,
  `cratesio.py`, `vcs.py`, `vet_cache.py`, `vet.py`, `vet_compare.py`, `audit.py`, `usage.py`, `exclusive.py`,
  `table.py`, `summary.py` (prints every number of this report), `semver_match.py` (the version matcher, a port of
  the semver crate's evaluation with 45 test cases), `graphs.py`, `store/config.toml` and `store/policies.py`
  (the two cargo-vet stores). Python 3, standard library only.
* Run: everything in section 1 to 7 on the lock file of 2027-01-01; cargo-vet 0.10.5 twice; crates.io (2,292
  requests); `git ls-remote` on 546 repositories.
* Read: cargo-vet's source for the rules; the nine audit files; the RustSec database; the manifests and the
  `config.toml` reading code of ploke-tui, the syntect calls, the `rand` call, the `downcast_mut` text hit.
* Guessed, or not checked: whether each compatible update also compiles and behaves the same (none was tried; the
  lock file was not touched); whether the feature `atomic` of uuid is needed; what a replacement of cozo would be;
  the API distance of mpatch -> similar and onig -> fancy-regex; whether ploke needs the clipboard at all. The
  "owner has to look" entries are the list, not the answer.
* Not in the files: local paths, names of people from the audit files (the `who` lines), the owner's crates.io
  identity. The crates.io logins of publishers and owners are public facts and are in `packages.tsv`. The scripts take
  the data directory from `DEPS_DATA` (default: beside the script) and the workspace root from `PLOKE_ROOT`.

//! The judge of the small programs by what really runs, not by the verdict alone.
//!
//! rustc says which functions of a program it compiles into it ([`Ran`]). Each of them has to be a piece that ploke reaches from
//! `start`, or a gap on the way has to be able to hide it. A function that is neither is **missed**: ploke tells what runs
//! there, and tells it wrong. A miss is a fault. The other way, a piece that ploke reaches and rustc does not run, is told and
//! is no fault, since ploke may take more than runs: only a step that is certain and wrong is one.
//!
//! Names: rustc names a function by its way (`start::inner`, `hide::<impl L>::go`, `<L as T>::go`, `start::{closure#0}`) and
//! ploke by a path with the package (`app::start::inner`, `app::hide::<impl L>::go`, `<app::L as T>::go`,
//! `app::start::{closure}`). [`Key::of`] turns the second into the first. The type and the trait of an impl are compared by their
//! last name, since that is what the path of ploke keeps (`impl T for ext::L<u16>` is `<app::L as T>::go`); the arguments of
//! that last name count when both sides write them (`V<u16>` and `V<u8>` are two impls). A method that an impl takes from its
//! trait, `<L as T>::go` with no `go` of its own, is the item of the trait, `app::T::go`. A name that no piece has is told as
//! **not matched**, and is open when a gap can hide it. Without a gap it is a miss too, as ploke does not know that there is such
//! code; but not a closure, whose number ploke does not always know. [`Judged::missed`]
//!
//! The rule itself, which piece hides which function and what is found, open or missed, is [`ploke_test_utils::ran`]. The test
//! `what_start_reaches` of `ploke-db` uses it too. Here is only what a gap of [`Facts`] can hide ([`Scope::of`]): a macro, code
//! that was not read or `unsafe` anything; `x.name()` a function called `name`; a drop the `drop` of a type; a step into `std`
//! or a package that was not read the methods of our impls, which that code can call back.

use std::collections::BTreeSet;

use ploke_test_utils::ran::{self, Function, Key, Node, Scope};

use super::facts::{Facts, Gap, PieceId, PieceKind, Reason, Target};
use super::lists::Forbidden;
use super::spread::parts;

/// The package that rustc compiles the small programs into, and whose name it leaves out of theirs.
pub const ROOT: &str = "app";

/// What the judge says of one program, with the findings written out.
#[derive(Debug, Default)]
pub struct Judged {
    pub said: ran::Judged,
    findings: Vec<String>,
}

impl Judged {
    /// One line for `--programs`.
    pub fn line(&self) -> String {
        self.said.line()
    }

    /// The functions that ploke says nothing of: neither reached nor behind a gap.
    pub fn missed(&self) -> impl Iterator<Item = &String> {
        let unknown = self.said.unmatched.iter();
        let unknown = unknown.filter(|(name, is_open)| !is_open && !name.contains("{closure#"));
        self.said.missed.iter().chain(unknown.map(|(name, _)| name))
    }

    /// The gaps, the misses, the names that no piece has, and what ploke reaches and rustc does not run.
    pub fn findings(&self) -> &[String] {
        &self.findings
    }
}

/// What a gap names, as one word: `L::go` is `go`, and `x (the cause)` is `x`.
fn word(name: &str) -> &str {
    name.split(" (")
        .next()
        .unwrap_or_default()
        .rsplit("::")
        .next()
        .unwrap_or_default()
}

/// What a gap of the check leaves open. Each cause says what it can hide, and a new one does not compile until it is
/// decided here.
fn scope_of(gap: &super::facts::Gap) -> Scope {
    let named = match word(&gap.name) {
        "" => Scope::Impls,
        named => Scope::Named(named.to_string()),
    };
    match gap.reason {
        Reason::Method | Reason::Dyn => named,
        // Which impl runs is not known, and an inherent method can be beside the one of the trait. A call on a `dyn`
        // names no method, and can be any of an impl.
        Reason::TraitItem => named,
        Reason::Operator => Scope::Operators,
        Reason::Deref => Scope::Deref,
        Reason::Drop | Reason::HeldValue | Reason::PackageDrop => Scope::Drop,
        // What runs depends on the type that the caller gives.
        Reason::Parameter => Scope::Anything,
        Reason::FunctionValue => Scope::Anything,
        Reason::CodeMacro | Reason::ItemMacro | Reason::AttributeMacro => Scope::Anything,
        Reason::Derived => Scope::Derived,
        // Code of `std` or of a package that was not read calls back into the methods of our impls, and into nothing that
        // it is not handed; a value handed over is a gap of its own where it is given.
        Reason::StdNotRead | Reason::PackageNotRead => Scope::Impls,
        Reason::Foreign | Reason::BuildScript => Scope::Anything,
        // What it can hide is asked of all names together, in `judge`.
        Reason::LinkerName => Scope::Nothing,
        // One of several steps that it can be: the piece itself is reached, or listed as not run.
        Reason::MayReach | Reason::MayCross => Scope::Nothing,
        Reason::DoubtfulLink | Reason::InBody | Reason::NotInGraph => named,
        // What a name leads to that nobody can follow can have any other name, and any code.
        Reason::NameUnknown
        | Reason::SharedFile
        | Reason::Unread
        | Reason::LeftOut
        | Reason::UnreadFeature => Scope::Anything,
    }
}

/// Judges one program: `ran` is what rustc compiles into it, of the program's own packages.
pub fn judge(
    facts: &Facts,
    start: PieceId,
    ran: &[Function],
    forbidden: &Forbidden,
) -> Result<Judged, String> {
    // An item without code has no key: rustc lists no impl and no block of a foreign library.
    let keys: Vec<_> = facts
        .pieces
        .iter()
        .map(|piece| match piece.kind {
            PieceKind::Item => Ok(None),
            _ => Key::of(
                &piece.path,
                ROOT,
                piece.closure.as_ref().map(|number| number.as_closure()),
            )
            .map(Some),
        })
        .collect::<Result<_, _>>()?;
    // The item of a trait that has no piece with code is not here: `std` wrote it, or it was not read. What it runs is
    // not known, and what it can call of ours is what [`Scope::Impls`] hides, so its gap hides that too.
    let read: BTreeSet<String> = facts
        .pieces
        .iter()
        .zip(&keys)
        .filter(|(piece, key)| {
            let (steps, gaps) = parts(&piece.runs);
            key.is_some() && (!steps.is_empty() || !gaps.is_empty())
        })
        .map(|(_, key)| key.as_ref().expect("a key").function.raw.clone())
        .collect();
    // C and the compiler can call a function with a name for the linker from anywhere, and no source says so.
    let by_linker: Vec<_> = facts
        .c_names
        .names()
        .map(|(name, text)| {
            let scope = name.map_or(Scope::Anything, |name| Scope::Named(name.to_string()));
            (scope, text)
        })
        .collect();
    let nodes: Vec<Node> = facts
        .pieces
        .iter()
        .zip(&keys)
        .map(|(piece, key)| {
            let (steps, gaps) = parts(&piece.runs);
            let text_of = |gap: &Gap| format!("{}: {}", gap.reason.key(), gap.name);
            // A step to what is not here is a gap too, as [`super::spread::spread`] tells it: the code of `std` or of a package
            // that was not read.
            let outside: Vec<Gap> = steps
                .iter()
                .filter_map(|step| match &step.to {
                    Target::Outside(path) if forbidden.kind_of(path).is_none() => {
                        let is_std = ["std", "core", "alloc"]
                            .contains(&path.split("::").next().unwrap_or_default());
                        Some(Gap {
                            reason: if is_std {
                                Reason::StdNotRead
                            } else {
                                Reason::PackageNotRead
                            },
                            name: path.clone(),
                            line: step.line,
                        })
                    }
                    _ => None,
                })
                .collect();
            let gaps: Vec<_> = gaps
                .iter()
                .chain(outside.iter())
                .flat_map(|gap| {
                    let scope = scope_of(gap);
                    let text = text_of(gap);
                    let extra = (gap.reason == Reason::TraitItem && !read.contains(&gap.name))
                        .then_some((Scope::Impls, text.clone()));
                    Some((scope, text)).into_iter().chain(extra)
                })
                .chain(by_linker.iter().cloned())
                // What the piece refuses in its own text can run anything, as `unsafe` can: the piece is `forbidden` by it.
                .chain(piece.refusals.first().map(|one| {
                    let text = format!("{}: {}", one.kind.key(), one.name);
                    (Scope::Anything, text)
                }))
                .collect();
            Node {
                path: &piece.path,
                package: &piece.package,
                is_code: is_code(piece),
                key: key.clone(),
                gaps,
                steps: steps
                    .iter()
                    .filter_map(|step| match step.to {
                        Target::Piece(to) => Some((to.index(), step.is_sure)),
                        Target::Outside(_) => None,
                    })
                    .collect(),
            }
        })
        .collect();
    // rustc compiles the whole program, from `main`, and a function that only `main` names is in its list too. So `main` is
    // the root when the program has one, and `start` is below it.
    let root = nodes
        .iter()
        .position(|node| {
            node.package == ROOT
                && node
                    .key
                    .as_ref()
                    .is_some_and(|key| key.function.raw == "main")
        })
        .unwrap_or(start.index());
    let said = ran::judge(&nodes, root, ran, ROOT);
    Ok(Judged {
        findings: said.findings(&nodes),
        said,
    })
}

/// Whether rustc can list the piece as a function: it lists no constant, no static and no foreign function.
fn is_code(piece: &super::facts::Piece) -> bool {
    matches!(
        piece.kind,
        PieceKind::Function | PieceKind::Method | PieceKind::Closure | PieceKind::Derived
    )
}

#[cfg(test)]
mod tests {
    use itertools::Itertools;
    use ploke_core::Answer;

    use super::*;
    use crate::reach::closures::Number;
    use crate::reach::facts::{Gap, Piece, Step};
    use crate::reach::lists::Forbidden;

    /// The pieces of a program, one of each kind of name: a function, an impl, a derived method, drop glue, a generic function,
    /// a function in a function, a closure, an inherent method of an impl inside of code, an impl for a type of `std`.
    const PIECES: [(&str, Option<u32>); 9] = [
        ("app::door", None),
        ("<app::L as app::T>::go", None),
        ("<app::G as Clone>::clone", None),
        ("<app::G as Drop>::drop", None),
        ("app::g", None),
        ("app::start::inner", None),
        ("app::start::{closure}", Some(0)),
        ("app::hide::<impl L>::go", None),
        ("<app::String as From<G>>::from", None),
    ];

    /// What rustc runs for them.
    const RAN: &str = "door; <L as T>::go; <G as std::clone::Clone>::clone; <G as std::ops::Drop>::drop; g::<L>; start::inner; \
                       start::{closure#0}; hide::<impl L>::go; <impl std::convert::From<G> for std::string::String>::from; start";

    /// `start` with steps to the pieces named by the end of their path or by `#` and their number (`~` before one of several),
    /// and gaps `reason:name`.
    fn facts(pieces: &[(&str, Option<u32>)], steps: &str, gaps: &str) -> Facts {
        let step = |word: &str| {
            let (word, is_sure) = match word.strip_prefix('~') {
                Some(word) => (word, false),
                None => (word, true),
            };
            let number = match word.strip_prefix('#') {
                // By its number: `start` is 0, and the pieces follow.
                Some(number) => number.parse::<u32>().expect("a number"),
                None => {
                    pieces
                        .iter()
                        .positions(|(path, _)| path.ends_with(word))
                        .next()
                        .expect("a piece") as u32
                        + 1
                }
            };
            Step {
                to: Target::Piece(PieceId(number)),
                line: 1,
                is_sure,
            }
        };
        let gap = |word: &str| {
            let (reason, name) = word.split_once(':').expect("reason:name");
            let reason = Reason::ALL
                .iter()
                .copied()
                .find(|one| one.key() == reason)
                .expect("a reason");
            Gap {
                reason,
                name: name.to_string(),
                line: 1,
            }
        };
        let mut all = vec![Piece {
            kind: PieceKind::Function,
            package: "app".into(),
            path: "app::start".into(),
            file: "src/main.rs".into(),
            line: 1,
            is_test: false,
            closure: None,
            can_panic: false,
            refusals: Vec::new(),
            runs: Answer::new(
                steps
                    .split(' ')
                    .filter(|word| !word.is_empty())
                    .map(step)
                    .collect(),
                gaps.split(' ')
                    .filter(|word| !word.is_empty())
                    .map(gap)
                    .collect(),
            ),
        }];
        all.extend(pieces.iter().map(|(path, closure)| Piece {
            kind: match closure {
                Some(_) => PieceKind::Closure,
                None => PieceKind::Function,
            },
            package: "app".into(),
            path: path.to_string(),
            file: "src/main.rs".into(),
            line: 1,
            is_test: false,
            closure: closure.map(|number| Number::exact(&[], number)),
            can_panic: false,
            refusals: Vec::new(),
            runs: Answer::new(Vec::new(), Vec::new()),
        }));
        Facts {
            pieces: all,
            c_names: crate::reach::c_names::CNames::of_no_build(),
            switched_off: 0,
            list_notes: Vec::new(),
        }
    }

    fn program(steps: &str, gaps: &str) -> Facts {
        facts(&PIECES, steps, gaps)
    }

    fn judge_of(facts: &Facts, ran: &str) -> Judged {
        let ran: Vec<_> = ploke_test_utils::ran::names_of(ran)
            .into_iter()
            .map(|f| Function::parse(f).expect("a function"))
            .collect();
        judge(
            facts,
            PieceId(0),
            &ran,
            &Forbidden::parse("[list]\nstd::process::Command::new").expect("the list"),
        )
        .expect("judged")
    }

    /// Each kind is found by its name when `start` reaches it, and missed when the step to it is taken away or points elsewhere.
    #[test]
    fn each_kind_is_found_by_its_name_and_missed_without_its_link() {
        let all = "door go clone drop g inner {closure} L>::go from";
        let found = judge_of(&program(all, ""), RAN);
        assert_eq!(found.said.found, 10, "{:?}", found.findings());
        assert!(found.said.missed.is_empty());
        assert!(found.said.not_run.is_empty());
        // Every step taken away: all missed, and `start` alone is found.
        let found = judge_of(&program("", ""), RAN);
        assert_eq!(found.said.found, 1);
        assert_eq!(
            found.said.missed,
            [
                "door",
                "<L as T>::go",
                "<G as std::clone::Clone>::clone",
                "<G as std::ops::Drop>::drop",
                "g",
                "start::inner",
                "start::{closure#0}",
                "hide::<impl L>::go",
                "<impl std::convert::From<G> for std::string::String>::from",
            ]
        );
        // One step taken away at a time, by its kind.
        for (kind, without) in [
            ("an impl", "door clone drop g inner {closure} L>::go from"),
            (
                "a derived method",
                "door go drop g inner {closure} L>::go from",
            ),
            ("drop glue", "door go clone g inner {closure} L>::go from"),
            (
                "a generic function",
                "door go clone drop inner {closure} L>::go from",
            ),
            (
                "a function in a function",
                "door go clone drop g {closure} L>::go from",
            ),
            ("a closure", "door go clone drop g inner L>::go from"),
            (
                "an impl inside of code",
                "door go clone drop g inner {closure} from",
            ),
            (
                "an impl for a type of std",
                "door go clone drop g inner {closure} L>::go",
            ),
        ] {
            let found = judge_of(&program(without, ""), RAN);
            assert_eq!(found.said.found, 9, "{kind}: {:?}", found.findings());
            assert_eq!(found.said.missed.len(), 1, "{kind}");
            assert_eq!(found.said.missed, [of_kind(kind)], "{kind}");
        }
        // Pointed elsewhere: the step that should run `app::door` runs `app::other`, which rustc does not run.
        let pieces: Vec<_> = PIECES
            .iter()
            .copied()
            .chain([("app::other", None)])
            .collect();
        let pointed = facts(
            &pieces,
            "go clone drop g inner {closure} L>::go #10 from",
            "",
        );
        let found = judge_of(&pointed, RAN);
        assert_eq!(found.said.found, 9);
        assert_eq!(found.said.missed, ["door"]);
        assert_eq!(found.said.not_run, [("app::other".to_string(), true)]);
        // The same by a step that is one of several: told, and not certain.
        let pointed = facts(
            &pieces,
            "go clone drop g inner {closure} L>::go ~#10 from",
            "",
        );
        let found = judge_of(&pointed, RAN);
        assert_eq!(found.said.not_run, [("app::other".to_string(), false)]);
        // A closure with another number: rustc runs `{closure#0}`, and ploke reaches `{closure#1}`. The name matches no piece,
        // which is told and is no miss: nothing says that a link is wrong.
        let pieces: Vec<_> = PIECES
            .iter()
            .copied()
            .map(|(path, _)| (path, path.ends_with("{closure}").then_some(1)))
            .collect();
        let other = facts(
            &pieces,
            "door go clone drop g inner {closure} L>::go from",
            "",
        );
        let found = judge_of(&other, RAN);
        assert_eq!(found.said.found, 9);
        assert!(found.said.missed.is_empty());
        assert_eq!(
            found.said.unmatched,
            [("start::{closure#0}".to_string(), false)]
        );
        assert_eq!(
            found.said.not_run,
            [("app::start::{closure}".to_string(), true)]
        );
    }

    /// The function that the kind names, as the judge tells it: the name of rustc without the arguments of generics.
    fn of_kind(kind: &str) -> &'static str {
        match kind {
            "an impl" => "<L as T>::go",
            "a derived method" => "<G as std::clone::Clone>::clone",
            "drop glue" => "<G as std::ops::Drop>::drop",
            "a generic function" => "g",
            "a function in a function" => "start::inner",
            "a closure" => "start::{closure#0}",
            "an impl inside of code" => "hide::<impl L>::go",
            _ => "<impl std::convert::From<G> for std::string::String>::from",
        }
    }

    /// A method that an impl takes from its trait: rustc names `<L as T>::go`, ploke the item of the trait, `T::go`. Only when
    /// no impl has a `go` of its own; else that one is meant.
    #[test]
    fn a_provided_method_is_the_item_of_the_trait() {
        let pieces = [
            ("<app::M as app::T>::go", None),
            ("app::T::go", None),
            ("app::door", None),
        ];
        let found = judge_of(&facts(&pieces, "T::go", ""), "<L as T>::go; start");
        assert_eq!(found.said.found, 2, "{:?}", found.findings());
        // The impl with a `go` of its own is meant for `M`, and the trait's item is not run.
        let found = judge_of(&facts(&pieces, "T::go", ""), "<M as T>::go; start");
        assert_eq!(found.said.found, 1);
        assert_eq!(found.said.missed, ["<M as T>::go"]);
        assert_eq!(found.said.not_run, [("app::T::go".to_string(), true)]);
        // Nothing reached: both are missed, and the provided one is not matched by name.
        let found = judge_of(&facts(&pieces, "", ""), "<L as T>::go; <M as T>::go; start");
        assert_eq!(found.said.missed, ["<L as T>::go", "<M as T>::go"]);
        assert_eq!(found.said.unmatched.len(), 0);
        // With a gap that can hide it, open: the trait's item is not run, but can be.
        let found = judge_of(
            &facts(&pieces, "", "trait-item:T::go"),
            "<L as T>::go; start",
        );
        assert_eq!(found.said.missed, Vec::<String>::new());
        assert_eq!(found.said.open.len(), 1);
    }

    /// A gap on the way makes it open when its cause can hide the function, and only then.
    #[test]
    fn a_gap_hides_what_its_cause_can_hide() {
        // A method call of an unknown type hides a function of that name, and no other.
        let found = judge_of(&program("", "method:go"), "door; <L as T>::go; start");
        assert_eq!(found.said.found, 1);
        assert_eq!(found.said.missed, ["door"]);
        assert_eq!(found.said.open.len(), 1);
        assert_eq!(found.said.open[0].0, "<L as T>::go");
        assert_eq!(found.said.open[0].2, "method: go");
        // A macro hides anything.
        let found = judge_of(
            &program("", "macro:println!"),
            "door; <L as T>::go; start::{closure#0}; start",
        );
        assert_eq!(found.said.found, 1);
        assert_eq!(found.said.open.len(), 3);
        assert!(found.said.missed.is_empty());
        // A step into `std` hides the methods of our impls, which it can call back, and not our `door`.
        let found = judge_of(
            &program("", "std:std::io::_print"),
            "door; <L as T>::go; start",
        );
        assert_eq!(found.said.missed, ["door"]);
        assert_eq!(found.said.open.len(), 1);
        // A drop of an unknown type hides only a `drop`.
        let found = judge_of(
            &program("", "drop:x"),
            "<G as Drop>::drop; <G as Clone>::clone; start",
        );
        assert_eq!(found.said.missed, ["<G as Clone>::clone"]);
        assert_eq!(found.said.open.len(), 1);
        // The type of an impl is compared by its last name, which is what the path of ploke keeps: `impl T for M` is not
        // `impl T for L`, and the second is missed when only the first is reached.
        let pieces = [
            ("<app::L as app::T>::go", None),
            ("<app::M as app::T>::go", None),
            ("app::door", None),
        ];
        let found = judge_of(
            &facts(&pieces, "#1 #3", ""),
            "<L as T>::go; <M as T>::go; door; start",
        );
        assert_eq!(found.said.found, 3);
        assert_eq!(found.said.missed, ["<M as T>::go"]);
        assert_eq!(found.said.not_run, Vec::<(String, bool)>::new());
    }

    /// The gap is told where the way ends: the nearest to `start` first.
    #[test]
    fn the_gap_nearest_to_start_is_told() {
        let mut facts = program("door", "method:go");
        facts.pieces[1].runs = Answer::new(
            Vec::new(),
            vec![Gap {
                reason: Reason::CodeMacro,
                name: "m!".into(),
                line: 2,
            }],
        );
        // `go` is hidden by both: the method call in `start` is told, which is nearer than the macro in `door`.
        let found = judge_of(&facts, "go; start");
        assert_eq!(found.said.open.len(), 1);
        assert_eq!(found.said.open[0].2, "method: go");
        assert_eq!(found.said.open[0].1, 0);
        // A function of another name is hidden by the macro only.
        let found = judge_of(&facts, "g; start");
        assert_eq!(found.said.open[0].2, "macro: m!");
        assert_eq!(found.said.open[0].1, 1);
    }
}

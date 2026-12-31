//! Questions about types in code that has parameters, asked of ploke and judged by rustc.
//!
//! For ploke, each question is a struct with the parameters and `where` lines around it: `PlokeAsk7<T: Shape>(Vec<T>, dyn
//! Clone)` asks whether `Vec<T>` has `Clone`. For rustc it is a function with the same parameters, in which something has
//! another type (E0308) if ploke's answer is wrong. Of two functions with one name, rustc takes that of the impl without a
//! trait if its bounds hold, and that of the trait otherwise.
//!
//! What rustc refuses for another reason is left out, and the rest is asked again: such an error can hide others.
//!
//! Every question is kept with both answers in `target/compare-questions/<package>.jsonl`, for other programs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use itertools::Itertools;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{AnyNodeId, GraphNode, ItemSpan, StructNode, TypeDefNode};
use syn_parser::parser::types::{GenericParamNode, TypeNode};
use syn_parser::resolve::impls::{Answer, Doubt, Goal, ImplKey, Impls, Limits, Proof, Spent, Ty};
use syn_parser::resolve::module_tree::ModuleTree;

use super::impls::{
    ModulePlace, RustcError, check_with, parents, place_of, sources, with_std, write_questions,
};
use super::{XtaskError, failed};
use crate::next_solver::{self, Newer, Times};

/// The name of the associated type that says which impl it is.
const WHICH: &str = "PlokeWhich";

/// rustc writes long types in full.
const FLAGS: &str = "--cap-lints=allow --verbose";

/// The parameters of an item with what it asks of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Around {
    /// `<'a, T: Shape>`
    pub(super) params: String,
    /// A type that names each parameter.
    pub(super) args: String,
    /// `where T: Shape`
    pub(super) predicates: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    /// Whether the type has the trait.
    Has,
    /// What the associated type with this name is.
    Value(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Question {
    pub(super) place: ModulePlace,
    pub(super) around: Around,
    pub(super) ty: String,
    pub(super) of_trait: String,
    pub(super) kind: Kind,
}

/// A line of a question for rustc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Line {
    /// Whether ploke is right.
    Check,
    /// What the type is: rustc says it in an error.
    Show,
    /// Which impl it is.
    Which,
}

impl Question {
    fn for_ploke(&self, at: usize) -> String {
        let Around {
            params, predicates, ..
        } = &self.around;
        let (ty, of_trait) = (&self.ty, &self.of_trait);
        match &self.kind {
            Kind::Has => {
                format!("pub struct PlokeAsk{at}{params}({ty}, dyn {of_trait}) {predicates};")
            }
            Kind::Value(name) => {
                format!(
                    "pub struct PlokeAsk{at}{params}(<{ty} as {of_trait}>::{name}) {predicates};"
                )
            }
        }
    }

    /// A function for rustc with `code` in it.
    fn for_rustc(&self, name: &str, code: &str) -> String {
        let Around {
            params, predicates, ..
        } = &self.around;
        with_std(&format!("fn {name}{params}() {predicates} {{ {code} }}"))
    }

    /// Something of the type `u8` if rustc says yes, and `()` if it says no.
    fn whether(&self, is: &str) -> String {
        let Around {
            params,
            args,
            predicates,
        } = &self.around;
        let own = params
            .strip_prefix('<')
            .and_then(|own| own.strip_suffix('>'));
        let own = format!("PlokeT: ?Sized + {}, {}", self.of_trait, own.unwrap_or(""));
        let (first, rest): (Vec<_>, Vec<_>) = split_list(&own)
            .into_iter()
            .partition(|part| part.trim_start().starts_with('\''));
        let own = first.into_iter().chain(rest).join(", ");
        format!(
            "struct PlokeIs<PlokeT: ?Sized, PlokeA: ?Sized>(core::marker::PhantomData<PlokeA>, core::marker::PhantomData<PlokeT>); \
             trait PlokeNot {{ fn ploke_is() {{}} }} impl<PlokeT: ?Sized, PlokeA: ?Sized> PlokeNot for PlokeIs<PlokeT, PlokeA> {{}} \
             impl<{own}> PlokeIs<PlokeT, {args}> {predicates} {{ fn ploke_is() -> u8 {{ 1 }} }} \
             let _: {is} = <PlokeIs<{}, {args}>>::ploke_is();",
            self.ty
        )
    }

    fn text(&self) -> String {
        let Around {
            params, predicates, ..
        } = &self.around;
        let asked = match &self.kind {
            Kind::Has => format!("{}: {}", self.ty, self.of_trait),
            Kind::Value(name) => format!("<{} as {}>::{name}", self.ty, self.of_trait),
        };
        let file = self.place.0.file_name().unwrap_or_default();
        format!("{}: {asked}\tin {params} {predicates}", file.display())
    }

    fn is_inside(&self) -> bool {
        !self.around.params.is_empty()
    }
}

/// The parts between the commas that are not in brackets.
pub(super) fn split_list(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut from, mut last) = (0i32, 0, ' ');
    for (at, char) in text.char_indices() {
        match char {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' if last == '-' => {}
            '>' | ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&text[from..at]);
                from = at + 1;
            }
            _ => {}
        }
        last = char;
    }
    parts.push(&text[from..]);
    parts.retain(|part| !part.trim().is_empty());
    parts
}

/// What ploke says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Said {
    Has {
        holds: bool,
        by: By,
    },
    /// The type as Rust writes it.
    Value(String),
    /// The type does not have the trait, so there is no value.
    Lacks,
    Open(String),
    /// Two ways to ask gave two answers.
    Torn(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// The number of the impl in the package.
    Impl(usize),
    Bound,
    Other,
}

/// The time and the steps of one question.
#[derive(Debug, Clone, Copy, Default)]
struct Cost {
    nanos: u128,
    spent: Spent,
}

/// How many answers of one kind there are.
#[derive(Debug, Clone, Copy, Default)]
pub struct Tally {
    pub right: usize,
    pub open: usize,
    pub wrong: usize,
    pub refused: usize,
}

#[derive(Default)]
pub struct Counts {
    /// By the kind of the question.
    pub kinds: BTreeMap<&'static str, Tally>,
    pub wrong: Vec<String>,
    /// Those that ploke does not decide, by the first cause.
    pub open: BTreeMap<String, Vec<String>>,
    /// Answers that were others in another order of the questions, or with other limits.
    pub unsteady: Vec<String>,
    /// Questions that reached a limit.
    pub deep: Vec<String>,
    /// Lines about time and steps.
    pub costs: Vec<String>,
}

impl Counts {
    fn of(&mut self, kind: &'static str) -> &mut Tally {
        self.kinds.entry(kind).or_default()
    }

    pub fn add(&mut self, other: Counts) {
        for (kind, more) in other.kinds {
            let own = self.of(kind);
            own.right += more.right;
            own.open += more.open;
            own.wrong += more.wrong;
            own.refused += more.refused;
        }
        for (cause, more) in other.open {
            self.open.entry(cause).or_default().extend(more);
        }
        self.wrong.extend(other.wrong);
        self.unsteady.extend(other.unsteady);
        self.deep.extend(other.deep);
        self.costs.extend(other.costs);
    }
}

/// Judges the answers to `questions` in `copy`, a package that Cargo can check.
pub(super) fn compare(
    package: &str,
    copy: &Path,
    questions: &[Question],
) -> Result<Counts, XtaskError> {
    let mut counts = Counts::default();
    let places = questions.iter().map(|asked| asked.place.clone());
    let places = places.collect_vec();
    let originals = sources(&places)?;
    let all = (0..questions.len()).collect_vec();
    write_questions(&originals, &places, &all, "", |at| {
        questions[at].for_ploke(at)
    })?;
    let read = read(copy, questions, &mut counts);
    // The marks are bytes of the files without the questions.
    write_all(&originals)?;
    let (answers, costs, unsteady) = read?;
    let marks = marks(copy)?;

    let asked = all.iter().copied().filter(|at| answers[*at].is_some());
    let asked = asked.collect_vec();
    let said = |at: usize| answers[at].as_ref().expect("only those with an answer");
    let line = |(at, line): (usize, Line)| {
        let question = &questions[at];
        let code = match (&question.kind, said(at)) {
            (Kind::Has, Said::Has { holds: false, .. }) => question.whether("()"),
            (Kind::Has, _) => question.whether("u8"),
            (Kind::Value(name), said) => {
                let (ty, of_trait) = (&question.ty, &question.of_trait);
                let own = format!("core::marker::PhantomData::<<{ty} as {of_trait}>::{name}>");
                match (line, said) {
                    (Line::Check, Said::Value(text)) => {
                        format!("let _: core::marker::PhantomData<{text}> = {own};")
                    }
                    _ => format!("let _: () = {own};"),
                }
            }
        };
        question.for_rustc(&format!("ploke_{line:?}{at}").to_lowercase(), &code)
    };
    let mut lines = asked.iter().map(|at| (*at, Line::Check)).collect_vec();
    let values = asked
        .iter()
        .filter(|at| matches!(said(**at), Said::Value(_)));
    lines.extend(values.map(|at| (*at, Line::Show)));
    let judged = judge(package, copy, &originals, &places, &lines, line)?;

    // What rustc refuses never stands in code, so nothing depends on the answer.
    let unsteady = unsteady.into_iter().filter(|(at, _)| {
        !matches!(
            judged.get(&(*at, Line::Check)),
            None | Some(Verdict::Refused(_))
        )
    });
    counts.unsteady = unsteady.map(|(_, line)| line).collect();
    let mut records = BTreeMap::new();
    let mut yes = Vec::new();
    for at in asked {
        let question = &questions[at];
        let text = question.text();
        let verdict = &judged[&(at, Line::Check)];
        let is_has = question.kind == Kind::Has;
        let kind = match (is_has, question.is_inside()) {
            (true, true) => "has, in generic code",
            (true, false) => "has",
            (false, true) => "value, in generic code",
            (false, false) => "value",
        };
        let rustc = match (verdict, said(at)) {
            (Verdict::Refused(codes), _) => format!("refused {}", codes.iter().join(" ")),
            (verdict, own) if is_has => {
                let is_no = matches!(own, Said::Has { holds: false, .. });
                match matches!(verdict, Verdict::Same) != is_no {
                    true => "yes".to_string(),
                    false => "no".to_string(),
                }
            }
            (Verdict::Same, _) => match &judged[&(at, Line::Show)] {
                Verdict::Other(found) => found.clone(),
                other => format!("refused {other:?}"),
            },
            (Verdict::Other(found), _) => found.clone(),
        };
        let is_refused = rustc.starts_with("refused");
        let is_right = match (said(at), verdict) {
            (Said::Torn(_), _) => false,
            (Said::Lacks, Verdict::Refused(codes)) => codes.contains("E0277"),
            (Said::Lacks, _) => false,
            // Both write the same type, so what has no value for one has none for the other.
            (Said::Value(own), Verdict::Same) => {
                own.matches(" as ").count() == rustc.matches(" as ").count()
            }
            (_, verdict) => matches!(verdict, Verdict::Same),
        };
        let tally = counts.of(kind);
        match said(at) {
            Said::Lacks if is_right => tally.right += 1,
            Said::Torn(_) => tally.wrong += 1,
            _ if is_refused => tally.refused += 1,
            Said::Open(_) => tally.open += 1,
            _ if is_right => tally.right += 1,
            _ => tally.wrong += 1,
        }
        match said(at) {
            Said::Torn(both) => counts.wrong.push(format!("{text}\ttwo answers: {both}")),
            _ if is_refused => {}
            Said::Open(cause) => counts.open.entry(cause.clone()).or_default().push(text),
            own if !is_right => {
                let line = format!("{text}\tploke: {own:?}\trustc: {rustc}");
                counts.wrong.push(line);
            }
            Said::Has { holds: true, by } if *by != By::Other => yes.push(at),
            _ => {}
        }
        records.insert(at, rustc);
    }
    let which = compare_impls(
        package,
        copy,
        questions,
        &answers,
        (yes, marks),
        &mut counts,
    )?;
    save(
        package,
        copy,
        questions,
        (&answers, &costs),
        &records,
        &which,
    )?;
    Ok(counts)
}

/// One line of JSON for each question.
fn save(
    package: &str,
    copy: &Path,
    questions: &[Question],
    (answers, costs): (&[Option<Said>], &[Cost]),
    rustc: &BTreeMap<usize, String>,
    which: &BTreeMap<usize, String>,
) -> Result<(), XtaskError> {
    let folder = Path::new(match next_solver::is_on() {
        true => "target/compare-questions-newer",
        false => "target/compare-questions",
    });
    std::fs::create_dir_all(folder).map_err(|e| failed(folder.display(), e))?;
    let path = folder.join(format!("{package}.jsonl"));
    let file = std::fs::File::create(&path).map_err(|e| failed(path.display(), e))?;
    let mut file = std::io::BufWriter::new(file);
    for (at, judged) in rustc {
        let question = &questions[*at];
        let (source, end) = &question.place;
        let said = answers[*at].as_ref();
        let ploke = match said {
            Some(Said::Has { holds: true, .. }) => "yes".to_string(),
            Some(Said::Has { .. }) => "no".to_string(),
            Some(Said::Value(text)) => text.clone(),
            Some(Said::Lacks) => "no such trait".to_string(),
            Some(Said::Open(cause)) => format!("open: {cause}"),
            other => format!("{other:?}"),
        };
        let by = match said {
            Some(Said::Has {
                by: By::Impl(number),
                ..
            }) => Some(format!("impl {number}")),
            Some(Said::Has { by: By::Bound, .. }) => Some("bound".to_string()),
            _ => None,
        };
        let value = match &question.kind {
            Kind::Has => None,
            Kind::Value(name) => Some(name),
        };
        let line = serde_json::json!({
            "package": package,
            "file": source.strip_prefix(copy).unwrap_or(source),
            // Where the module ends in the file, if it is not the whole file.
            "module_end": end,
            "params": question.around.params,
            "where": question.around.predicates,
            "type": question.ty,
            "trait": question.of_trait,
            "assoc": value,
            "rustc": judged,
            "ploke": ploke,
            "ploke_by": by,
            "rustc_by": which.get(at),
            "nanos": costs[*at].nanos as u64,
            "work": costs[*at].spent.work,
            "depth": costs[*at].spent.depth,
        });
        writeln!(file, "{line}").map_err(|e| failed(path.display(), e))?;
    }
    file.flush().map_err(|e| failed(path.display(), e))
}

fn write_all(sources: &BTreeMap<PathBuf, String>) -> Result<(), XtaskError> {
    sources.iter().try_for_each(|(file, text)| {
        std::fs::write(file, text).map_err(|e| failed(file.display(), e))
    })
}

/// What to write into the impls and traits of a package, so that rustc says which one it takes.
struct Marks {
    /// The file, the byte, the name of the trait and the text.
    edits: Vec<(PathBuf, usize, String, String)>,
}

/// Asks which impl it is, for traits that only have impls that are written in the package. Returns what rustc says.
fn compare_impls(
    package: &str,
    copy: &Path,
    questions: &[Question],
    answers: &[Option<Said>],
    (mut asked, marks): (Vec<usize>, Marks),
    counts: &mut Counts,
) -> Result<BTreeMap<usize, String>, XtaskError> {
    let mut left: BTreeSet<&str> = marks.edits.iter().map(|edit| &edit.2[..]).collect();
    asked.retain(|at| {
        let Question { ty, of_trait, .. } = &questions[*at];
        // The mark of a trait is only there for types that are `Sized`.
        left.contains(last_name(of_trait)) && !ty.starts_with("dyn ") && !of_trait.contains(" + ")
    });
    let files = marks.edits.iter().map(|edit| (edit.0.clone(), None));
    let files = files.chain(questions.iter().map(|asked| asked.place.clone()));
    let originals = sources(&files.collect_vec())?;
    for _ in 0..30 {
        let edits = marks.edits.iter();
        let edits = edits.filter(|edit| left.contains(&edit.2[..]));
        let mut by_file: BTreeMap<&PathBuf, BTreeMap<usize, &str>> = BTreeMap::new();
        for (file, byte, _, text) in edits {
            by_file.entry(file).or_default().insert(*byte, text);
        }
        let mut marked = originals.clone();
        for (file, edits) in &by_file {
            let text = marked.get_mut(*file).expect("read before");
            for (byte, new) in edits.iter().rev() {
                text.insert_str(*byte, new);
            }
        }
        let moved = questions.iter().map(|asked| {
            let (file, end) = &asked.place;
            let end = end.map(|end| {
                let edits = by_file.get(file).into_iter().flatten();
                let before = edits.filter(|(byte, _)| **byte < end);
                end + before.map(|(_, new)| new.len()).sum::<usize>()
            });
            (file.clone(), end)
        });
        let places = moved.collect_vec();
        write_all(&marked)?;
        let errors = check_with(copy, FLAGS)?;
        if !errors.is_empty() {
            // A macro made another impl of one of these traits, or the name is that of a trait elsewhere.
            let is_in_word = |char: char| char.is_alphanumeric() || char == '_';
            let words = errors.iter();
            let words: BTreeSet<&str> = words
                .flat_map(|error| error.text.split(|char| !is_in_word(char)))
                .collect();
            // `dyn Shape + 'a` is not `Sized`, and rustc does not accept the mark in its impl.
            let refused = marks.edits.iter().filter(|(_, _, _, text)| {
                let mark = text.trim();
                errors.iter().any(|error| error.text.contains(mark))
            });
            let refused: BTreeSet<&str> = refused.map(|edit| &edit.2[..]).collect();
            let count = left.len();
            left.retain(|name| !words.contains(name) && !refused.contains(name));
            if left.len() == count {
                return Err(failed(package, &errors[0].text));
            }
            continue;
        }
        asked.retain(|at| left.contains(last_name(&questions[*at].of_trait)));
        let line = |(at, _): (usize, Line)| {
            let question = &questions[at];
            let (ty, of_trait) = (&question.ty, &question.of_trait);
            let code =
                format!("let _: () = core::marker::PhantomData::<<{ty} as {of_trait}>::{WHICH}>;");
            question.for_rustc(&format!("ploke_which{at}"), &code)
        };
        let lines = asked.iter().map(|at| (*at, Line::Which)).collect_vec();
        let judged = judge(package, copy, &marked, &places, &lines, line)?;
        write_all(&originals)?;
        let mut which = BTreeMap::new();
        for ((at, _), verdict) in judged {
            let Verdict::Other(found) = verdict else {
                counts.of("which impl").refused += 1;
                continue;
            };
            let Some(Said::Has { by, .. }) = &answers[at] else {
                continue;
            };
            let expected = match by {
                By::Impl(number) => found == format!("[(); {number}]"),
                By::Bound | By::Other => found.contains(WHICH),
            };
            let kind = match by {
                By::Impl(_) => "which impl",
                _ => "by a bound",
            };
            match expected {
                true => counts.of(kind).right += 1,
                false => {
                    counts.of(kind).wrong += 1;
                    let text = questions[at].text();
                    counts
                        .wrong
                        .push(format!("{text}\tploke: by {by:?}\trustc: {found}"));
                }
            }
            which.insert(at, found);
        }
        return Ok(which);
    }
    Err(failed(package, "the impls could not be marked"))
}

/// `Shape` of `crate::a::Shape<T>`.
fn last_name(path: &str) -> &str {
    let path = path.split('<').next().unwrap_or(path);
    path.rsplit("::").next().unwrap_or(path).trim()
}

#[derive(Debug)]
enum Verdict {
    /// Without an error.
    Same,
    /// It has another type, this one.
    Other(String),
    /// With these codes.
    Refused(BTreeSet<String>),
}

/// The type in "found struct `PhantomData<Vec<u8>>`".
fn found_in(error: &str) -> String {
    let error = error
        .split_whitespace()
        .filter(|word| *word != "|")
        .join(" ");
    let start = "PhantomData<";
    let Some(at) = error
        .rfind(&format!("found struct `{start}"))
        .or(error.rfind(start))
    else {
        return String::new();
    };
    let found = &error[at..];
    let found = &found[found.find(start).expect("just found") + start.len()..];
    let end = found.find('`').unwrap_or(found.len());
    let found = &found[..end];
    found.strip_suffix('>').unwrap_or(found).to_string()
}

fn judge(
    package: &str,
    copy: &Path,
    sources: &BTreeMap<PathBuf, String>,
    places: &[ModulePlace],
    asked: &[(usize, Line)],
    line: impl Fn((usize, Line)) -> String,
) -> Result<BTreeMap<(usize, Line), Verdict>, XtaskError> {
    let of_lines = asked.iter().map(|(at, _)| places[*at].clone());
    let of_lines = of_lines.collect_vec();
    let mut left = (0..asked.len()).collect_vec();
    let mut verdicts = BTreeMap::new();
    let mut others: HashMap<usize, String> = HashMap::new();
    for round in 0.. {
        let helper = "extern crate std as ploke_std;";
        let lines = write_questions(sources, &of_lines, &left, helper, |at| line(asked[at]))?;
        let mut refused: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
        others.clear();
        for error in check_with(copy, FLAGS)? {
            let place = error.places.iter().find_map(|place| lines.get(place));
            let Some(at) = place else {
                // An endless question ends rustc, sometimes without a word about where it is.
                let mut some = &left[..];
                while some.len() > 1 {
                    let (first, second) = some.split_at(some.len() / 2);
                    let lines =
                        write_questions(sources, &of_lines, first, helper, |at| line(asked[at]))?;
                    let is_placed = |error: &RustcError| {
                        error.places.iter().any(|place| lines.contains_key(place))
                    };
                    let has_it = !check_with(copy, FLAGS)?.iter().all(is_placed);
                    some = if has_it { first } else { second };
                }
                let [at] = some else {
                    return Err(failed(package, error.text));
                };
                let code = error.code.unwrap_or("without a place".to_string());
                refused.insert(*at, BTreeSet::from([code]));
                break;
            };
            match error.code.as_deref() {
                // `fn(&u8)` and `fn(&'a u8)` are the same without lifetimes.
                Some("E0308") if !error.text.contains("more general") => {
                    others.insert(*at, found_in(&error.text));
                }
                code => {
                    let codes = refused.entry(*at).or_default();
                    codes.insert(code.unwrap_or("without a code").to_string());
                }
            }
        }
        if refused.is_empty() {
            break;
        }
        // Some errors, such as an endless question, hide all others.
        if round == 300 {
            return Err(failed(package, "rustc still refuses questions"));
        }
        left.retain(|at| !refused.contains_key(at));
        for (at, codes) in refused {
            verdicts.insert(asked[at], Verdict::Refused(codes));
        }
    }
    for at in left {
        let verdict = others.remove(&at).map_or(Verdict::Same, Verdict::Other);
        verdicts.insert(asked[at], verdict);
    }
    write_all(sources)?;
    Ok(verdicts)
}

pub(super) fn graph_of(copy: &Path) -> Result<(ParsedCodeGraph, Vec<ModuleTree>), XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let mut output = syn_parser::try_run_phases_and_merge(copy).map_err(|e| {
        // The line is one of our questions, and is gone when somebody reads this.
        let text = e.to_string();
        let place = text.rsplit_once("(file: ").and_then(|(_, place)| {
            let (file, line) = place.trim_end().trim_end_matches(')').rsplit_once(':')?;
            Some((std::fs::read_to_string(file).ok()?, line.parse().ok()?))
        });
        let line = place.and_then(|(code, line): (String, usize)| {
            code.lines().nth(line - 1).map(str::to_string)
        });
        error(&format!("{text}\n{}", line.unwrap_or_default()))
    })?;
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph();
    Ok((graph.ok_or_else(|| error(&"no graph"))?, trees))
}

type Answers = Vec<Option<Said>>;

/// Lines about answers that changed, each with the number of the question.
type Unsteady = Vec<(usize, String)>;

/// The answers of ploke, also in other orders and with other limits.
fn read(
    copy: &Path,
    questions: &[Question],
    counts: &mut Counts,
) -> Result<(Answers, Vec<Cost>, Unsteady), XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let (graph, trees) = graph_of(copy)?;
    let tree = graph.library_tree(&trees);
    let library = tree.ok_or_else(|| error(&"no library"))?.root();
    let at = trees.iter().position(|tree| tree.root() == library);
    let at = at.expect("the library is one of the trees");
    let new = || -> Result<Impls<'_>, XtaskError> {
        let mut impls = super::standard::impls_of_trees(&graph, &trees).map_err(|e| error(&e))?;
        Ok(impls.swap_remove(at))
    };
    let asker = Asker::new(&graph, &trees[at], questions);
    let count = questions.len();
    if next_solver::is_on() {
        return asker.with_newer(&new()?, counts);
    }
    // Nothing is kept from question to question here.
    let mut impls = new()?;
    let mut alone = Vec::with_capacity(count);
    let mut costs = Vec::with_capacity(count);
    for at in 0..count {
        impls.forget();
        let (said, cost) = asker.one(&impls, at)?;
        alone.push(said);
        costs.push(cost);
    }
    for (at, said) in alone.iter().enumerate() {
        if matches!(said, Some(Said::Open(cause)) if cause == "too deep") {
            counts.deep.push(questions[at].text());
        }
    }
    let mut unsteady = Unsteady::new();
    let mut compare = |order: &str, others: Answers, only_decided: bool| {
        for (at, (own, other)) in alone.iter().zip(&others).enumerate() {
            let is_open = |said: &Option<Said>| matches!(said, Some(Said::Open(_)) | None);
            let is_same = own == other
                || match only_decided {
                    true => is_open(other) || is_open(own),
                    false => is_open(own) && is_open(other),
                };
            if !is_same {
                let text = questions[at].text();
                let line = format!("{text}\t{order}\talone {own:?}\tthen {other:?}");
                unsteady.push((at, line));
            }
        }
    };
    let mut kept = Vec::with_capacity(count);
    impls.forget();
    let forward = (0..count).map(|at| {
        let (said, cost) = asker.one(&impls, at)?;
        kept.push(cost);
        Ok(said)
    });
    let forward = forward.collect::<Result<_, XtaskError>>()?;
    compare("in order", forward, false);
    impls.forget();
    let back = (0..count).rev().map(|at| Ok(asker.one(&impls, at)?.0));
    let mut back = back.collect::<Result<Vec<_>, XtaskError>>()?;
    back.reverse();
    compare("back", back, false);
    impls.forget();
    compare("in 8 threads", asker.in_threads(&impls, 8)?, false);
    // An answer that a limit made would be another one with other limits.
    for (depth, work) in [(3, 20_000), (6, 20_000), (12, 20_000), (48, 30), (48, 300)] {
        let impls = new()?.with_limits(Limits { depth, work });
        let others = (0..count).map(|at| Ok(asker.one(&impls, at)?.0));
        let others = others.collect::<Result<_, XtaskError>>()?;
        compare(&format!("limits {depth} and {work}"), others, true);
    }
    counts.costs = costs_of(questions, &alone, &costs, &kept);
    Ok((alone, costs, unsteady))
}

/// Lines with the median and the most of time, work and depth, and the slowest questions.
fn costs_of(
    questions: &[Question],
    answers: &[Option<Said>],
    alone: &[Cost],
    kept: &[Cost],
) -> Vec<String> {
    let kind_of = |question: &Question| match (&question.kind, question.is_inside()) {
        (Kind::Has, true) => "has, in generic code",
        (Kind::Has, false) => "has",
        (Kind::Value(_), true) => "value, in generic code",
        (Kind::Value(_), false) => "value",
    };
    let mut lines = Vec::new();
    let kinds: BTreeSet<_> = questions.iter().map(kind_of).collect();
    for kind in kinds {
        for (how, costs) in [("alone", alone), ("kept", kept)] {
            let own = costs.iter().zip(questions).zip(answers);
            let own = own.filter(|((_, asked), said)| said.is_some() && kind_of(asked) == kind);
            let own = own.map(|((cost, _), _)| *cost).collect_vec();
            let of = |part: fn(&Cost) -> u128| {
                let sorted = own.iter().map(part).sorted().collect_vec();
                let at = |at: usize| sorted.get(at).copied().unwrap_or_default();
                (at(sorted.len() / 2), at(sorted.len().saturating_sub(1)))
            };
            let (nanos, work, depth) = (
                of(|cost| cost.nanos),
                of(|cost| cost.spent.work as u128),
                of(|cost| cost.spent.depth as u128),
            );
            lines.push(format!(
                "cost\t{kind}\t{how}\t{} questions\tus {:.1} / {:.1}\twork {} / {}\tdepth {} / {}",
                own.len(),
                nanos.0 as f64 / 1000.0,
                nanos.1 as f64 / 1000.0,
                work.0,
                work.1,
                depth.0,
                depth.1
            ));
        }
    }
    let slowest = (0..questions.len()).sorted_by_key(|at| std::cmp::Reverse(alone[*at].nanos));
    for at in slowest.take(10) {
        let Cost { nanos, spent } = alone[at];
        lines.push(format!(
            "slow\t{} us\twork {}\tdepth {}\t{}\t{:?}",
            nanos / 1000,
            spent.work,
            spent.depth,
            questions[at].text(),
            answers[at]
        ));
    }
    lines
}

struct Asker<'q, 'a> {
    graph: &'a ParsedCodeGraph,
    questions: &'q [Question],
    /// The struct of each question.
    nodes: HashMap<usize, &'a StructNode>,
    /// The paths of the items of the package.
    paths: HashMap<AnyNodeId, String>,
    impls: HashMap<AnyNodeId, usize>,
}

impl<'q, 'a> Asker<'q, 'a> {
    fn new(graph: &'a ParsedCodeGraph, tree: &ModuleTree, questions: &'q [Question]) -> Self {
        let parents = parents(tree);
        let path_of = |id: AnyNodeId, name: &str| {
            let module = &tree.modules()[parents.get(&id)?];
            Some((id, format!("{}::{name}", module.path.join("::"))))
        };
        let types = graph.defined_types().iter();
        let types = types.filter_map(|node| path_of(node.any_id(), node.name()));
        let traits = graph.traits().iter();
        let traits = traits.filter_map(|node| path_of(node.id.into(), &node.name));
        let nodes = graph.defined_types().iter().filter_map(|node| {
            let TypeDefNode::Struct(node) = node else {
                return None;
            };
            let number = node.name.strip_prefix("PlokeAsk")?;
            Some((number.parse().ok()?, node))
        });
        let impls = graph.impls().iter().enumerate();
        Self {
            graph,
            questions,
            nodes: nodes.collect(),
            paths: types.chain(traits).collect(),
            impls: impls.map(|(at, node)| (node.id.into(), at)).collect(),
        }
    }

    fn in_threads(&self, impls: &Impls<'a>, threads: usize) -> Result<Answers, XtaskError> {
        let count = self.questions.len();
        std::thread::scope(|scope| {
            let parts = (0..threads).map(|thread| {
                scope.spawn(move || {
                    let own = (thread..count).step_by(threads);
                    let own = own.map(|at| Ok((at, self.one(impls, at)?.0)));
                    own.collect::<Result<Vec<_>, XtaskError>>()
                })
            });
            let mut answers = vec![None; count];
            for part in parts.collect_vec() {
                for (at, said) in part.join().expect("no panic")? {
                    answers[at] = said;
                }
            }
            Ok(answers)
        })
    }

    /// The answers of rustc's newer solver, each without what it knows from those before.
    fn with_newer(
        &self,
        impls: &Impls<'a>,
        counts: &mut Counts,
    ) -> Result<(Answers, Vec<Cost>, Unsteady), XtaskError> {
        let error = |e: syn_parser::error::SynParserError| failed("the program", e);
        let newer = Newer::new(impls, "PlokeAsk").map_err(error)?;
        let all = |forget: bool| {
            let mut answers = Answers::new();
            let mut costs = Vec::new();
            let mut translate = std::time::Duration::ZERO;
            for at in 0..self.questions.len() {
                if forget {
                    newer.forget();
                }
                let (said, times) = self.one_newer(impls, &newer, at)?;
                translate += times.translate;
                answers.push(said);
                costs.push(Cost {
                    nanos: times.solve.as_nanos(),
                    spent: Spent::default(),
                });
            }
            Ok::<_, XtaskError>((answers, costs, translate))
        };
        let (alone, costs, translate) = all(true)?;
        newer.forget();
        let (forward, kept, _) = all(false)?;
        let mut unsteady = Unsteady::new();
        for (at, (own, other)) in alone.iter().zip(&forward).enumerate() {
            if own != other {
                let text = self.questions[at].text();
                unsteady.push((at, format!("{text}\talone {own:?}\tthen {other:?}")));
            }
        }
        counts.costs = costs_of(self.questions, &alone, &costs, &kept);
        let asked = alone.iter().flatten().count().max(1);
        counts.costs.push(format!(
            "translation\tprogram {:.1} ms\ta question {:.1} us",
            newer.made_in.as_secs_f64() * 1e3,
            translate.as_secs_f64() * 1e6 / asked as f64,
        ));
        let lost = newer.lost().into_iter();
        counts
            .costs
            .extend(lost.map(|line| format!("lost\t{line}")));
        Ok((alone, costs, unsteady))
    }

    fn one_newer(
        &self,
        impls: &Impls<'a>,
        newer: &Newer,
        at: usize,
    ) -> Result<(Option<Said>, Times), XtaskError> {
        let error = |e: syn_parser::error::SynParserError| failed(self.questions[at].text(), e);
        let Some(node) = self.nodes.get(&at).copied() else {
            return Ok((None, Times::default()));
        };
        let params = next_solver::params_of(&node.generic_params);
        let known = impls.bounds_in(node.id.into()).map_err(error)?;
        let ty_of = |at: usize| impls.type_in(node.id.into(), node.fields[at].type_id);
        let ty = ty_of(0).map_err(error)?;
        if let Kind::Value(_) = self.questions[at].kind {
            let (value, times) = newer.value(&params, &known, &ty);
            let said = match value {
                next_solver::Value::Lacks => Said::Lacks,
                next_solver::Value::Open(cause) => Said::Open(cause),
                next_solver::Value::Is(value) => {
                    let text = self.text(impls, &node.generic_params, &value);
                    let mut words = text.split(|char: char| !char.is_alphanumeric() && char != '_');
                    match words.any(|word| word == "_") {
                        true => Said::Open("a part that is not known".to_string()),
                        false => Said::Value(text),
                    }
                }
            };
            return Ok((Some(said), times));
        }
        let Ty::Object(goals) = ty_of(1).map_err(error)? else {
            return Ok((None, Times::default()));
        };
        let goals = goals.iter().map(|goal| goal.of_object(&ty)).collect_vec();
        let (said, times) = newer.holds(&params, &known, &goals);
        let has = |holds| Said::Has {
            holds,
            by: By::Other,
        };
        let said = match said {
            next_solver::Said::Yes => has(true),
            next_solver::Said::No => has(false),
            next_solver::Said::Open(cause) => Said::Open(cause),
        };
        Ok((Some(said), times))
    }

    fn text(&self, impls: &Impls<'a>, params: &[GenericParamNode], ty: &Ty) -> String {
        let name = |id: AnyNodeId| {
            let mut params = params.iter();
            match params.find(|param| AnyNodeId::from(param.id) == id) {
                Some(param) => param.kind.name().unwrap_or("_").to_string(),
                None => self.paths.get(&id).cloned().unwrap_or("_".to_string()),
            }
        };
        impls.text_with(ty, &name)
    }

    fn open(&self, impls: &Impls<'a>, doubts: &[Doubt]) -> Said {
        Said::Open(match doubts.first() {
            _ if doubts.contains(&Doubt::TooDeep) => "too deep".to_string(),
            Some(Doubt::Macro(id)) => {
                let mut calls = self.graph.macro_calls().iter();
                let call = calls.find(|call| call.id == *id);
                let name = call.map(|call| call.path.join("::"));
                format!("macro {}", name.unwrap_or_default())
            }
            Some(doubt) => impls.reason(doubt),
            None => "no cause".to_string(),
        })
    }

    /// `None` if ploke does not have the question.
    fn one(&self, impls: &Impls<'a>, at: usize) -> Result<(Option<Said>, Cost), XtaskError> {
        let error = |e: syn_parser::error::SynParserError| failed(self.questions[at].text(), e);
        let Some(node) = self.nodes.get(&at).copied() else {
            return Ok((None, Cost::default()));
        };
        let known = impls.bounds_in(node.id.into()).map_err(error)?;
        let ty_of = |at: usize| impls.type_in(node.id.into(), node.fields[at].type_id);
        let ty = ty_of(0).map_err(error)?;
        if let Kind::Value(_) = self.questions[at].kind {
            let start = Instant::now();
            let (value, spent) = impls.normal_with_steps(&known, &ty).map_err(error)?;
            let nanos = start.elapsed().as_nanos();
            let said = self.value(impls, &known, node, value).map_err(error)?;
            return Ok((Some(said), Cost { nanos, spent }));
        }
        let Ty::Object(goals) = ty_of(1).map_err(error)? else {
            return Ok((None, Cost::default()));
        };
        let goals = goals.iter().map(|goal| goal.of_object(&ty)).collect_vec();
        let start = Instant::now();
        let (whole, spent) = impls.hold_with_steps(&known, &goals).map_err(error)?;
        let nanos = start.elapsed().as_nanos();
        let cost = Cost { nanos, spent };
        let Some(Goal::Has(_, of_trait)) = goals.first() else {
            return Ok((None, Cost::default()));
        };
        let first = impls.holds(&known, &ty, of_trait).map_err(error)?;
        let said = match (whole, first) {
            (Err(doubts), _) => self.open(impls, &doubts),
            (Ok(true), Answer::Yes(proof)) => {
                let by = match proof {
                    Proof::Impl(ImplKey::Own(id)) => By::Impl(self.impls[&id.into()]),
                    Proof::Bound => By::Bound,
                    Proof::Impl(ImplKey::Std(_)) | Proof::Language => By::Other,
                };
                Said::Has { holds: true, by }
            }
            (Ok(false), first) if goals.len() > 1 || first == Answer::No => Said::Has {
                holds: false,
                by: By::Other,
            },
            (whole, first) => Said::Torn(format!("{whole:?} and {first:?}")),
        };
        Ok((Some(said), cost))
    }

    fn value(
        &self,
        impls: &Impls<'a>,
        known: &[Goal],
        node: &StructNode,
        value: Ty,
    ) -> Result<Said, syn_parser::error::SynParserError> {
        if let Ty::Assoc(of) = &value {
            match impls.holds(known, &of.subject, &of.of_trait)? {
                Answer::Yes(_) => {}
                Answer::No => return Ok(Said::Lacks),
                Answer::Undecided(doubts) => return Ok(self.open(impls, &doubts)),
            }
            // The type alone does not say whether it has no value or whether that is not known.
            let is_itself = Goal::Equal((**of).clone(), value.clone());
            if let Err(doubts) = impls.hold(known, &[is_itself])? {
                return Ok(self.open(impls, &doubts));
            }
        }
        // A limit can end this before each part has its value, and the type does not say so.
        if impls.normal_with_steps(known, &value)?.0 != value {
            return Ok(Said::Open("too deep".to_string()));
        }
        let text = self.text(impls, &node.generic_params, &value);
        let mut words = text.split(|char: char| !char.is_alphanumeric() && char != '_');
        Ok(match words.any(|word| word == "_") {
            true => Said::Open("a part that is not known".to_string()),
            false => Said::Value(text),
        })
    }
}

/// `type PlokeWhich = [(); 7];` for each impl of a trait of the package, and the declaration in the trait. The numbers are
/// those of the impls in the graph.
fn marks(copy: &Path) -> Result<Marks, XtaskError> {
    let error = |e: &dyn std::fmt::Display| failed(copy.display(), e);
    let (graph, trees) = graph_of(copy)?;
    let tree = graph.library_tree(&trees);
    let tree = tree.ok_or_else(|| error(&"no library"))?;
    let parents = parents(tree);
    let written = |span: ItemSpan| -> Option<Range<usize>> {
        match span {
            ItemSpan::Written { place, call: None } => Some(place.range()),
            _ => None,
        }
    };
    let file_of = |id: AnyNodeId| {
        let module = &tree.modules()[parents.get(&id)?];
        Some(place_of(tree, &parents, module)?.0)
    };
    let types: HashMap<_, _> = graph.type_graph().iter().map(|n| (n.id(), n)).collect();
    // Of these, not every impl can be marked.
    let mut partly: BTreeSet<&str> = BTreeSet::new();
    let mut own: BTreeSet<&str> = BTreeSet::new();
    let mut edits = Vec::new();
    for node in graph.traits() {
        let Some(file) = file_of(node.id.into()) else {
            continue;
        };
        let is_first = own.insert(&node.name);
        match written(node.span) {
            Some(range) if is_first => {
                let text = format!("type {WHICH} where Self: Sized; ");
                edits.push((file, range.end - 1, node.name.clone(), text));
            }
            _ => drop(partly.insert(&node.name)),
        }
    }
    for (at, node) in graph.impls().iter().enumerate() {
        let of_trait = node.trait_type.and_then(|id| types.get(&id.into()));
        let (Some(file), Some(TypeNode::TraitRef(of_trait))) = (file_of(node.id.into()), of_trait)
        else {
            continue;
        };
        let name = of_trait.path.last().filter(|name| own.contains(&name[..]));
        let Some(name) = name else {
            continue;
        };
        match written(node.span) {
            Some(range) if !node.is_negative => {
                let text = format!("type {WHICH} = [(); {at}]; ");
                edits.push((file, range.end - 1, name.clone(), text));
            }
            _ => drop(partly.insert(name)),
        }
    }
    edits.retain(|edit| !partly.contains(&edit.2[..]));
    Ok(Marks { edits })
}

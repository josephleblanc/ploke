//! `cargo xtask count-calls [dir] [--uses <file> | --causes]`: what is known of each call that is written in a package or
//! workspace. With `--causes`, also where the type that is not known of each open `x.name()` was born, and why.
//!
//! What may run has to be known for every call before code can be kept away from a function, so a call that is not known
//! counts as one that may reach anything. Calls that nobody writes, such as `Drop` and operators, are not counted.
//!
//! `--uses` writes one line for each use in code, to compare two versions of ploke.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use std::path::Path;

use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, Target, uses_of_all};
use ploke_db::package_links::LinkGap;
use ploke_db::{Database, DbError, to_uuid};
use ploke_transform::schema::body_uses::Meant;
use ploke_transform::transform::Together;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::code::Expanded;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, CodeUse, Lead, LeadTo, TypeGap,
};
use syn_parser::{ParseWorkspaceConfig, parse_workspace_with_packages};

use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::reach::crates_of;
use crate::scripts::Scripts;
use crate::std_record::known_packages;

mod causes;
mod library;
mod packages;

use causes::{Causes, Told};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    One,
    /// One of a complete list.
    OneOf,
    /// A path into a package that is not stored.
    Outside,
    Unknown,
}

type Counts = BTreeMap<(&'static str, Outcome, String), usize>;

const CALLS: &str = "calls";
/// The causes that are listed.
const MOST_CAUSES: usize = 60;
const VALUES: &str = "functions that are named and not called";

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    if let [dir, option] = &args[..]
        && option == "--packages"
    {
        return packages::run(dir, false);
    }
    if let [dir, option, last] = &args[..]
        && option == "--packages"
        && last == "--causes"
    {
        return packages::run(dir, true);
    }
    if args == ["--std"] {
        return library::run(false);
    }
    if args == ["--std", "--mir"] {
        return library::run(true);
    }
    let (dir, uses, causes) = match &args[..] {
        [] => (".", None, false),
        [only] if only == "--causes" => (".", None, true),
        [dir] => (&dir[..], None, false),
        [dir, option] if option == "--causes" => (&dir[..], None, true),
        [dir, option, file] if option == "--uses" => (&dir[..], Some(file), false),
        _ => {
            return Err(XtaskError::new(
                "Usage: cargo xtask count-calls [dir] [--uses <file> | --causes], or count-calls <dir> --packages [--causes], or count-calls --std",
            ));
        }
    };
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let known = known_packages()?;
    let parsed = parse_workspace_with_packages(&root, &ParseWorkspaceConfig::default(), known);
    let parsed = parsed.map_err(|e| failed(dir, e))?;
    print!(
        "{}",
        Scripts::of(&parsed, known.script_problems()).text(&root)
    );

    let mut counts = Counts::new();
    let mut lines = Vec::new();
    let mut types = Types::default();
    // Where each type that is not known was born, for the calls that are open.
    let (mut open, mut erased) = (Causes::default(), Causes::default());
    let mut expanded: BTreeMap<String, usize> = BTreeMap::new();
    let crates = crates_of(&parsed)?;
    let together = Together::read(&crates).map_err(|e| failed(dir, e))?;
    for (at, (package, (graph, trees))) in parsed.crates.iter().zip(&crates).enumerate() {
        for (_, call) in graph
            .graph
            .codes
            .iter()
            .flat_map(|code| code.macro_calls.iter())
        {
            let outcome = match call.made {
                Expanded::Not(why) => format!("not expanded, {why:?}"),
                _ => "expanded".to_string(),
            };
            *expanded.entry(outcome).or_default() += 1;
        }
        let code = together
            .code_of(at)
            .map_err(|e| failed(&package.crate_context.name, e))?;
        code.bodies.iter().for_each(|body| types.add(body));
        if causes {
            let name = &package.crate_context.name;
            let mut told = Told::new(&root, graph, trees, &mut open, &mut erased);
            code.bodies.iter().for_each(|body| told.add(name, body));
        }
        if uses.is_some() {
            for body in &code.bodies {
                let owner = body.owner;
                let line = |one: &CodeUse<'_>| {
                    let CodeUse {
                        place,
                        kind,
                        path,
                        leads,
                    } = one;
                    format!(
                        "{owner:?} {}..{} {kind:?} {} {leads:?}",
                        place.start,
                        place.end,
                        path.join("::")
                    )
                };
                lines.extend(body.uses.iter().map(line));
            }
        }
        // These have no row: what such an item does belongs to the function around it.
        let uses = code.bodies.iter().flat_map(|body| &body.uses);
        let inner = uses.filter(|one| match &one.leads {
            Answer::All(found) => {
                one.kind == UseKind::Call
                    && !found.is_empty()
                    && found.iter().all(|lead| lead.to == LeadTo::InCode)
            }
            Answer::AtLeast(_) => false,
        });
        let key = (CALLS, Outcome::One, "in the code itself".to_string());
        *counts.entry(key).or_default() += inner.count();
    }

    drop(together);
    drop(crates);
    if let Some(file) = uses {
        lines.sort_unstable();
        std::fs::write(file, lines.join("\n") + "\n").map_err(|e| failed(file, e))?;
    }

    let db = Database::init_with_schema().map_err(|e| failed("the database", e))?;
    db.store_workspace(parsed).map_err(|e| failed(dir, e))?;
    let functions = functions(&db).map_err(|e| failed("the database", e))?;
    let macros =
        count_stored(&db, &functions, &mut counts).map_err(|e| failed("the database", e))?;

    for (group, all) in &counts.iter().chunk_by(|((group, ..), _)| *group) {
        let all = all.collect_vec();
        let total: usize = all.iter().map(|(_, count)| **count).sum();
        println!("{group}: {total}");
        for (outcome, part) in &all.iter().chunk_by(|((_, outcome, _), _)| *outcome) {
            let part = part
                .sorted_by_key(|(_, count)| usize::MAX - **count)
                .collect_vec();
            let sum: usize = part.iter().map(|(_, count)| **count).sum();
            let share = 100.0 * sum as f64 / total as f64;
            let causes = part
                .iter()
                .map(|((.., cause), count)| format!("{cause} {count}"));
            println!("  {outcome:?} {sum} ({share:.1}%): {}", causes.format(", "));
        }
    }
    types.print();
    if causes {
        open.print("open `x.name()` by root cause");
        erased.print("conversions and calls of a value whose type is not known, by root cause");
    }
    let made: usize = expanded.values().sum();
    println!("macro calls in code, with those that calls make: {made}");
    for (why, count) in expanded
        .iter()
        .sorted_by_key(|(_, count)| usize::MAX - **count)
    {
        println!("  {why}: {count}");
    }
    println!("macro calls in code that are not expanded, by item: {macros}");

    Ok(())
}

/// The words before the first path, so that `type uuid::Uuid` and `type cozo::Db` count as one cause.
fn without_names(text: &str) -> String {
    let words = text.split_whitespace();
    let words = words.take_while(|word| !word.contains("::"));
    words.collect::<Vec<_>>().join(" ")
}

/// What is known of the types of expressions, and of each `x.name()` because of them.
#[derive(Default)]
struct Types {
    /// By what is known, or why it is not.
    methods: BTreeMap<String, usize>,
    exprs: BTreeMap<&'static str, usize>,
}

impl Types {
    fn add(&mut self, body: &BodyReport<'_>) {
        for (id, _) in body.code.exprs.iter() {
            let cause = match body.types.expr(body.code, id) {
                Answer::All(_) => "known",
                Answer::AtLeast(more) => more.gaps()[0].label(),
            };
            *self.exprs.entry(cause).or_default() += 1;
        }
        let methods = body.uses.iter();
        for one in methods.filter(|one| one.kind == UseKind::MethodCall) {
            let cause = match &one.leads {
                Answer::All(found) => match Lead::named_in(found) {
                    [_] => "known".to_string(),
                    _ => "one of a list".to_string(),
                },
                Answer::AtLeast(more) => match &more.gaps()[0] {
                    BodyCause::NoType(gap) => match &**gap {
                        TypeGap::Name(cause) => format!("name: {}", cause.label()),
                        TypeGap::Macro(why) => format!("macro call: {why:?}"),
                        TypeGap::Doubt(text) => format!("doubt: {}", without_names(text)),
                        gap => gap.label().to_string(),
                    },
                    BodyCause::Doubt(text) => {
                        format!("doubt about the method: {}", without_names(text))
                    }
                    cause => cause.label().to_string(),
                },
            };
            *self.methods.entry(cause).or_default() += 1;
        }
    }

    fn print(&self) {
        let print = |name: &str, all: Vec<(&str, usize)>| {
            let total: usize = all.iter().map(|(_, count)| count).sum();
            println!("{name}: {total}");
            let sorted = all.iter().sorted_by_key(|(_, count)| usize::MAX - *count);
            for (cause, count) in sorted.take(MOST_CAUSES) {
                let share = 100.0 * *count as f64 / total as f64;
                println!("  {count:>7} {share:5.1}%  {cause}");
            }
        };
        let exprs = self.exprs.iter().map(|(cause, count)| (*cause, *count));
        print("types of expressions, by the first cause", exprs.collect());
        let methods = self.methods.iter();
        let methods = methods.map(|(cause, count)| (&cause[..], *count));
        print(
            "`x.name()`, by the cause where its type is not known",
            methods.collect(),
        );
    }
}

fn functions(db: &Database) -> Result<BTreeSet<Target>, DbError> {
    let script = "?[id] := *function{ id @ 'NOW' }\n?[id] := *method{ id @ 'NOW' }";
    let rows = db.raw_query(script)?.rows;
    rows.iter()
        .map(|row| Ok(Target::Item(to_uuid(&row[0])?)))
        .collect()
}

/// Returns the number of macro calls.
fn count_stored(
    db: &Database,
    functions: &BTreeSet<Target>,
    counts: &mut Counts,
) -> Result<usize, DbError> {
    let mut macros = 0;
    for (_, answer) in uses_of_all(db)? {
        let (uses, gaps) = match answer {
            Answer::All(uses) => (uses, Vec::new()),
            Answer::AtLeast(more) => {
                let gaps = more.gaps().to_vec();
                (more.found, gaps)
            }
        };
        // One place can have several meanings, and a gap beside what is known.
        let mut places: BTreeMap<(&'static str, usize, usize), Vec<(Outcome, &str)>> =
            BTreeMap::new();
        let mut add = |group, all: &[Range<usize>], found: (Outcome, &'static str)| {
            for place in all {
                let found_here = places.entry((group, place.start, place.end)).or_default();
                found_here.push(found);
            }
        };
        // With what a function of `std` runs of ours, that function is the one that is named.
        let quiet = uses.iter().filter(|one| {
            let is_call = matches!(
                one.kind,
                UseKind::Call | UseKind::MethodCall | UseKind::Value
            );
            is_call && one.how == Meant::Quiet
        });
        let quiet = quiet.flat_map(|one| one.places.iter().map(|place| (place.start, place.end)));
        let quiet: HashSet<_> = quiet.collect();
        for one in uses {
            let group = match one.kind {
                UseKind::Call | UseKind::MethodCall => CALLS,
                UseKind::Value if functions.contains(&one.target) => VALUES,
                UseKind::Value
                | UseKind::Literal
                | UseKind::Pattern
                | UseKind::MacroCall
                | UseKind::Operator
                | UseKind::Deref
                | UseKind::Drop
                | UseKind::Type
                | UseKind::Impl => continue,
            };
            let found = match (one.how, &one.target) {
                (Meant::AnyImpl, _) => (Outcome::OneOf, "of each impl of a trait"),
                (_, Target::Std(_)) => (Outcome::Outside, "standard library"),
                (_, Target::Item(_)) => (Outcome::One, "an item"),
            };
            add(group, &one.places, found);
        }
        for gap in &gaps {
            let found = match (gap.kind, &gap.cause) {
                (Some(UseKind::MacroCall), _) => {
                    macros += gap.places.len();
                    continue;
                }
                (
                    Some(UseKind::Call | UseKind::MethodCall),
                    Cause::Outside(LinkGap::NotLoaded(_)),
                ) => (Outcome::Outside, "other packages"),
                (Some(UseKind::MethodCall), _) => (Outcome::Unknown, "`x.name()`"),
                (Some(UseKind::Call), Cause::Inside(cause, _)) => {
                    (Outcome::Unknown, cause.as_str())
                }
                (Some(UseKind::Call), Cause::OfTrait) => {
                    (Outcome::Unknown, "of a trait, in another package")
                }
                (Some(UseKind::Call), Cause::Outside(_) | Cause::ThroughAlias) => {
                    (Outcome::Unknown, "not found in another package")
                }
                (Some(UseKind::Call), Cause::OldTypes(_)) => {
                    (Outcome::Unknown, "of types that have changed since")
                }
                (
                    None
                    | Some(
                        UseKind::Value
                        | UseKind::Literal
                        | UseKind::Pattern
                        | UseKind::Operator
                        | UseKind::Deref
                        | UseKind::Drop
                        | UseKind::Type
                        | UseKind::Impl,
                    ),
                    _,
                ) => continue,
            };
            add(CALLS, &gap.places, found);
        }
        for ((group, start, end), found) in places {
            let unknown = found
                .iter()
                .find(|(outcome, _)| *outcome == Outcome::Unknown);
            let (outcome, cause) = match (unknown, &found[..]) {
                (Some(unknown), _) => *unknown,
                (None, [one]) => *one,
                (None, _) if quiet.contains(&(start, end)) => {
                    (Outcome::Outside, "standard library")
                }
                (None, _) => (Outcome::OneOf, "one of a list"),
            };
            let key = (group, outcome, cause.to_string());
            *counts.entry(key).or_default() += 1;
        }
    }
    Ok(macros)
}

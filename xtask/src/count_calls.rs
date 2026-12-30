//! `cargo xtask count-calls [dir] [--uses <file>]`: what is known of each call that is written in a package or workspace.
//!
//! What may run has to be known for every call before code can be kept away from a function, so a call that is not known
//! counts as one that may reach anything. Calls that nobody writes, such as `Drop` and operators, are not counted.
//!
//! `--uses` writes one line for each use in code, to compare two versions of ploke.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, Target, uses_of_all};
use ploke_db::package_links::LinkGap;
use ploke_db::{Database, DbError, to_uuid};
use ploke_transform::schema::body_uses::Meant;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::code::Expanded;
use syn_parser::resolve::type_resolution_v2::bodies::{CodeUse, LeadTo, resolve_types_and_bodies};
use syn_parser::{ParseWorkspaceConfig, parse_workspace_with_packages};

use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::std_record::known_packages;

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
const VALUES: &str = "functions that are named and not called";

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let (dir, uses) = match &args[..] {
        [] => (".", None),
        [dir] => (&dir[..], None),
        [dir, option, file] if option == "--uses" => (&dir[..], Some(file)),
        _ => {
            return Err(XtaskError::new(
                "Usage: cargo xtask count-calls [dir] [--uses <file>]",
            ));
        }
    };
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let known = known_packages()?;
    let parsed = parse_workspace_with_packages(&root, &ParseWorkspaceConfig::default(), known);
    let parsed = parsed.map_err(|e| failed(dir, e))?;

    let mut counts = Counts::new();
    let mut lines = Vec::new();
    let mut expanded: BTreeMap<String, usize> = BTreeMap::new();
    for package in &parsed.crates {
        let output = &package.parser_output;
        let Some(graph) = &output.merged_graph else {
            return Err(failed(&package.crate_context.name, "no graph"));
        };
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
        let (_, code) = resolve_types_and_bodies(graph, &output.module_trees)
            .map_err(|e| failed(&package.crate_context.name, e))?;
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
        for one in uses {
            let group = match (one.kind, &one.target) {
                (UseKind::Call, _) => CALLS,
                (UseKind::Value, target) if functions.contains(target) => VALUES,
                _ => continue,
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
                (Some(UseKind::MethodCall), _) => (Outcome::Unknown, "`x.name()`"),
                (Some(UseKind::Call), Cause::Outside(LinkGap::NotLoaded(_))) => {
                    (Outcome::Outside, "other packages")
                }
                (Some(UseKind::Call), Cause::Inside(cause, _)) => {
                    (Outcome::Unknown, cause.as_str())
                }
                (Some(UseKind::Call), Cause::OfTrait) => {
                    (Outcome::Unknown, "of a trait, in another package")
                }
                (Some(UseKind::Call), Cause::Outside(_) | Cause::ThroughAlias) => {
                    (Outcome::Unknown, "not found in another package")
                }
                _ => continue,
            };
            add(CALLS, &gap.places, found);
        }
        for ((group, ..), found) in places {
            let unknown = found
                .iter()
                .find(|(outcome, _)| *outcome == Outcome::Unknown);
            let (outcome, cause) = match (unknown, &found[..]) {
                (Some(unknown), _) => *unknown,
                (None, [one]) => *one,
                (None, _) => (Outcome::OneOf, "one of a list"),
            };
            let key = (group, outcome, cause.to_string());
            *counts.entry(key).or_default() += 1;
        }
    }
    Ok(macros)
}

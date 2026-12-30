//! `cargo xtask count-calls [dir]`: what is known of each call that is written in a package or workspace.
//!
//! What may run has to be known for every call before code can be kept away from a function, so a call that is not known
//! counts as one that may reach anything. Calls that nobody writes, such as `Drop` and operators, are not counted.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use cozo::DataValue;
use itertools::Itertools;
use ploke_db::{Database, DbError};
use ploke_transform::schema::body_uses::STANDARD_LIBRARY;
use syn_parser::parse_workspace;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyTargetId, resolve_types_and_bodies,
};

use crate::XtaskError;
use crate::compare_rustc::failed;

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
    let dir = args.first().map_or(".", String::as_str);
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let parsed = parse_workspace(&root, None).map_err(|e| failed(dir, e))?;

    let mut counts = Counts::new();
    let (mut macros, mut unread) = (0, 0);
    let mut of_traits: HashSet<String> = HashSet::new();
    for package in &parsed.crates {
        let output = &package.parser_output;
        let Some(graph) = &output.merged_graph else {
            return Err(failed(&package.crate_context.name, "no graph"));
        };
        for node in graph.traits() {
            of_traits.extend(node.methods.iter().map(|item| item.name.clone()));
            of_traits.extend(node.assoc_consts.iter().map(|item| item.name.clone()));
        }
        let (_, code) = resolve_types_and_bodies(graph, &output.module_trees)
            .map_err(|e| failed(&package.crate_context.name, e))?;
        for body in code.bodies {
            unread += usize::from(body.is_unread);
            for link in &body.links {
                let target = link.target.kind_str();
                let is_function = matches!(
                    link.target,
                    BodyTargetId::Function(_) | BodyTargetId::Method(_)
                );
                let is_value = matches!(
                    link.target,
                    BodyTargetId::Const(_) | BodyTargetId::AssocConst(_) | BodyTargetId::Static(_)
                );
                let key = match link.kind {
                    // What the constant holds is called
                    UseKind::Call if is_value => (CALLS, Outcome::Unknown, "a value".to_string()),
                    UseKind::Call => (CALLS, Outcome::One, target.to_string()),
                    UseKind::Value if is_function => (VALUES, Outcome::One, target.to_string()),
                    _ => continue,
                };
                *counts.entry(key).or_default() += 1;
            }
            for gap in &body.gaps {
                let group = match gap.kind {
                    UseKind::MacroCall => {
                        macros += 1;
                        continue;
                    }
                    UseKind::Call | UseKind::MethodCall => CALLS,
                    _ => continue,
                };
                let (outcome, cause) = match &gap.cause {
                    // Counted from the database, where the packages are linked
                    BodyCause::Outside(_) => continue,
                    BodyCause::Several(_) => (Outcome::OneOf, "several impls"),
                    _ if gap.kind == UseKind::MethodCall => (Outcome::Unknown, "`x.name()`"),
                    cause => (Outcome::Unknown, cause.label()),
                };
                *counts
                    .entry((group, outcome, cause.to_string()))
                    .or_default() += 1;
            }
        }
    }

    let db = Database::init_with_schema().map_err(|e| failed("the database", e))?;
    db.store_workspace(parsed).map_err(|e| failed(dir, e))?;
    let may_be_of_trait =
        count_outside(&db, &of_traits, &mut counts).map_err(|e| failed("the database", e))?;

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
    println!(
        "of the calls outside, {may_be_of_trait} have a type in the path and the name of an item of a trait here, which may be meant"
    );
    println!("macro calls in code that are not expanded: {macros}");
    println!("items with code that cannot be read: {unread}");
    Ok(())
}

/// Adds the calls that lead out of a package, and returns how many of them an item of a trait here may answer.
fn count_outside(
    db: &Database,
    of_traits: &HashSet<String>,
    counts: &mut Counts,
) -> Result<usize, DbError> {
    let names_of = |value: &DataValue| -> Vec<String> {
        let names = value.get_slice().unwrap_or_default().iter();
        names
            .map(|name| name.get_str().unwrap_or_default().to_string())
            .collect()
    };
    let gaps =
        db.raw_query("?[owner, names] := *body_outside_gap{owner_id: owner, names @ 'NOW'}")?;
    let mut causes = BTreeMap::new();
    for row in &gaps.rows {
        for name in row[1].get_slice().unwrap_or_default() {
            if let [cause, path] = &names_of(name)[..] {
                causes.insert((row[0].clone(), path.clone()), cause.clone());
            }
        }
    }
    let values = db.raw_query(
        "?[sum(count)] := *body_outside_link{kind: 'Value', target_kind, places @ 'NOW'}, \
         is_in(target_kind, ['Function', 'Method']), count = length(places)",
    )?;
    let values = values.rows.first().and_then(|row| row[0].get_float());
    let key = (VALUES, Outcome::One, "in another member".to_string());
    counts.insert(key, values.unwrap_or_default() as usize);
    let mut may_be_of_trait = 0;
    let found = db.raw_query("?[owner, names] := *body_outside{owner_id: owner, names @ 'NOW'}")?;
    for row in &found.rows {
        for name in row[1].get_slice().unwrap_or_default() {
            let Some([kind, paths, places]) = name.get_slice() else {
                return Err(DbError::Cozo(format!("cannot read the name {name:?}")));
            };
            if kind.get_str() != Some("Call") {
                continue;
            }
            let paths = paths
                .get_slice()
                .unwrap_or_default()
                .iter()
                .map(names_of)
                .collect_vec();
            let places = places.get_slice().unwrap_or_default().len();
            let of_library = match &paths[..] {
                [path] => STANDARD_LIBRARY.contains(&&path[0][..]),
                _ => false,
            };
            let gap = causes.get(&(row[0].clone(), paths[0].join("::")));
            let (outcome, cause) = match gap.map(String::as_str) {
                _ if of_library => (Outcome::Outside, "standard library"),
                Some("StandardLibrary") => (Outcome::Outside, "standard library"),
                Some("NotStored") => (Outcome::Outside, "other packages"),
                Some(cause) => (Outcome::Unknown, cause),
                None => (Outcome::One, "in another member"),
            };
            if outcome == Outcome::Outside
                && let [.., of, name] = &paths[0][..]
                && of.starts_with(char::is_uppercase)
                && of_traits.contains(name)
            {
                may_be_of_trait += places;
            }
            *counts
                .entry((CALLS, outcome, cause.to_string()))
                .or_default() += places;
        }
    }
    Ok(may_be_of_trait)
}

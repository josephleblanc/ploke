//! How many names lead from one member of a workspace to another, and what became of them.
//!
//! Usage: `link_counts <workspace folder> [--list]`. With `--list`, one line for each name.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use cozo::DataValue;
use ploke_db::Database;
use ploke_transform::transform::{CrateChange, link_packages};
use syn_parser::parse_workspace;
use syn_parser::resolve::type_resolution_v2::{exports_of_library, resolve_types_of_trees};
use syn_parser::resolve::unresolved::outside::dependencies_of;

fn text(value: &DataValue) -> String {
    match value {
        DataValue::Str(text) => text.to_string(),
        DataValue::List(names) => names.iter().map(text).collect::<Vec<_>>().join("::"),
        DataValue::Uuid(id) => id.0.to_string(),
        _ => String::new(),
    }
}

/// The crate, module and name of every item.
fn places(db: &Database) -> BTreeMap<uuid::Uuid, String> {
    let mut places = BTreeMap::new();
    for table in [
        "struct",
        "enum",
        "union",
        "trait",
        "type_alias",
        "function",
        "const",
        "static",
        "macro",
        "module",
    ] {
        let (name, home) = match table {
            "module" => ("name = ''", "module: id"),
            _ => ("*item { id, name, module_id @ 'NOW' }", "module: module_id"),
        };
        let name = name.replace("item", table);
        let home = home.split_once(": ").expect("a column").1;
        let script = format!(
            "?[id, crate, path, name] := {name}, *module {{ id: {home}, path @ 'NOW' }}, *module_at {{ module_id: {home}, namespace @ 'NOW' }}, *crate_context {{ id: namespace, name: crate @ 'NOW' }}"
        );
        for row in db.raw_query(&script).expect("items").rows {
            let DataValue::Uuid(id) = &row[0] else {
                panic!("an ID")
            };
            let place = format!("{} {}::{}", text(&row[1]), text(&row[2]), text(&row[3]));
            places.insert(id.0, place);
        }
    }
    places
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let workspace = args.first().expect("a workspace folder");
    let workspace = std::fs::canonicalize(Path::new(workspace)).expect("a folder");
    let start = Instant::now();
    let parsed = parse_workspace(&workspace, None).expect("the workspace parses");
    eprintln!("parse {} ms", start.elapsed().as_millis());
    let start = Instant::now();
    for found in &parsed.crates {
        dependencies_of(&found.crate_context);
    }
    eprintln!("dependencies {} ms", start.elapsed().as_millis());
    let start = Instant::now();
    for found in &parsed.crates {
        let output = &found.parser_output;
        let graph = output.merged_graph.as_ref().expect("a graph");
        exports_of_library(graph, &output.module_trees).expect("exports");
    }
    eprintln!("exports {} ms", start.elapsed().as_millis());
    let start = Instant::now();
    for found in &parsed.crates {
        let output = &found.parser_output;
        let graph = output.merged_graph.as_ref().expect("a graph");
        resolve_types_of_trees(graph, &output.module_trees).expect("types");
    }
    eprintln!("types {} ms", start.elapsed().as_millis());
    let db = Database::init_with_schema().expect("a database");
    let start = Instant::now();
    let changes = db.store_workspace(parsed).expect("stored");
    eprintln!("store {} ms", start.elapsed().as_millis());

    let crates = changes.iter().flat_map(|change| change.crates.clone());
    let all = CrateChange {
        crates: crates.collect(),
        ..CrateChange::default()
    };
    let start = Instant::now();
    let rows = link_packages(&db, &[all]).expect("linked");
    let time = start.elapsed().as_millis();
    eprintln!("link again {time} ms, {rows} rows changed");
    // What a rescan of one member adds.
    for is_seen_by_others in [false, true] {
        let mut times: Vec<_> = changes
            .iter()
            .map(|change| {
                let one = CrateChange {
                    crates: change.crates.clone(),
                    is_seen_by_others,
                    ..CrateChange::default()
                };
                let start = Instant::now();
                link_packages(&db, &[one]).expect("linked");
                start.elapsed().as_millis()
            })
            .collect();
        times.sort_unstable();
        let (middle, most) = (times[times.len() / 2], times[times.len() - 1]);
        eprintln!("link one, others too {is_seen_by_others}: middle {middle} ms, most {most} ms");
    }

    let tables = [
        ("dependency", "owner_id, name, kind"),
        ("exported_name", "owner_id, name, position"),
        ("exported_more", "owner_id, position"),
        ("outside_name", "source_id, position"),
        ("outside_link", "source_id, target_id"),
        ("outside_gap", "source_id"),
        ("outside_user", "crate_id, target_id, source_id"),
        ("type_user", "target_id, role, owner_id"),
    ];
    for (table, keys) in tables {
        let first = keys.split(',').next().expect("a key");
        let script = format!("?[count({first})] := *{table} {{ {keys} @ 'NOW' }}");
        let count = db.raw_query(&script).expect("count").rows;
        eprintln!("{table} {:?}", count[0][0]);
    }
    let script = "outside[id] := *outside_name { source_id: id @ 'NOW' }
        ?[count(user)] := outside[id], *type_user { target_id: id, role, owner_id: user @ 'NOW' }";
    let count = db.raw_query(script).expect("count").rows;
    eprintln!("type_user, of types that lead outside {:?}", count[0][0]);

    // The packages that are stored, by the name that each user gives them
    let script = "of_crate[id, crate, user] := *crate_ids { namespace: crate, relation, ids }, relation == 'outside_name',
            id in ids, *crate_context { id: crate, name: user @ 'NOW' }
        end[id, how, what] := *outside_link { source_id: id, target_id, target_table: how @ 'NOW' }, what = target_id
        end[id, how, what] := *outside_gap { source_id: id, cause: how, detail @ 'NOW' }, what = coalesce(detail, '')
        ?[user, kind, path, how, what, id, is_member] := of_crate[id, crate, user],
            *outside_name { source_id: id, kind, path @ 'NOW' }, end[id, how, what],
            name = get(path, 0), member[crate, name], is_member = 'member'
        ?[user, kind, path, how, what, id, is_member] := of_crate[id, crate, user],
            *outside_name { source_id: id, kind, path @ 'NOW' }, end[id, how, what],
            name = get(path, 0), not member[crate, name], is_member = 'other'
        member[crate, name] := *dependency { owner_id: crate, name, package_id @ 'NOW' }, *crate_context { id: package_id @ 'NOW' }";
    let places = places(&db);
    let rows = db.raw_query(script).expect("names").rows;
    let mut counts: BTreeMap<_, usize> = BTreeMap::new();
    for row in rows {
        let show = |value: &DataValue| match value {
            DataValue::Uuid(id) => places
                .get(&id.0)
                .cloned()
                .unwrap_or_else(|| id.0.to_string()),
            _ => text(value),
        };
        let row: Vec<_> = row.iter().map(show).collect();
        if args.iter().any(|arg| arg == "--list") {
            println!("{}", row.join("\t"));
        }
        let is_link = row[3].chars().all(|c| c.is_lowercase() || c == '_');
        let end = if is_link {
            "linked".to_string()
        } else {
            row[3].clone()
        };
        let key = (row[6].clone(), row[1].clone(), end);
        *counts.entry(key).or_default() += 1;
    }
    for ((member, kind, end), count) in counts {
        eprintln!("{member} {kind} {end}: {count}");
    }
}

//! The lookups by owner and by target give what one plain query over the whole tables gives.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cozo::DataValue;
use ploke_db::{Database, TypeContextSeed, TypeTargetPath, to_uuid};
use uuid::Uuid;

use super::common::setup_typed_fixture_db;

/// All paths from an owner to a target. It reads every table from its first row to its last.
const ALL_PATHS: &str = r#"
ordinary[id] := *struct{id @ 'NOW'}
ordinary[id] := *enum{id @ 'NOW'}
ordinary[id] := *union{id @ 'NOW'}
ordinary[id] := *type_alias{id @ 'NOW'}
ordinary[id] := *generic_type{id @ 'NOW'}
trait_source[id] := *named_type{type_id: id @ 'NOW'}
trait_source[id] := *trait_bound_type{type_id: id @ 'NOW'}
valid[source, target, kind] := *type_relation{source_id: source, target_id: target, relation_kind: kind @ 'NOW'},
    kind = "Ordinary", *named_type{type_id: source @ 'NOW'}, ordinary[target]
valid[source, target, kind] := *type_relation{source_id: source, target_id: target, relation_kind: kind @ 'NOW'},
    kind = "Trait", trait_source[source], *trait{id: target @ 'NOW'}
roots[use, owner, ty] := *type_use{id: use, owner_id: owner, root_type_id: ty @ 'NOW'}
contains[outer, inner] := *type_contains{parent_type_id: outer, child_type_id: inner @ 'NOW'}
?[use, owner, ty, source, target, kind, depth] <~ ploke.TypeTargetPaths(roots[], contains[], valid[])"#;

type Path7 = (Uuid, Uuid, Uuid, Uuid, Uuid, String, i64);

fn plain(row: &[DataValue]) -> Path7 {
    let [use_id, owner, root, source, target] = [0, 1, 2, 3, 4].map(|i| to_uuid(&row[i]).unwrap());
    let (kind, depth) = (row[5].get_str().unwrap(), row[6].get_int().unwrap());
    (use_id, owner, root, source, target, kind.to_string(), depth)
}

fn looked_up(path: &TypeTargetPath) -> Path7 {
    (
        path.type_use_id,
        path.owner_id,
        path.root_type_id,
        path.terminal_type_id,
        path.target_id,
        format!("{:?}", path.relation_kind),
        path.depth.into(),
    )
}

fn check_paths(db: &Database) {
    let all = db.raw_query(ALL_PATHS).expect("paths").rows;
    let all: BTreeSet<Path7> = all.iter().map(|row| plain(row)).collect();
    assert!(!all.is_empty(), "no type leads anywhere");
    let mut by_target = BTreeMap::new();
    for path in all.iter().cloned() {
        let of_target: &mut BTreeSet<_> = by_target.entry(path.4).or_default();
        of_target.insert(path);
    }
    let ids = db.raw_query("?[id] := *id_crate{id @ 'NOW'}").expect("IDs");
    let ids = ids.rows.iter().map(|row| to_uuid(&row[0]).unwrap());
    let ids: Vec<_> = ids.collect();
    let found = db.type_targets_reachable_from_owners(&ids);
    let found: BTreeSet<_> = found.expect("targets").iter().map(looked_up).collect();
    assert_eq!(found, all);
    for (target, expected) in by_target {
        let owners = db.type_owners_for_target(target).expect("owners");
        let owners: BTreeSet<_> = owners.iter().map(looked_up).collect();
        assert_eq!(owners, expected, "to {target}");
    }
}

/// Each table in another order has the rows of the table it is made from.
fn check_orders(db: &Database) {
    let tables = [
        (
            "type_use{id: a, owner_id: b, root_type_id: c, role: d",
            "type_use_by_root{type_use_id: a, owner_id: b, root_type_id: c, role: d",
            "a, b, c, d",
        ),
        (
            "type_contains{parent_type_id: a, child_type_id: b, kind: c",
            "type_contains_by_child{parent_type_id: a, child_type_id: b, kind: c",
            "a, b, c",
        ),
        (
            "type_relation{source_id: a, target_id: b, relation_kind: c",
            "type_relation_by_target{source_id: a, target_id: b, relation_kind: c",
            "a, b, c",
        ),
    ];
    for (table, ordered, columns) in tables {
        let rows = |table| {
            let script = format!("?[{columns}] := *{table} @ 'NOW'}}");
            db.raw_query(&script).expect("rows").rows
        };
        assert!(!rows(table).is_empty(), "{table}");
        assert_eq!(rows(table), rows(ordered), "{table}");
    }
}

/// Many seeds together give what each gives alone. For speed only every fifth seed is asked alone.
fn check_batch(db: &Database) {
    let items = db.raw_query(
        "?[id] := *struct{id @ 'NOW'}\n?[id] := *trait{id @ 'NOW'}\n?[id] := *field{id @ 'NOW'}",
    );
    let ids = items.expect("items").rows;
    let ids = ids.iter().map(|row| to_uuid(&row[0]).unwrap());
    let seeds = ids.flat_map(|id| [TypeContextSeed::Owner(id), TypeContextSeed::Target(id)]);
    let seeds: Vec<_> = seeds.collect();
    let together = db
        .expand_type_contexts(&seeds, Default::default())
        .expect("all at once");
    for (seed, found) in seeds.iter().zip(together).step_by(5) {
        let alone = db.expand_type_context(*seed, Default::default());
        assert_eq!(found, alone.expect("one"), "{seed:?}");
    }
}

/// A fixture that is stored without types must not get some of their tables: links in one direction only.
#[test]
fn plain_backups_have_none() {
    let db = Database::init_with_schema().expect("database");
    let mut tables = db.prior_rels_for_plain_backup_import().expect("tables");
    tables.retain(|table| table.starts_with("type_") && table != "type_alias");
    assert_eq!(tables, Vec::<String>::new());
}

#[test]
fn in_fixtures() {
    for name in [
        "fixture_type_resolution_v2",
        "fixture_nodes",
        "fixture_types",
    ] {
        let db = setup_typed_fixture_db(name).expect(name);
        check_orders(db);
        check_paths(db);
        check_batch(db);
    }
}

/// `PACKAGES` lists the folders of packages, separated by spaces.
#[test]
#[ignore = "takes the packages from the environment"]
fn in_packages() {
    let packages = std::env::var("PACKAGES").expect("PACKAGES");
    for package in packages.split_whitespace() {
        let output = syn_parser::try_run_phases_and_merge(Path::new(package));
        let mut output = output.expect("the package parses");
        let trees = output.extract_module_trees();
        let graph = output.extract_merged_graph().expect("a graph");
        let db = Database::init_with_schema().expect("database");
        db.store_crate(graph, &trees).expect("stored");
        println!("{package}");
        check_orders(&db);
        check_paths(&db);
    }
}

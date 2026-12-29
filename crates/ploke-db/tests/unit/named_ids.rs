//! Every ID that a stored row names has a row of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use cozo::DataValue;
use ploke_db::Database;
use uuid::Uuid;

/// The IDs that `value` holds, alone or in a list.
fn ids_in(value: &DataValue) -> Vec<Uuid> {
    match value {
        DataValue::Uuid(id) => vec![id.0],
        DataValue::List(values) => values.iter().flat_map(ids_in).collect(),
        _ => Vec::new(),
    }
}

/// The places that name an ID without a row, as `table.column` and the kind of the row, and how often.
///
/// A row has the ID in its key `id`, or `type_id` for a type. Any other ID in it names another row. The table
/// `id_crate` lists the IDs of all the others, so it gives none a row.
fn dangling(db: &Database) -> BTreeMap<String, usize> {
    let mut stored = BTreeSet::new();
    let mut named = Vec::new();
    for table in db.relations_vec().expect("tables") {
        let described = db.raw_query(&format!("::columns {table}"));
        let described = described.expect("columns").rows;
        let columns = described
            .iter()
            .map(|row| (row[0].get_str().unwrap(), row[1].get_bool().unwrap()));
        let columns: Vec<_> = columns.filter(|(name, _)| *name != "at").collect();
        let list: Vec<_> = columns.iter().map(|(name, _)| *name).collect();
        let list = list.join(", ");
        let script = format!("?[{list}] := *{table} {{ {list} @ 'NOW' }}");
        for row in db.raw_query(&script).expect("rows").rows {
            let cells = || columns.iter().zip(&row);
            let kinds = cells().filter(|((name, _), _)| *name == "role" || name.ends_with("_kind"));
            let kinds: Vec<_> = kinds.filter_map(|(_, value)| value.get_str()).collect();
            let kinds = kinds.join(" ");
            for ((name, is_key), value) in cells() {
                if name.ends_with("hash") {
                    continue;
                }
                let own = *is_key && ["id", "type_id"].contains(name) && table != "id_crate";
                for id in ids_in(value) {
                    if own {
                        stored.insert(id);
                    } else {
                        named.push((format!("{table}.{name} {kinds}"), id));
                    }
                }
            }
        }
    }
    assert!(!stored.is_empty() && !named.is_empty(), "nothing is stored");
    let mut places = BTreeMap::new();
    for (place, id) in named {
        if !stored.contains(&id) {
            *places.entry(place.trim_end().to_string()).or_default() += 1;
        }
    }
    places
}

fn stored(package: &Path) -> Database {
    let mut output = syn_parser::try_run_phases_and_merge(package).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    db
}

#[test]
fn in_fixtures() {
    let fixtures = ploke_common::fixtures_crates_dir();
    for name in ["fixture_nodes", "fixture_types"] {
        let found = dangling(&stored(&fixtures.join(name)));
        assert_eq!(found, BTreeMap::new(), "{name}");
    }
}

/// `PACKAGES` lists the folders of packages, separated by spaces.
#[test]
#[ignore = "takes the packages from the environment"]
fn in_packages() {
    let packages = std::env::var("PACKAGES").expect("PACKAGES");
    let packages = packages.split_whitespace().map(Path::new);
    let found = packages.map(|package| (package, dangling(&stored(package))));
    let found: Vec<_> = found.filter(|(_, places)| !places.is_empty()).collect();
    assert!(found.is_empty(), "{found:#?}");
}

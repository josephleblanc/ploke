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
trait_source[id] := *trait_ref_type{type_id: id @ 'NOW'}
trait_source[id] := *named_type{type_id: id @ 'NOW'}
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
    let ids = db
        .raw_query("?[id] := *type_use{owner_id: id @ 'NOW'}")
        .expect("owners");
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

fn stored(package: &Path) -> Database {
    let mut output = syn_parser::try_run_phases_and_merge(package).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    db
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

#[test]
fn in_fixtures() {
    for name in [
        "fixture_type_resolution_v2",
        "fixture_nodes",
        "fixture_types",
    ] {
        let db = setup_typed_fixture_db(name).expect(name);
        check_paths(&db);
        check_batch(&db);
    }
}

/// `PACKAGES` lists the folders of packages, separated by spaces.
#[test]
#[ignore = "takes the packages from the environment"]
fn in_packages() {
    let packages = std::env::var("PACKAGES").expect("PACKAGES");
    for package in packages.split_whitespace() {
        let db = stored(Path::new(package));
        println!("{package}");
        check_paths(&db);
    }
}

const SOURCE: &str = "
pub trait Lit {}
pub struct Lamp;
pub struct Stone;
impl Lit for Lamp {}
impl !Lit for Stone {}
macro_rules! lamps {
    ($($name:ident)*) => { $(
        pub struct $name { pub lamp: Lamp }
        impl Lit for $name {}
        impl $name { pub fn all(&self) -> Vec<&'static $name> { Vec::new() } }
    )* };
}
lamps!(Desk Floor);
pub fn carry(desk: &Desk) {}
";

/// An item that a macro made is related to others like one that is written, in both directions.
#[test]
fn made_items_are_related() {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest = "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::create_dir(folder.path().join("src")).expect("src");
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(folder.path().join("src/lib.rs"), SOURCE).expect("lib.rs");
    let db = stored(folder.path());
    check_paths(&db);
    check_batch(&db);

    let names = db.raw_query(
        "?[id, name] := *function{id, name @ 'NOW'}\n?[id, name] := *method{id, name @ 'NOW'}
         ?[id, name] := *struct{id, name @ 'NOW'}\n?[id, name] := *trait{id, name @ 'NOW'}
         ?[id, name] := *impl{id, self_type @ 'NOW'}, *named_type{type_id: self_type, path @ 'NOW'},
            name = concat('impl for ', last(path))",
    );
    let names = names.expect("names").rows.into_iter().map(|row| {
        let name = row[1].get_str().unwrap().to_string();
        (to_uuid(&row[0]).unwrap(), name)
    });
    let names: BTreeMap<Uuid, String> = names.collect();
    let id = |wanted: &str| *names.iter().find(|(_, name)| *name == wanted).unwrap().0;
    let related = |seed: TypeContextSeed| {
        let found = db.expand_type_context(seed, Default::default());
        let found = found.expect("the query runs").into_iter();
        let shown = found.filter_map(|item| {
            let name = names.get(&item.node_id)?;
            Some(format!("{name}: {:?} {}", item.relation, item.distance))
        });
        shown
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        related(TypeContextSeed::Target(id("Desk"))),
        [
            "Lamp: UsesTypeNested 1",
            // Of `&self`
            "all: TypeDefinitionImpact 0",
            "all: UsesTypeNested 1",
            "carry: TypeDefinitionImpact 0",
            "carry: UsesTypeNested 1",
            "impl for Desk: IteratorSurface 1",
            "impl for Desk: TypeDefinitionImpact 0",
        ]
    );
    let of_trait = related(TypeContextSeed::Target(id("Lit")));
    let impls = of_trait.iter().filter(|item| item.contains("ImplOfTrait"));
    assert_eq!(
        impls.collect::<Vec<_>>(),
        [
            "impl for Desk: ImplOfTrait 1",
            "impl for Floor: ImplOfTrait 1",
            "impl for Lamp: ImplOfTrait 1",
        ]
    );
    let of_carry = related(TypeContextSeed::Owner(id("carry")));
    assert!(
        of_carry.contains(&"Desk: UsesTypeNested 2".to_string()),
        "{of_carry:?}"
    );
}

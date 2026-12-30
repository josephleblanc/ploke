//! Which uses of types are stored for a source, against what the source means in Rust.
//!
//! Each source is stored for edition 2015, which has its own visitor, and for 2021; a failure shows both.

use cozo::DataValue;
use ploke_db::{Database, TypeRelationKind, TypeUseCoordinate, TypeUseRole, to_uuid};

fn stored(edition: &str, lib: &str) -> Database {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest =
        format!("[package]\nname = \"parts\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), lib).expect("lib.rs");
    let output = syn_parser::try_run_phases_and_merge(dir.path());
    let mut output = output.unwrap_or_else(|error| panic!("{edition}: {lib}: {error}"));
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    db
}

/// The rows that `script` finds for `lib` in edition 2015 and in 2021, each as a line of text.
fn rows(lib: &str, script: &str) -> [Vec<String>; 2] {
    ["2015", "2021"].map(|edition| rows_in(edition, lib, script))
}

fn rows_in(edition: &str, lib: &str, script: &str) -> Vec<String> {
    let found = stored(edition, lib).raw_query(script).expect("rows");
    let lines = found.rows.iter().map(|row| {
        let words = row.iter().map(|value| match value {
            DataValue::Str(text) => text.to_string(),
            other => other.to_string(),
        });
        words.collect::<Vec<_>>().join(" ")
    });
    lines.collect()
}

/// Where the type `Foo` is used.
const USES: &str = r#"?[id] := *named_type{type_id, path: ["Foo"] @ 'NOW'},
    *type_use{id, root_type_id: type_id @ 'NOW'}"#;

#[test]
fn field_use() {
    let lib = "pub struct Foo;\npub struct S(pub Foo);\n";
    assert_eq!(rows(lib, USES).map(|found| found.len()), [1; 2]);
}

#[test]
fn default_use() {
    let lib = "pub struct Foo;\npub trait Tr<X = Foo> {}\n";
    assert_eq!(rows(lib, USES).map(|found| found.len()), [1; 2]);
}

#[test]
fn const_use() {
    let lib = "pub type Foo = usize;\npub struct S<const N: Foo>;\n";
    assert_eq!(rows(lib, USES).map(|found| found.len()), [1; 2]);
}

/// Both are found from the type, and read back with the parameter as the owner.
#[test]
fn declaration_roles() {
    let lib = "pub struct Foo;\npub type Size = usize;\n\
               pub struct S<const N: Size, T = Vec<Foo>>(T);\n";
    let ends = r#"?[name, target, owner] := *struct{id: target, name @ 'NOW'},
            *generic_type{id: owner, name: "T" @ 'NOW'}, name = "Foo"
        ?[name, target, owner] := *type_alias{id: target, name @ 'NOW'},
            *generic_const{id: owner, name: "N" @ 'NOW'}"#;
    for edition in ["2015", "2021"] {
        let db = stored(edition, lib);
        let found = db
            .raw_query(ends)
            .expect("rows")
            .rows
            .into_iter()
            .map(|row| {
                let [target, owner] = [&row[1], &row[2]].map(|id| to_uuid(id).expect("an ID"));
                let users = db.type_owners_for_target(target).expect("users");
                let users: Vec<_> = users
                    .iter()
                    .map(|user| (user.owner_id, user.depth))
                    .collect();
                let uses = db.type_uses_for_owner(owner).expect("uses");
                let [root] = &uses[..] else {
                    panic!("{edition}: {uses:?}");
                };
                assert_eq!(root.coordinate, TypeUseCoordinate::None);
                (
                    root.role,
                    users
                        == [(
                            owner,
                            u32::from(root.role == TypeUseRole::GenericParamDefault),
                        )],
                )
            });
        let expected = [
            (TypeUseRole::GenericParamDefault, true),
            (TypeUseRole::ConstParamType, true),
        ];
        assert_eq!(found.collect::<Vec<_>>(), expected, "{edition}");
    }
}

/// The type parameters that a `where` puts a bound on.
const BOUNDED: &str = r#"?[name] := *type_use{owner_id, role: "WhereGenericParamBound" @ 'NOW'},
    *generic_type{id: owner_id, name @ 'NOW'}"#;

#[test]
fn own_parameter() {
    let lib = "pub fn f<T>(_: T) where T: Clone {}\n";
    assert_eq!(rows(lib, BOUNDED), [["T"]; 2]);
}

#[test]
fn impl_parameter() {
    let lib = "pub struct S<T>(T);\nimpl<T> S<T> { pub fn f(&self) where T: Clone {} }\n";
    assert_eq!(rows(lib, BOUNDED), [["T"]; 2]);
}

/// `Self` is the parameter `U` in the impl. In the trait it has no node.
#[test]
fn self_parameter() {
    let lib = "pub trait Tr { fn f(&self) where Self: Sized; }\n\
               impl<U> Tr for U { fn f(&self) where Self: Sized {} }\n";
    assert_eq!(rows(lib, BOUNDED), [["U"]; 2]);
}

#[test]
fn trait_parameter() {
    let lib = "pub trait Tr<T> { fn f(&self) where T: Clone; }\n";
    assert_eq!(rows(lib, BOUNDED), [["T"]; 2]);
}

/// `<T>::Out` is not the parameter `Out`, and `Vec<T>` is not `T`.
#[test]
fn other_subject() {
    let lib = "pub trait Tr { type Out; }\n\
               pub fn f<T: Tr, Out>(_: T, _: Out) where <T>::Out: Clone, Vec<T>: Clone {}\n";
    assert_eq!(rows(lib, BOUNDED), [[""; 0]; 2]);
}

/// `Box<Tr>` is a trait object without `dyn` in edition 2015. Its link is found from both ends.
#[test]
fn bare_trait_object() {
    for (edition, written) in [("2015", "Tr"), ("2021", "dyn Tr")] {
        let db = stored(
            edition,
            &format!("pub trait Tr {{}}\npub fn f(_: Box<{written}>) {{}}\n"),
        );
        let id = |table: &str| {
            let found = db.raw_query(&format!("?[id] := *{table}{{id @ 'NOW'}}"));
            to_uuid(&found.expect("one item").rows[0][0]).expect("an ID")
        };
        let targets = db.type_targets_reachable_from_owner(id("function"));
        let targets = targets.expect("targets").into_iter();
        let targets: Vec<_> = targets
            .map(|found| (found.target_id, found.relation_kind))
            .collect();
        assert_eq!(
            targets,
            [(id("trait"), TypeRelationKind::Trait)],
            "{edition}"
        );
        let users = db.type_owners_for_target(id("trait")).expect("users");
        let users: Vec<_> = users.iter().map(|user| user.owner_id).collect();
        assert_eq!(users, [id("function")], "{edition}");
    }
}

/// The walk through a type ends with the type, however deep it is.
#[test]
fn a_type_that_is_deep_inside_is_used() {
    let nested = |depth: usize| format!("{}Foo{}", "Option<".repeat(depth), ">".repeat(depth));
    let lib = format!(
        "pub struct Foo;\npub struct Near({});\npub struct Far({});\n",
        nested(32),
        nested(60)
    );
    let ids = |db: &Database, script: &str| {
        let rows = db.raw_query(script).expect("IDs").rows;
        let ids = rows.iter().map(|row| to_uuid(&row[0]).expect("an ID"));
        ids.collect::<Vec<_>>()
    };
    for edition in ["2015", "2021"] {
        let db = stored(edition, &lib);
        let foo = ids(&db, "?[id] := *struct{id, name @ 'NOW'}, name == 'Foo'")[0];
        let mut fields = ids(&db, "?[id] := *field{id @ 'NOW'}");
        fields.sort_unstable();
        let users = db
            .raw_query(
                "?[owner, depth] := *type_user{owner_id: owner, target_id, depth @ 'NOW'},
                *struct{id: target_id @ 'NOW'} :order depth",
            )
            .expect("users");
        let depths = users
            .rows
            .iter()
            .map(|row| row[1].get_int().expect("a number"));
        assert_eq!(depths.collect::<Vec<_>>(), [32, 60], "{edition}");
        let owners = db.type_owners_for_target(foo).expect("owners");
        let mut owners: Vec<_> = owners.iter().map(|path| path.owner_id).collect();
        owners.sort_unstable();
        assert_eq!(owners, fields, "{edition}");
        for field in fields {
            let targets = db
                .type_targets_reachable_from_owner(field)
                .expect("targets");
            assert!(
                targets.iter().any(|path| path.target_id == foo),
                "{edition}"
            );
        }
    }
}

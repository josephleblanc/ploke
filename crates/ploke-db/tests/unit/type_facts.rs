//! What the stored rows say about types, against what the source means in Rust.
//!
//! Each case is a claim of `review-type-ids.md` in `docs/active/agents/2026-12-27_project-survey/`, and
//! the numbers are its sections. An ignored test states what Rust means and was seen to fail. The same
//! claims about the parser are in `type_meaning.rs` of `syn_parser`. Each source is stored for edition
//! 2015, which has its own visitor, and for 2021; a failure shows both.

use cozo::DataValue;
use ploke_db::{
    Database, TypeContextRelation, TypeContextSeed, TypeUseCoordinate, TypeUseRole, to_uuid,
};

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

/// The parts of the second parameter of `f`.
const PARTS: &str = r#"?[kind, place, path] := *function{id, name: "f" @ 'NOW'},
    *param{function_id: id, param_index: 1, type_id @ 'NOW'},
    *type_contains{parent_type_id: type_id, child_type_id: child, kind, place @ 'NOW'},
    *named_type{type_id: child, path @ 'NOW'}
    :order kind, place"#;

#[test]
fn fn_pointer_alone() {
    let lib = "pub fn f(_: u8, _: fn(u8, u16)) {}\n";
    let expected = [
        r#"FunctionParam [0] ["u8"]"#,
        r#"FunctionParam [1] ["u16"]"#,
    ];
    assert_eq!(rows(lib, PARTS), [expected; 2]);
}

#[test]
fn fn_pointer_second() {
    let lib = "pub fn f(_: fn(u8) -> u16, _: fn(u8, u16)) {}\n";
    let expected = [
        r#"FunctionParam [0] ["u8"]"#,
        r#"FunctionParam [1] ["u16"]"#,
    ];
    assert_eq!(rows(lib, PARTS), [expected; 2]);
}

/// What the type of the second parameter of `f` has in its brackets, or the bound if it is `impl Bound`. A type
/// is given by its path.
const ARGUMENTS: &str = r#"
    type[type_id] := *function{id, name: "f" @ 'NOW'},
        *param{function_id: id, param_index: 1, type_id @ 'NOW'}
    type[bound] := type[id],
        *type_contains{parent_type_id: id, child_type_id: bound, kind: "TraitBound" @ 'NOW'}
    path[type_id, path] := *named_type{type_id, path @ 'NOW'}
    path[type_id, path] := *trait_bound_type{type_id, path @ 'NOW'}
    ?[place, kind, name, text] := type[id], name = null,
        *type_contains{parent_type_id: id, child_type_id: child, kind, place @ 'NOW'}, path[child, text],
        kind != "TraitBound"
    ?[place, kind, name, text] := type[id], *type_part{type_id: id, place, kind, name, text @ 'NOW'}
    :order place, kind"#;

fn arguments(written: &str) -> String {
    format!("pub fn f<'a, 'b, T>(_: u8, _: {written}) {{}}\n")
}

/// Whatever stands in the brackets of a path is in the rows, each part with its place.
#[test]
fn path_arguments() {
    // `syn` 1, which reads edition 2015, does not know the last three.
    let cases: [(&str, &[&str]); 9] = [
        ("A", &[]),
        ("A<>", &["[0] Angle null null"]),
        ("F()", &["[0] Paren null null"]),
        (
            "F(u8) -> u16",
            &[
                "[0] Paren null null",
                r#"[0, 0] ParenInput null ["u8"]"#,
                r#"[0, 1] ParenOutput null ["u16"]"#,
            ],
        ),
        (
            "A<'a, u8, 3, { 1 + 2 }>",
            &[
                "[0, 0] Lifetime a null",
                r#"[0, 1] Argument null ["u8"]"#,
                "[0, 2] Const null 3",
                "[0, 3] Const null { 1 + 2 }",
            ],
        ),
        (
            "A<u8>::B::C<u8>",
            &[
                r#"[0, 0] Argument null ["u8"]"#,
                r#"[2, 0] Argument null ["u8"]"#,
            ],
        ),
        (
            "Tr<X = u8, Y = 3>",
            &[
                r#"[0, 0] AssocType null ["u8"]"#,
                "[0, 0] AssocType X null",
                "[0, 1] AssocConst Y 3",
            ],
        ),
        (
            "Tr<X<'a, u8> = u16>",
            &[
                r#"[0, 0] AssocType null ["u16"]"#,
                "[0, 0] AssocType X null",
                "[0, 0, 0] Lifetime a null",
                r#"[0, 0, 1] Argument null ["u8"]"#,
            ],
        ),
        (
            "Tr<X<'a>: Copy + 'b>",
            &[
                "[0, 0] AssocBound X null",
                "[0, 0, 0] Lifetime a null",
                r#"[0, 0, 1] AssocBound null ["Copy"]"#,
                "[0, 0, 2] LifetimeBound b null",
            ],
        ),
    ];
    for (index, (written, expected)) in cases.iter().enumerate() {
        let editions = if index < 6 {
            &["2015", "2021"][..]
        } else {
            &["2021"]
        };
        for edition in editions {
            let found = rows_in(edition, &arguments(&format!("impl {written}")), ARGUMENTS);
            assert_eq!(found, *expected, "{written} in edition {edition}");
        }
    }
}

/// `Out` has no arguments, and those of the trait are with the trait.
#[test]
fn projection_rows() {
    let projection = "<T as ::a::Conv<u8>>::Out";
    let expected = [
        r#"[] QualifiedSelf null ["T"]"#,
        r#"[] QualifiedTrait null ["a", "Conv"]"#,
    ];
    assert_eq!(rows(&arguments(projection), ARGUMENTS), [expected; 2]);
    let lib = format!("pub fn f<T>(_: {projection}, _: <T>::Out, _: ::b::Out) {{}}\n");
    let script =
        "?[path, global] := *named_type{path, global @ 'NOW'}, path != ['T'], path != ['u8']";
    let expected = [
        r#"["Out"] false"#,
        r#"["a", "Conv"] true"#,
        r#"["b", "Out"] true"#,
    ];
    assert_eq!(rows(&lib, script), [expected; 2]);
}

#[test]
fn assoc_bound_owner() {
    let lib = "pub trait Bound {}\npub trait Tr { type Out: Bound; }\n";
    let script = r#"?[name] := *type_use{owner_id, role: "AssociatedTypeBound" @ 'NOW'},
        *assoc_type{id: owner_id, name @ 'NOW'}"#;
    assert_eq!(rows(lib, script), [["Out"]; 2]);
}

/// The declaration decides, not the name.
#[test]
fn const_param_of_alias() {
    let lib = "pub struct Row<const N: usize>;
pub struct Plain<T>(T);
pub type Line<const N: usize> = Row<N>;
pub type ConstGenericNone<T> = Plain<T>;
";
    for edition in ["2015", "2021"] {
        let db = stored(edition, lib);
        let relations = |alias: &str| {
            let script = format!(r#"?[id] := *type_alias{{id, name: "{alias}" @ 'NOW'}}"#);
            let id = to_uuid(&db.raw_query(&script).expect("alias").rows[0][0]).unwrap();
            let found = db.expand_type_context(TypeContextSeed::Owner(id), Default::default());
            let found = found.expect("related types").into_iter();
            found.map(|found| found.relation).collect::<Vec<_>>()
        };
        assert_eq!(relations("Line"), [TypeContextRelation::ConstGenericAlias]);
        assert_eq!(
            relations("ConstGenericNone"),
            [TypeContextRelation::AliasExpansion; 2],
            "the struct and the parameter"
        );
    }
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

/// The parameters of an item, whatever kind of item it is, are stored with their place in its `<..>`.
#[test]
fn parameters_of_items() {
    let lib = "pub struct S;\n\
               pub trait Tr<'a, T, const N: usize> {\n\
               type Out<'b, U, const M: usize>;\nfn f<'c, V, const K: usize>(&self);\n}\n\
               impl<'a, T, const N: usize> Tr<'a, T, N> for S {\n\
               type Out<'b, U, const M: usize> = u8;\nfn f<'c, V, const K: usize>(&self) {}\n}\n\
               pub type Al<'d, W, const L: usize> = &'d [W; L];\n";
    let script = r#"
        owner[id, kind] := *trait{id @ 'NOW'}, kind = "trait"
        owner[id, kind] := *impl{id @ 'NOW'}, kind = "impl"
        owner[id, kind] := *type_alias{id @ 'NOW'}, kind = "type_alias"
        owner[id, kind] := *assoc_type{id, owner_id @ 'NOW'}, owner[owner_id, above], kind = concat(above, ".assoc_type")
        owner[id, kind] := *method{id, owner_id @ 'NOW'}, owner[owner_id, above], kind = concat(above, ".method")
        param[owner_id, param_index, name] := *generic_lifetime{owner_id, param_index, name @ 'NOW'}
        param[owner_id, param_index, name] := *generic_type{owner_id, param_index, name @ 'NOW'}
        param[owner_id, param_index, name] := *generic_const{owner_id, param_index, name @ 'NOW'}
        ?[kind, param_index, name] := param[id, param_index, name], owner[id, kind]
        :order kind, param_index"#;
    let expected = [
        ("impl", ["a", "T", "N"]),
        ("impl.assoc_type", ["b", "U", "M"]),
        ("impl.method", ["c", "V", "K"]),
        ("trait", ["a", "T", "N"]),
        ("trait.assoc_type", ["b", "U", "M"]),
        ("trait.method", ["c", "V", "K"]),
        ("type_alias", ["d", "W", "L"]),
    ];
    let expected = expected.iter().flat_map(|(kind, names)| {
        let names = names.iter().enumerate();
        names.map(move |(index, name)| format!("{kind} {index} {name}"))
    });
    let expected: Vec<_> = expected.collect();
    assert_eq!(rows(lib, script), [expected.clone(), expected]);
}

/// `<T>::Out` is not the parameter `Out`, and `Vec<T>` is not `T`.
#[test]
fn other_subject() {
    let lib = "pub trait Tr { type Out; }\n\
               pub fn f<T: Tr, Out>(_: T, _: Out) where <T>::Out: Clone, Vec<T>: Clone {}\n";
    assert_eq!(rows(lib, BOUNDED), [[""; 0]; 2]);
}

/// `Clone` is the second bound in every place, so its index is 1.
#[test]
fn bound_index() {
    let lib = "pub trait Tr<A: 'static + Clone>: 'static + Clone where A: 'static + Clone {\n\
               type Out: 'static + Clone;\n}\npub fn f(_: impl 'static + Clone) {}\n";
    let script = r#"
        found[place, index] := *type_use_generic_bound_slot{bound_index: index @ 'NOW'}, place = "parameter"
        found[place, index] := *type_use_trait_super_slot{supertrait_index: index @ 'NOW'}, place = "super"
        found[place, index] := *type_use_where_bound_slot{bound_index: index @ 'NOW'}, place = "where"
        found[place, index] := *type_use_associated_type_bound_slot{bound_index: index @ 'NOW'}, place = "assoc"
        found[place, index] := *type_contains{kind: "TraitBound", place: at @ 'NOW'}, index = first(at), place = "impl"
        ?[place, index] := found[place, index]"#;
    let expected = ["assoc 1", "impl 1", "parameter 1", "super 1", "where 1"];
    assert_eq!(rows(lib, script), [expected; 2]);
}

/// A lifetime in the bounds of an item, with its place among them. In a `where` the predicate comes first.
#[test]
fn lifetime_bounds() {
    let lib = "pub trait Tr<'a, A: Clone + 'a>: Clone + 'static where A: Clone, A: Clone + 'a {\n\
               type Out: 'a + Clone where Self: 'a;\n}\n";
    let script = r#"
        owner[id, name] := *trait{id, name @ 'NOW'}
        owner[id, name] := *assoc_type{id, name @ 'NOW'}
        owner[id, name] := *generic_type{id, name @ 'NOW'}
        ?[owner, place, name] := *lifetime_bound{owner_id, place, name @ 'NOW'}, owner[owner_id, owner]
        :order owner, place"#;
    let expected = [
        "A [1] a",
        "Out [0] a",
        "Out [0, 0] a",
        "Tr [1] static",
        "Tr [1, 1] a",
    ];
    assert_eq!(rows(lib, script), [expected; 2]);
}

/// The place of a predicate counts those of lifetimes and of types.
#[test]
fn predicates() {
    let lib = "pub trait Tr<'a, 'b, F> where F: Clone, 'a: 'b + 'static, for<'x, 'y> F: Fn(&'x u8, &'y u8), 'b: {\n\
               type Out<'c> where 'c: 'a, F: 'c;\n}\n";
    let script = r#"
        owner[id, name] := *trait{id, name @ 'NOW'}
        owner[id, name] := *assoc_type{id, name @ 'NOW'}
        found[id, place, lifetime, bounds] :=
            *lifetime_predicate{owner_id: id, predicate_index: place, lifetime, bounds @ 'NOW'}
        found[id, place, subject, binder] := *type_use{id: use_id, owner_id: id @ 'NOW'},
            *type_use_where_subject_slot{type_use_id: use_id, predicate_index: place, binder @ 'NOW'},
            subject = "a type for"
        ?[owner, place, subject, names] := found[id, place, subject, names], owner[id, owner]
        :order owner, place"#;
    let expected = [
        r#"Out 0 c ["a"]"#,
        "Out 1 a type for []",
        "Tr 0 a type for []",
        r#"Tr 1 a ["b", "static"]"#,
        r#"Tr 2 a type for ["x", "y"]"#,
        "Tr 3 b []",
    ];
    assert_eq!(rows(lib, script), [expected; 2]);
}

/// `extern fn` means `extern "C" fn`, and has no `abi`, as in `function_type`.
#[test]
fn words_before_fn() {
    let lib = "pub const fn first() {}\npub async fn second() {}\npub unsafe extern fn third(rest: ...) {}\n\
               extern \"system\" { fn fourth(_: u8, ...); }\n\
               pub trait Tr { unsafe extern \"C\" fn fifth(&self); fn sixth(&self); }\n\
               pub struct S;\nimpl S { const fn seventh() {}\nasync fn eighth() {} }\n";
    let script = r#"
        found[name, word] := *function{name, is_const: true @ 'NOW'}, word = "const"
        found[name, word] := *function{name, is_async: true @ 'NOW'}, word = "async"
        found[name, word] := *function{name, is_unsafe: true @ 'NOW'}, word = "unsafe"
        found[name, word] := *function{name, abi: word @ 'NOW'}, !is_null(word)
        found[name, word] := *function{name, is_extern: true @ 'NOW'}, word = "extern"
        found[name, word] := *function{name, is_variadic: true @ 'NOW'}, word = "variadic"
        found[name, word] := *function{name, variadic_name: word @ 'NOW'}, !is_null(word)
        found[name, word] := *method{name, is_const: true @ 'NOW'}, word = "const"
        found[name, word] := *method{name, is_async: true @ 'NOW'}, word = "async"
        found[name, word] := *method{name, is_unsafe: true @ 'NOW'}, word = "unsafe"
        found[name, word] := *method{name, abi: word @ 'NOW'}, !is_null(word)
        found[name, word] := *method{name, is_extern: true @ 'NOW'}, word = "extern"
        found[name, word] := *method{name, is_variadic: true @ 'NOW'}, word = "variadic"
        ?[name, word] := found[name, word]"#;
    let expected = [
        "eighth async",
        "fifth C",
        "fifth extern",
        "fifth unsafe",
        "first const",
        "fourth extern",
        "fourth system",
        "fourth unsafe",
        "fourth variadic",
        "second async",
        "seventh const",
        "third extern",
        "third rest",
        "third unsafe",
        "third variadic",
    ];
    assert_eq!(rows(lib, script), [expected; 2]);
}

#[test]
fn words_before_impl_and_trait() {
    let lib = "pub struct S;\npub unsafe trait First {}\npub auto trait Second {}\npub trait Third {}\n\
               unsafe impl First for S {}\nimpl !Second for S {}\nimpl Third for S {}\n";
    let script = r#"
        found[item, name, is_unsafe, other] := *trait{name, is_unsafe, is_auto: other @ 'NOW'}, item = "trait"
        found[item, name, is_unsafe, other] := *impl{trait_type, is_unsafe, is_negative: other @ 'NOW'},
            *named_type{type_id: trait_type, path @ 'NOW'}, name = last(path), item = "impl"
        ?[item, name, is_unsafe, other] := found[item, name, is_unsafe, other]"#;
    let expected = [
        "impl First true false",
        "impl Second false true",
        "impl Third false false",
        "trait First true false",
        "trait Second false true",
        "trait Third false false",
    ];
    assert_eq!(rows(lib, script), [expected; 2]);
}

#[test]
fn default_of_const() {
    let lib = "pub struct S<const N: usize = 3, const M: usize = { 1 + 2 }>;\npub struct R<const N: usize>;\n";
    let script = r#"
        ?[owner, name, default] := *struct{id, name: owner @ 'NOW'}, *generic_const{owner_id: id, name, default @ 'NOW'}"#;
    let expected = ["R N null", "S M { 1 + 2 }", "S N 3"];
    assert_eq!(rows(lib, script), [expected; 2]);

    // The spaces between the tokens of a macro do not count.
    let lib = "pub struct S<const N: usize = { m!(1,-1) }>;\npub struct R<const N: usize = { m!(1, - 1) }>;\n";
    let expected = ["R N { m ! (1 , - 1) }", "S N { m ! (1 , - 1) }"];
    assert_eq!(rows(lib, script), [expected; 2]);
}

/// `?Sized` is not the bound `Sized`, and `for<'c>` and the lifetimes are there.
#[test]
fn bound_rows() {
    let script = r#"?[path, is_maybe, is_tilde_const, is_paren, binder] :=
        *trait_bound_type{path, is_maybe, is_tilde_const, is_paren, binder @ 'NOW'}"#;
    let lib = "pub fn f<T: ?Sized>(_: &T, _: Box<dyn for<'c, 'd> Fn(&'c T, &'d T) + (Send)>) {}\n";
    let expected = [
        r#"["Fn"] false false false ["c", "d"]"#,
        r#"["Send"] false false true []"#,
        r#"["Sized"] true false false []"#,
    ];
    assert_eq!(rows(lib, script), [expected; 2]);
    let lib = "pub trait Tr {}\npub fn f<T: ~const Tr>(_: T) {}\n";
    assert_eq!(
        rows_in("2021", lib, script),
        [r#"["Tr"] false true false []"#]
    );

    let script = "?[place, kind, name] := *type_part{place, kind, name @ 'NOW'} :order place";
    let lib = "pub fn f<'a, T>(_: &'a T) -> impl 'a + Send + use<'a, T> {}\n";
    let expected = [
        "[0] LifetimeBound a",
        "[2] Captures null",
        "[2, 0] CapturedLifetime a",
        "[2, 1] CapturedParam T",
    ];
    assert_eq!(rows_in("2021", lib, script), expected);
}

/// The `::` in front of a bound is kept, as it is for a named type.
#[test]
fn global_bound() {
    let lib = "pub fn f<T: ::a::Tr, U: a::Tr>(_: T, _: U) {}\n";
    let script = "?[path, global] := *trait_bound_type{path, global @ 'NOW'}";
    let expected = [r#"["a", "Tr"] false"#, r#"["a", "Tr"] true"#];
    assert_eq!(rows(lib, script), [expected; 2]);
}

/// Only `extern` in front of `fn` makes `is_extern` true.
#[test]
fn plain_fn_pointer() {
    let lib = "pub fn f(_: fn(), _: extern fn()) {}\n";
    let script = r#"?[index, is_extern] := *param{param_index: index, type_id @ 'NOW'},
        *function_type{type_id, is_extern @ 'NOW'}"#;
    assert_eq!(rows(lib, script), [["0 false", "1 true"]; 2]);
}

/// Before edition 2021 a trait object can stand without `dyn`, and the row says so.
#[test]
fn object_without_dyn() {
    let lib = "pub fn f(_: Box<Tr + Send>, _: Box<dyn Tr + Send>) {}\n";
    let script = r#"?[index, dyn_token] := *param{param_index: index, type_id @ 'NOW'},
        *type_contains{parent_type_id: type_id, child_type_id: object @ 'NOW'},
        *trait_object_type{type_id: object, dyn_token @ 'NOW'}"#;
    for edition in ["2015", "2018"] {
        assert_eq!(rows_in(edition, lib, script), ["0 false", "1 true"]);
    }
}

#[test]
fn macro_types() {
    let lib = "pub fn f(_: one!(u8), _: two![u16], _: three!{}) {}\n";
    let script = r#"?[index, name, brackets, tokens] := *param{param_index: index, type_id @ 'NOW'},
        *macro_type{type_id, name, brackets, tokens @ 'NOW'}"#;
    let expected = ["0 one Paren u8", "1 two Bracket u16", "2 three Brace "];
    assert_eq!(rows(lib, script), [expected; 2]);
}

#[test]
fn inferred_types() {
    let lib = "pub fn f(_: Vec<_>) {}\n";
    let script = r#"?[place] := *param{type_id @ 'NOW'},
        *type_contains{parent_type_id: type_id, child_type_id: child, place @ 'NOW'},
        *inferred_type{type_id: child @ 'NOW'}"#;
    assert_eq!(rows(lib, script), [["[0, 0]"]; 2]);
}

#[test]
fn extern_crate() {
    let script = "?[path] := *named_type{path @ 'NOW'}";
    assert_eq!(rows("extern crate core;\n", script), [[""; 0]; 2]);
}

/// The length of each array among the parameters of `f`.
const SIZES: &str = r#"?[index, size] := *function{id, name: "f" @ 'NOW'},
    *param{function_id: id, param_index: index, type_id @ 'NOW'},
    *array_type{type_id, length: size @ 'NOW'}"#;

#[test]
fn literal_sizes() {
    let lib = "pub fn f(_: [u8; 4], _: [u8; 4usize], _: [u8; 1_024]) {}\n";
    assert_eq!(rows(lib, SIZES), [["0 4", "1 4usize", "2 1_024"]; 2]);
}

#[test]
fn expression_sizes() {
    let lib = "pub fn f<const N: usize>(_: [u8; N], _: [u8; 1 + 2]) {}\n";
    assert_eq!(rows(lib, SIZES), [["0 N", "1 1 + 2"]; 2]);
}

#[test]
fn pointer_parts() {
    let lib = "pub fn f(_: for<'a, 'b> unsafe extern \"C\" fn(a: &'a u8, &'b u8, _: u8, rest: ...), _: extern fn()) {}\n";
    let table = "?[is_unsafe, is_extern, abi, binder] := \
        *function_type{is_unsafe, is_extern, abi, binder @ 'NOW'}";
    let expected = [
        "false true null []".to_string(),
        r#"true true C ["a", "b"]"#.to_string(),
    ];
    assert_eq!(rows(lib, table), [expected.clone(), expected]);
    let parts = "?[place, kind, name] := *type_part{place, kind, name @ 'NOW'} :order place";
    let expected = ["[0] ParamName a", "[2] ParamName _", "[3] Variadic rest"];
    assert_eq!(rows(lib, parts), [expected; 2]);
}

/// They are two nodes, but the search goes by what is inside them.
#[test]
fn search_ignores_param_names() {
    let lib = "pub struct S;\npub fn f(_: fn(a: S)) {}\npub fn g(_: fn(b: S)) {}\npub fn h(_: fn(S)) {}\n";
    for edition in ["2015", "2021"] {
        let db = stored(edition, lib);
        let id = db.raw_query("?[id] := *struct{id @ 'NOW'}").expect("S");
        let id = to_uuid(&id.rows[0][0]).expect("a UUID");
        let found = db.type_owners_for_target(id).expect("owners");
        let depths: Vec<_> = found.iter().map(|path| path.depth).collect();
        assert_eq!(depths, [1; 3], "{edition}");
    }
}

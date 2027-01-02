//! What this crate makes for the derives of `serde` and `thiserror` against what those packages make, for the types in
//! `rustc/modelled.rs` and `rustc/modelled_first.rs`. `rustc/make.sh` has saved that, without the bodies. The same for the
//! derives of ploke itself, with `rustc/own.rs`.

use std::collections::{BTreeMap, BTreeSet};

use ploke_mbe::{BuiltinDerive, DeriveFault, DeriveInput, DeriveItem, DerivePath, ModelledDerive};
use quote::ToTokens;
use syn::{Item, ItemImpl};

fn read(name: &str) -> String {
    let path = format!("{}/tests/rustc/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn input(item: &Item) -> Option<DeriveInput<'_>> {
    match item {
        Item::Struct(item) => Some(DeriveInput::Struct(item)),
        Item::Enum(item) => Some(DeriveInput::Enum(item)),
        Item::Union(item) => Some(DeriveInput::Union(item)),
        _ => None,
    }
}

/// The packages with which a file was expanded.
#[derive(Clone, Copy)]
struct Versions<'a> {
    serde: &'a str,
    error: &'a str,
}

impl Versions<'static> {
    const MODELLED: Self = Self {
        serde: "serde_derive 1.0.230",
        error: "thiserror-impl 2.0.18",
    };
    const FIRST: Self = Self {
        error: "thiserror-impl 1.0.69",
        ..Self::MODELLED
    };
}

/// The result of each modelled derive on an item.
fn derive(item: &Item, versions: Versions) -> Vec<Result<String, DeriveFault>> {
    let input = input(item).expect("a type");
    let text = ModelledDerive::text_of(input, &|_| true);
    let paths = DerivePath::all(input.attributes()).expect("a list");
    let made = paths.iter().filter_map(|path| {
        let name = path.names.last().expect("a name");
        let package = match &**name {
            "Serialize" | "Deserialize" => versions.serde,
            "Error" => versions.error,
            name => {
                BuiltinDerive::from_name(name).expect("built in");
                return None;
            }
        };
        let derive = ModelledDerive::find(package, name).expect("rules");
        Some(derive.expand(&text))
    });
    made.collect()
}

/// By type, sorted.
type Impls = BTreeMap<String, Vec<String>>;

/// The text of an impl. A name that a package only passes on is that of `core`.
fn add(impls: &mut Impls, mut item: ItemImpl, serde: &str) {
    let name = item.self_ty.to_token_stream().to_string().replace("r#", "");
    let name = name.split(' ').next().expect("a name").to_string();
    // `#[automatically_derived]`: some versions leave it away, and the graph does not have it.
    item.attrs.clear();
    for part in &mut item.items {
        let syn::ImplItem::Fn(method) = part else {
            panic!("a derive makes only methods");
        };
        method.attrs.clear();
        method.block.stmts.clear();
    }
    // rustc does not repeat `r#` where a name needs none.
    let mut text = item.to_token_stream().to_string().replace("r#", "");
    // `__private230`: the number is the patch of the version.
    let mut parts = text.split("__private");
    let first = parts.next().expect("a part").to_string();
    text = parts.fold(first, |text, part| {
        text + "__private" + part.trim_start_matches(|digit: char| digit.is_ascii_digit())
    });
    for (theirs, ours) in [
        (
            "_serde :: __private :: Result",
            ":: core :: result :: Result",
        ),
        // Some versions name the package of `#[serde(crate = "..")]` without an alias.
        (
            "crate :: packages :: passed_on :: __private :: Result",
            ":: core :: result :: Result",
        ),
        (
            "_serde :: __private :: Default",
            ":: core :: default :: Default",
        ),
        (
            ":: thiserror :: __private :: Error",
            ":: core :: error :: Error",
        ),
        // Before the next one, which is a part of it.
        (":: core :: error :: Error", "ERROR"),
        ("std :: error :: Error", "ERROR"),
        ("_serde", serde),
    ] {
        text = text.replace(theirs, ours);
    }
    let texts = impls.entry(name).or_default();
    texts.push(text);
    texts.sort();
}

/// The impls in an expanded file. Those of built-in derives are not marked in another way.
fn saved_impls(items: Vec<Item>, serde: &str, impls: &mut Impls) {
    for item in items {
        match item {
            Item::Impl(item) => {
                let last = item
                    .trait_
                    .as_ref()
                    .and_then(|(_, path, _)| path.segments.last());
                let is_modelled = match last {
                    Some(last) => match &*last.ident.to_string() {
                        "Serialize" | "Deserialize" | "Error" | "From" => true,
                        "Display" => !item.attrs.is_empty(),
                        _ => false,
                    },
                    // The other inherent impls are those of the file.
                    None => !serde.is_empty(),
                };
                if is_modelled {
                    add(impls, item, serde);
                }
            }
            // `const _: () = { extern crate serde as _serde; impl .. }`
            Item::Const(item) if item.ident == "_" => {
                let syn::Expr::Block(block) = *item.expr else {
                    panic!("a block");
                };
                let (mut serde, mut inner) = (String::new(), Vec::new());
                for part in block.block.stmts {
                    match part {
                        syn::Stmt::Item(Item::ExternCrate(_)) => serde = ":: serde".to_string(),
                        syn::Stmt::Item(Item::Use(line)) => {
                            let path = line.tree.to_token_stream().to_string();
                            serde = path.strip_suffix(" as _serde").expect("a name").to_string();
                        }
                        syn::Stmt::Item(item) => inner.push(item),
                        _ => {}
                    }
                }
                saved_impls(inner, &serde, impls);
            }
            _ => {}
        }
    }
}

fn compare(file: &str, versions: Versions, count: usize) {
    let expanded = read(&format!("{file}.txt"));
    let (impls, saved) = both(file, versions, &expanded);
    for (name, saved) in &saved {
        let made = impls.get(name).map(Vec::as_slice).unwrap_or_default();
        assert_eq!(made.join("\n"), saved.join("\n"), "{name}");
    }
    assert_eq!(impls.len(), saved.len());
    let all: usize = saved.values().map(Vec::len).sum();
    assert_eq!(all, count, "none was lost on the way");
}

/// The impls that this crate makes for the types in a file, and those in what rustc made of it.
fn both(file: &str, versions: Versions, expanded: &str) -> (Impls, Impls) {
    let mut impls = Impls::new();
    let items = syn::parse_file(&read(&format!("{file}.rs")))
        .expect("Rust")
        .items;
    for item in items.iter().filter(|item| input(item).is_some()) {
        for made in derive(item, versions) {
            let made = made.unwrap_or_else(|fault| panic!("{fault}: {}", item.to_token_stream()));
            for item in syn::parse_file(&made).expect("impls").items {
                let Item::Impl(item) = item else {
                    panic!("only impls");
                };
                add(&mut impls, item, "");
            }
        }
    }
    let expanded = expanded
        .split_once("#![feature")
        .expect("after the command")
        .1;
    let mut saved = Impls::new();
    let expanded = syn::parse_file(&format!("#![feature{expanded}")).expect("Rust");
    saved_impls(expanded.items, "", &mut saved);
    (impls, saved)
}

#[test]
fn impls_are_those_of_the_packages() {
    compare("modelled", Versions::MODELLED, 107);
}

#[test]
fn impls_are_those_of_the_first_thiserror() {
    compare("modelled_first", Versions::FIRST, 7);
}

/// An item without what the model leaves out: docs, `#[inline]`, `#[cfg]`, the code of functions, and the last comma.
fn plain(mut item: Item) -> String {
    match &mut item {
        Item::Impl(item) => {
            item.attrs.clear();
            for part in &mut item.items {
                if let syn::ImplItem::Fn(method) = part {
                    method.attrs.clear();
                    method.block.stmts.clear();
                }
            }
        }
        Item::Struct(item) => {
            item.attrs.clear();
            if let syn::Fields::Named(fields) = &mut item.fields {
                fields
                    .named
                    .iter_mut()
                    .for_each(|field| field.attrs.clear());
                if !fields.named.is_empty() && !fields.named.trailing_punct() {
                    fields.named.push_punct(Default::default());
                }
            }
        }
        _ => panic!("neither an impl nor a struct"),
    }
    let text = item.to_token_stream().to_string();
    // rustc does not write `r#gen` for a name of edition 2021.
    text.replace("'_row", "'a").replace("r#gen", "gen")
}

/// The own derives on the items at the top of `rustc/own.rs`, as [`ModelledDerive::SOURCES`] has them.
fn own_derive(item: &Item) -> Option<Result<String, DeriveFault>> {
    let item = input(item)?;
    let text = ModelledDerive::text_of(item, &|attributes| {
        let mut all = attributes.iter().filter(|it| it.path().is_ident("cfg"));
        !all.any(|it| it.to_token_stream().to_string().contains("not"))
    });
    let paths = DerivePath::all(item.attributes()).expect("a list");
    let mut own = ModelledDerive::SOURCES.iter();
    let own = own.find(|own| paths.iter().any(|path| path.names == [own.name]))?;
    assert_eq!(
        ModelledDerive::find(own.package, own.name),
        Some(own.derive)
    );
    Some(own.derive.expand(&text))
}

#[test]
fn what_the_own_derives_make_is_as_rustc_has_it() {
    let items = syn::parse_file(&read("own.rs")).expect("Rust").items;
    let uses: Vec<_> = items.iter().filter_map(own_derive).collect();
    assert_eq!(uses.len(), 8);
    let made = uses.into_iter().flat_map(|made| {
        let made = made.unwrap_or_else(|fault| panic!("{fault}"));
        syn::parse_file(&made).expect("items").items
    });
    let made: BTreeSet<_> = made.map(plain).collect();

    let before = items.iter().filter_map(|item| match item {
        Item::Struct(item) => Some(item.ident.to_string().replace("r#", "")),
        _ => None,
    });
    let before: BTreeSet<_> = before.collect();
    let expanded = read("own.txt");
    let expanded = expanded
        .split_once("#![feature")
        .expect("after the command")
        .1;
    let expanded = syn::parse_file(&format!("#![feature{expanded}")).expect("Rust");
    let saved = expanded.items.into_iter().filter(|item| match item {
        Item::Struct(item) => !before.contains(&item.ident.to_string()),
        Item::Impl(item) => {
            let of = item.self_ty.to_token_stream().to_string();
            let of_trait = item
                .trait_
                .as_ref()
                .and_then(|(_, path, _)| path.segments.last());
            let of_trait = of_trait
                .map(|last| last.ident.to_string())
                .unwrap_or_default();
            let is_written = ["TrackingHash", "NodeId", "Own", "QueryResult"].contains(&&*of);
            // Two internal traits of the compiler, which `BuiltinDerive` leaves out too
            !is_written && !["StructuralPartialEq", "TrivialClone"].contains(&&*of_trait)
        }
        _ => false,
    });
    let saved: BTreeSet<_> = saved.map(plain).collect();
    let join = |all: &BTreeSet<String>| all.iter().cloned().collect::<Vec<_>>().join("\n");
    assert_eq!(join(&made), join(&saved));
    assert_eq!(saved.len(), 42, "none was lost on the way");
}

#[test]
fn an_own_derive_has_no_rules_for_what_it_refuses() {
    let fault = |text: &str| {
        let item = syn::parse_str(text).expect("an item");
        own_derive(&item).expect("a derive").expect_err("an error")
    };
    for name in ["ExpectedData", "GenerateNodeInfo", "CozoRow"] {
        let refused = DeriveFault::Refused { name: name.into() };
        for item in [
            "struct S(u8);",
            "struct S;",
            "enum E { A }",
            "union U { id: u8 }",
            "struct S<T> { id: T }",
            "struct S<'a> { id: &'a u8 }",
            "struct S where u8: Copy { id: u8 }",
        ] {
            assert_eq!(
                fault(&format!("#[derive({name})] {item}")),
                refused,
                "{item}"
            );
        }
    }
    let refused = |name: &str| DeriveFault::Refused { name: name.into() };
    assert_eq!(
        fault("#[derive(GenerateNodeInfo)] struct S { a: u8 }"),
        refused("GenerateNodeInfo")
    );
    assert_eq!(
        fault("#[derive(ExpectedData)] struct r#try { a: u8 }"),
        refused("ExpectedData")
    );
    let twice =
        fault("#[derive(ExpectedData)] struct S { #[expected(text)] #[expected(hash)] a: u8 }");
    assert!(matches!(twice, DeriveFault::Attribute { .. }), "{twice:?}");
    for attribute in [
        "expected(new)",
        "expected(skip)",
        "expected",
        "expected(a: u8)",
    ] {
        let made = fault(&format!(
            "#[derive(ExpectedData)] struct S {{ #[{attribute}] a: u8 }}"
        ));
        assert!(
            matches!(made, DeriveFault::Syntax { .. }),
            "{attribute}: {made:?}"
        );
    }
    let made = fault("#[derive(CozoRow)] struct S { #[cozo(col)] a: u8 }");
    assert!(matches!(made, DeriveFault::Syntax { .. }), "{made:?}");
}

#[test]
fn an_unknown_attribute_is_an_error() {
    let fault = |text: &str| {
        let item = syn::parse_str(text).expect("an item");
        let mut made = derive(&item, Versions::MODELLED);
        made.pop().expect("a derive").expect_err("an error")
    };
    let unknown = |name: &str| DeriveFault::Attribute { name: name.into() };
    let made = fault("#[derive(Serialize)] #[serde(tag = \"t\", brand_new)] struct S;");
    assert_eq!(made, unknown("brand_new"));
    // It is one of a field, not of a container.
    let made = fault("#[derive(Serialize)] #[serde(flatten)] struct S;");
    assert_eq!(made, unknown("flatten"));
    let made = fault("#[derive(Deserialize)] enum E { #[serde(new = 1)] A }");
    assert_eq!(made, unknown("new"));
    let made = fault("#[derive(Error)] #[error(brand_new)] struct S;");
    assert!(matches!(made, DeriveFault::Syntax { .. }), "{made:?}");
    let made = fault("#[derive(Error)] #[error(transparent)] struct S(u8, u8);");
    assert_eq!(made, DeriveFault::Transparent);
    assert_eq!(
        fault("#[derive(Serialize)] union U { a: u8 }"),
        DeriveFault::Union
    );
}

#[test]
fn only_compared_versions_have_rules() {
    let saved = read("versions.txt");
    let find = |package: &str| {
        let name = match package.starts_with("serde") {
            true => "Serialize",
            false => "Error",
        };
        ModelledDerive::find(package, name)
    };
    for line in saved.lines() {
        let (package, result) = line.rsplit_once(' ').expect("a result");
        assert_eq!(find(package).is_some(), result == "same", "{line}");
    }
    let has_result = |package: &str| saved.lines().any(|line| line.starts_with(package));
    for known in ModelledDerive::COMPARED {
        for patch in known.patches.clone() {
            let package = format!("{} {}.{patch}", known.package, known.start);
            assert!(has_result(&format!("{package} ")), "{package}");
        }
    }
    for unknown in [
        "serde_derive 1.0.229",
        "serde_derive 1.0.231",
        "serde_derive 1.0.230-rc.1",
        "serde_derive 1.1.200",
        "serde_derive 2.0.200",
        "serde_derive 1",
        "thiserror-impl 1.0.230",
        "thiserror-impl 2.0.28",
        "thiserror-impl 3.0.0",
    ] {
        assert_eq!(find(unknown), None, "{unknown}");
    }
    let find = ModelledDerive::find;
    assert_eq!(find("rkyv_derive 1.0.228", "Serialize"), None);
    assert_eq!(find("serde_derive 1.0.228", "Error"), None);
    assert_eq!(find("thiserror-impl 2.0.18", "Serialize"), None);
}

/// Compares the versions in a folder, such as `serde-1.0.228.txt`, and saves which make the same impls.
#[test]
#[ignore = "needs the folder that `rustc/versions.sh` makes, in `EXPANDED`"]
fn save_the_versions_with_the_same_impls() {
    let folder = std::env::var("EXPANDED").expect("the folder");
    let mut lines = Vec::new();
    for file in std::fs::read_dir(folder).expect("a folder") {
        let path = file.expect("a file").path();
        if path.extension().is_none_or(|extension| extension != "txt") {
            continue;
        }
        let name = path.file_stem().expect("a name").to_string_lossy();
        let (package, version) = name.rsplit_once('-').expect("a version");
        let (file, package, others) = match (package, &version[..1]) {
            ("serde", _) => ("modelled", "serde_derive", Versions::MODELLED),
            (_, "1") => ("modelled_first", "thiserror-impl", Versions::FIRST),
            _ => ("modelled", "thiserror-impl", Versions::MODELLED),
        };
        let full = format!("{package} {version}");
        // Without rules of its own it is compared with the version that the rules are from.
        let is_known = |name: &str| ModelledDerive::find(&full, name).is_some();
        let versions = match package {
            "serde_derive" if is_known("Serialize") => Versions {
                serde: &full,
                ..others
            },
            "thiserror-impl" if is_known("Error") => Versions {
                error: &full,
                ..others
            },
            _ => others,
        };
        let expanded = std::fs::read_to_string(&path).expect("a text");
        let (made, saved) = both(file, versions, &expanded);
        for (name, saved) in &saved {
            let made = made.get(name).map(Vec::as_slice).unwrap_or_default();
            if made != saved {
                println!(
                    "{full} {name}\n  {}\n  {}",
                    made.join("\n  "),
                    saved.join("\n  ")
                );
            }
        }
        let is_same = made == saved && !saved.is_empty();
        let result = if is_same { "same" } else { "other" };
        let patch: u32 = version[4..].parse().expect("a number");
        lines.push((
            package,
            version[..1].to_string(),
            patch,
            format!("{full} {result}\n"),
        ));
    }
    lines.sort();
    let text: String = lines.into_iter().map(|(.., line)| line).collect();
    let saved = format!("{}/tests/rustc/versions.txt", env!("CARGO_MANIFEST_DIR"));
    std::fs::write(saved, text).expect("saved");
}

/// Types with a parameter are not shared between impls. One that is not in the list would be, without any error.
#[test]
fn all_parameters_of_the_made_impls_are_listed() {
    // Those that no item in the files has itself.
    const ADDED: [&str; 6] = ["'_request", "'_row", "'de", "__D", "__H", "__S"];
    let mut added = BTreeSet::new();
    for (file, versions) in [
        ("modelled", Versions::MODELLED),
        ("modelled_first", Versions::FIRST),
        ("derives", Versions::MODELLED),
        ("own", Versions::MODELLED),
    ] {
        let items = syn::parse_file(&read(&format!("{file}.rs")))
            .expect("Rust")
            .items;
        for (item, input) in items.iter().filter_map(|item| Some((item, input(item)?))) {
            let built_in = DeriveItem::read(input, &|_| true).expect("an item");
            let paths = DerivePath::all(input.attributes()).expect("a list");
            let names = paths.iter().filter_map(|path| path.names.last());
            let derives = names.filter_map(|name| BuiltinDerive::from_name(name));
            let mut made: Vec<_> = derives
                .filter_map(|it| built_in.expand(it, None).ok())
                .collect();
            let others = match file {
                "own" => own_derive(item).into_iter().collect(),
                _ => derive(item, versions),
            };
            made.extend(others.into_iter().map(|text| text.expect("items")));
            let listed = input.names_of_params();
            for made in syn::parse_file(&made.concat()).expect("items").items {
                let made = match made {
                    Item::Impl(made) => made,
                    Item::Struct(made) if file == "own" => {
                        assert!(made.generics.params.is_empty());
                        continue;
                    }
                    _ => panic!("only impls"),
                };
                let methods = made.items.iter().filter_map(|part| match part {
                    syn::ImplItem::Fn(method) => Some(&method.sig.generics),
                    syn::ImplItem::Type(part) if file == "own" => {
                        assert!(part.generics.params.is_empty());
                        None
                    }
                    _ => panic!("a derive makes only methods"),
                });
                for param in methods.chain([&made.generics]).flat_map(|it| &it.params) {
                    let name = match param {
                        syn::GenericParam::Lifetime(param) => param.lifetime.to_string(),
                        syn::GenericParam::Type(param) => param.ident.to_string(),
                        syn::GenericParam::Const(param) => param.ident.to_string(),
                    };
                    assert!(listed.contains(&name), "{name}: {}", made.to_token_stream());
                    if ADDED.contains(&&*name) {
                        added.insert(name);
                    }
                }
            }
        }
    }
    assert_eq!(
        added,
        BTreeSet::from(ADDED.map(str::to_string)),
        "the files have all of them"
    );
}

/// `syn_parser` tells a path that a derive has written from one of the item by the space after the `::`.
#[test]
fn only_the_own_paths_of_a_derive_have_no_space() {
    let plain = "<X: ::item::Has<::item::A>, Y>(pub ::item::B<::item::C>, [::item::D; 2], X::Of, <Y as ::item::Has>::Of, \
        PhantomData<dyn for<'a> ::item::Fun<&'a u8, Out = ::item::E>>)";
    let tuple = format!("struct Made{plain} where X::Of: ::item::F, Y: ::item::Has;");
    let named = "#[repr(packed)] struct Made<X: ::item::Has> { a: ::item::B, b: Option<::item::C>, c: X::Of }";
    let variants = format!(
        "enum Made{} {{ #[default] None, One{} , Two {{ a: ::item::B }} }}",
        "<X: ::item::Has>", "(::item::B, X::Of)"
    );
    let with_serde = "struct Made<X: ::item::Has> { #[serde(with = \"::item::with\")] a: ::item::B, \
        #[serde(default = \"::item::make\", skip)] b: X, \
        #[serde(serialize_with = \"::item::ser\", deserialize_with = \"::item::de\", bound = \"X: ::item::F\")] c: X, \
        #[serde(skip_serializing_if = \"::item::is_none\")] d: Option<::item::C> }";
    let as_other = "#[serde(from = \"::item::B\", into = \"::item::B\")] #[derive(Clone)] struct Made<X: ::item::Has>(X);";
    let with_error = "enum Made<X: ::item::Has> { #[error(\"{0} {x}\", x = ::item::f())] One(::item::B), \
        #[error(transparent)] Two(#[from] ::item::C), #[error(fmt = ::item::show)] Three { source: ::item::D, x: X } }";
    let of_ploke =
        "#[cozo(relation = \"made\")] struct Made { id: ::item::A, name: Option<::item::B> }";
    let items = [
        &tuple, named, &variants, with_serde, as_other, with_error, of_ploke,
    ];
    let (mut own, mut of_item) = (0, 0);
    let mut done = BTreeSet::new();
    let mut check = |derive: &str, made: &str| {
        for (at, _) in made.match_indices("::") {
            let before = made[..at].trim_end();
            let is_start = !before
                .ends_with(|one: char| one.is_alphanumeric() || one == '_' || one == '>')
                || ["as", "dyn", "impl", "for<'a>"]
                    .iter()
                    .any(|word| before.ends_with(word));
            if !is_start {
                continue;
            }
            let after = &made[at + 2..];
            let is_item = after.trim_start().starts_with("item");
            assert_eq!(after.starts_with(' '), is_item, "{derive}: {}", &made[at..]);
            *if is_item { &mut of_item } else { &mut own } += 1;
        }
    };
    for item in items {
        let item: syn::Item = syn::parse_str(item).expect("an item");
        let input = match &item {
            syn::Item::Struct(item) => DeriveInput::Struct(item),
            syn::Item::Enum(item) => DeriveInput::Enum(item),
            _ => unreachable!(),
        };
        let read = DeriveItem::read(input, &|_| true).expect("an item");
        let names = [
            "Clone",
            "Copy",
            "Debug",
            "Default",
            "Eq",
            "Hash",
            "Ord",
            "PartialEq",
            "PartialOrd",
        ];
        for name in names {
            let derive = BuiltinDerive::from_name(name).expect("a derive");
            if let Ok(made) = read.expand(derive, None) {
                check(name, &made);
            }
        }
        let text = ModelledDerive::text_of(input, &|_| true);
        for derive in [
            ModelledDerive::Serialize,
            ModelledDerive::Deserialize,
            ModelledDerive::ErrorOne,
            ModelledDerive::ErrorTwo,
            ModelledDerive::ExpectedData,
            ModelledDerive::NodeInfo,
            ModelledDerive::CozoRow,
        ] {
            if let Ok(made) = derive.expand(&text) {
                check(&format!("{derive:?}"), &made);
                done.insert(format!("{derive:?}"));
            }
        }
    }
    assert_eq!(done.len(), 7, "{done:?}");
    assert!(own > 100 && of_item > 50, "{own}, {of_item}");
}

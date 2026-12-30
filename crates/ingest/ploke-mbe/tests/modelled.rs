//! What this crate makes for the derives of `serde` and `thiserror` against what those packages make, for the types in
//! `rustc/modelled.rs` and `rustc/modelled_first.rs`. `rustc/make.sh` has saved that, without the bodies.

use std::collections::BTreeMap;

use ploke_mbe::{BuiltinDerive, DeriveFault, DeriveInput, DerivePath, ModelledDerive};
use quote::ToTokens;
use syn::{Attribute, Item, ItemImpl};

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

/// The result of each modelled derive on an item. `error`: which version of `thiserror` the file has.
fn derive(item: &Item, error: ModelledDerive) -> Vec<Result<String, DeriveFault>> {
    let input = input(item).expect("a type");
    let text = ModelledDerive::text_of(input, &|_| true);
    let paths = DerivePath::all(input.attributes()).expect("a list");
    let made = paths.iter().filter_map(|path| {
        let derive = match &*path.names.last().expect("a name").clone() {
            "Serialize" => ModelledDerive::Serialize,
            "Deserialize" => ModelledDerive::Deserialize,
            "Error" => error,
            name => {
                BuiltinDerive::from_name(name).expect("built in");
                return None;
            }
        };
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
    let is_mark = |it: &Attribute| it.path().is_ident("automatically_derived");
    item.attrs.retain(is_mark);
    for part in &mut item.items {
        let syn::ImplItem::Fn(method) = part else {
            panic!("a derive makes only methods");
        };
        method.attrs.clear();
        method.block.stmts.clear();
    }
    // rustc does not repeat `r#` where a name needs none.
    let mut text = item.to_token_stream().to_string().replace("r#", "");
    for (theirs, ours) in [
        (
            "_serde :: __private230 :: Result",
            ":: core :: result :: Result",
        ),
        (
            "_serde :: __private230 :: Default",
            ":: core :: default :: Default",
        ),
        (
            ":: thiserror :: __private18 :: Error",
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

fn compare(file: &str, error: ModelledDerive, count: usize) {
    let mut impls = Impls::new();
    let items = syn::parse_file(&read(&format!("{file}.rs")))
        .expect("Rust")
        .items;
    for item in items.iter().filter(|item| input(item).is_some()) {
        for made in derive(item, error) {
            let made = made.unwrap_or_else(|fault| panic!("{fault}: {}", item.to_token_stream()));
            for item in syn::parse_file(&made).expect("impls").items {
                let Item::Impl(item) = item else {
                    panic!("only impls");
                };
                add(&mut impls, item, "");
            }
        }
    }
    let text = read(&format!("{file}.txt"));
    let expanded = text.split_once("#![feature").expect("after the command").1;
    let mut saved = Impls::new();
    let expanded = syn::parse_file(&format!("#![feature{expanded}")).expect("Rust");
    saved_impls(expanded.items, "", &mut saved);

    for (name, saved) in &saved {
        let made = impls.get(name).map(Vec::as_slice).unwrap_or_default();
        assert_eq!(made.join("\n"), saved.join("\n"), "{name}");
    }
    assert_eq!(impls.len(), saved.len());
    let all: usize = saved.values().map(Vec::len).sum();
    assert_eq!(all, count, "none was lost on the way");
}

#[test]
fn impls_are_those_of_the_packages() {
    compare("modelled", ModelledDerive::ErrorTwo, 107);
}

#[test]
fn impls_are_those_of_the_first_thiserror() {
    compare("modelled_first", ModelledDerive::ErrorOne, 7);
}

#[test]
fn an_unknown_attribute_is_an_error() {
    let fault = |text: &str| {
        let item = syn::parse_str(text).expect("an item");
        let mut made = derive(&item, ModelledDerive::ErrorTwo);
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
fn only_the_versions_that_are_known_have_rules() {
    let find = ModelledDerive::find;
    assert_eq!(
        find("serde_derive 1.0.100", "Serialize"),
        Some(ModelledDerive::Serialize)
    );
    assert_eq!(
        find("thiserror-impl 1.0.69", "Error"),
        Some(ModelledDerive::ErrorOne)
    );
    assert_eq!(
        find("thiserror-impl 2.0.18", "Error"),
        Some(ModelledDerive::ErrorTwo)
    );
    assert_eq!(find("thiserror-impl 3.0.0", "Error"), None);
    assert_eq!(find("rkyv_derive 0.8.0", "Serialize"), None);
    assert_eq!(find("serde_derive 1.0.100", "Error"), None);
}

//! The derives in `rustc/derives.rs` and `rustc/derives_rejected.rs`, and what rustc makes of them, which
//! `rustc/make.sh` has saved. Compared is what this crate makes of an impl, with the code: see `wanted_impl`.

use std::collections::{BTreeMap, HashMap};

use ploke_mbe::{
    Around, BuiltinDerive, COMPARED, ComparedRustc, DeriveError, DeriveFault, DeriveInput,
    DeriveItem, DerivePath, Edition, PackageIndex, Rules, Tokens,
};
use quote::ToTokens;
use syn::punctuated::Punctuated;
use syn::{Attribute, Fields, Item, Meta};

fn read(name: &str) -> String {
    let path = format!("{}/tests/rustc/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The conditions of the test files.
fn holds(condition: &Meta) -> bool {
    match &*condition.to_token_stream().to_string().replace(' ', "") {
        "all()" | "not(any())" => true,
        "any()" => false,
        other => panic!("`{other}` is unknown"),
    }
}

fn is_active(attributes: &[Attribute]) -> bool {
    let mut conditions = attributes.iter().filter(|it| it.path().is_ident("cfg"));
    conditions.all(|it| holds(&it.parse_args().expect("a condition")))
}

/// Puts what a `cfg_attr` holds in its place, as the parser does before it reads an item.
fn open_conditions(attributes: &mut Vec<Attribute>) {
    let mut opened = Vec::new();
    for attribute in attributes.drain(..) {
        if !attribute.path().is_ident("cfg_attr") {
            opened.push(attribute);
            continue;
        }
        let parts = attribute.parse_args_with(Punctuated::<Meta, syn::Token![,]>::parse_terminated);
        let mut parts = parts.expect("a list").into_iter();
        if holds(&parts.next().expect("a condition")) {
            let mut inner = parts.map(|meta| Attribute {
                meta,
                ..attribute.clone()
            });
            let mut inner = inner.by_ref().collect();
            open_conditions(&mut inner);
            opened.append(&mut inner);
        }
    }
    *attributes = opened;
}

fn open_all(item: &mut Item) {
    let open_fields = |fields: &mut Fields| {
        for field in fields {
            open_conditions(&mut field.attrs);
        }
    };
    match item {
        Item::Struct(item) => {
            open_conditions(&mut item.attrs);
            open_fields(&mut item.fields);
        }
        Item::Enum(item) => {
            open_conditions(&mut item.attrs);
            for variant in &mut item.variants {
                open_conditions(&mut variant.attrs);
                open_fields(&mut variant.fields);
            }
        }
        _ => {}
    }
}

fn input(item: &Item) -> Option<DeriveInput<'_>> {
    match item {
        Item::Struct(item) => Some(DeriveInput::Struct(item)),
        Item::Enum(item) => Some(DeriveInput::Enum(item)),
        Item::Union(item) => Some(DeriveInput::Union(item)),
        _ => None,
    }
}

/// The impls for an item, or what is refused. Every path in the files means the derive of `std`.
fn derive(mut item: Item, compiler: ComparedRustc) -> Vec<Result<String, DeriveError>> {
    open_all(&mut item);
    let input = input(&item).expect("a type");
    let paths = match DerivePath::all(input.attributes()) {
        Ok(paths) => paths,
        Err(error) => return vec![Err(error)],
    };
    let read = DeriveItem::read(input, &is_active);
    let derive_of = |path: &DerivePath| {
        BuiltinDerive::from_name(path.names.last().expect("a name")).expect("built in")
    };
    let made = paths.iter().map(|path| {
        let known = paths.iter().filter(|it| it.attribute <= path.attribute);
        let known: Vec<_> = known.map(derive_of).collect();
        let around = Some(Around {
            compiler,
            known: &known,
        });
        let read = read.clone();
        let read = read.and_then(|item| item.expand(derive_of(path), around));
        read.map_err(|error| {
            let at = error.at.or(Some(path.bytes.start));
            DeriveError { at, ..error }
        })
    });
    made.collect()
}

/// The text of an impl. What only the compiler uses is not made: two traits, the hidden method of `Eq`, all
/// attributes, and in `clone` the declarations that check the types. That a derive made the impl, its call says.
fn wanted_impl(mut item: syn::ItemImpl) -> Option<String> {
    let trait_name = item.trait_.as_ref()?.1.segments.last()?.ident.to_string();
    if ["StructuralPartialEq", "TrivialClone"].contains(&trait_name.as_str()) {
        return None;
    }
    item.attrs.clear();
    item.items.retain_mut(|part| {
        let syn::ImplItem::Fn(method) = part else {
            panic!("a derive makes only methods");
        };
        method.attrs.clear();
        let is_check = |it: &syn::Stmt| matches!(it, syn::Stmt::Local(it) if it.init.is_none());
        method.block.stmts.retain(|it| !is_check(it));
        method.sig.ident != "assert_fields_are_eq"
    });
    // rustc does not repeat `r#` where a name needs none, and puts a comma after the last part of a long line.
    let text = item.to_token_stream().to_string().replace("r#", "");
    Some(text.replace(" , }", " }"))
}

/// The texts of the impls for each type, sorted, since rustc puts those of a later attribute first.
type Impls = BTreeMap<String, Vec<String>>;

fn add(impls: &mut Impls, item: syn::ItemImpl) {
    let syn::Type::Path(on) = &*item.self_ty else {
        panic!("a derive is on a named type");
    };
    let name = on.path.segments[0].ident.to_string();
    if let Some(text) = wanted_impl(item) {
        let texts = impls.entry(name).or_default();
        texts.push(text);
        texts.sort();
    }
}

fn inner_items(item: Item) -> Vec<Item> {
    match item {
        Item::Mod(item) => item.content.expect("a body").1,
        Item::Fn(item) => {
            let items = item.block.stmts.into_iter().filter_map(|it| match it {
                syn::Stmt::Item(item) => Some(item),
                _ => None,
            });
            items.collect()
        }
        _ => Vec::new(),
    }
}

/// The impls that rustc has made, of these items and those in modules and functions.
fn saved_impls(items: Vec<Item>, impls: &mut Impls) {
    for item in items {
        match item {
            Item::Impl(item) => {
                let is_derived = |it: &Attribute| it.path().is_ident("automatically_derived");
                if item.attrs.iter().any(is_derived) {
                    add(impls, item);
                }
            }
            other => saved_impls(inner_items(other), impls),
        }
    }
}

/// All types that a text has or makes.
fn types(text: &str, macros: &mut HashMap<String, Rules>) -> Vec<Item> {
    let mut found = Vec::new();
    let mut open = syn::parse_file(text).expect("Rust").items;
    open.reverse();
    while let Some(item) = open.pop() {
        match item {
            Item::Macro(item) => {
                let tokens = Tokens::written(item.mac.tokens, text);
                if let Some(name) = item.ident {
                    let rules = Rules::new(tokens, Edition::E2024).expect("rules");
                    macros.insert(name.to_string(), rules);
                    continue;
                }
                let name = item.mac.path.segments[0].ident.to_string();
                let made = macros[&name].expand(&tokens, PackageIndex(0));
                found.extend(types(made.expect("a match").text(), macros));
            }
            Item::Mod(_) | Item::Fn(_) => open.extend(inner_items(item)),
            item if input(&item).is_some() => found.push(item),
            _ => {}
        }
    }
    found
}

/// The derive comes before `number!()` is expanded, and so does not know that the field is a number.
#[test]
fn a_type_that_a_macro_makes_is_not_compared_first() {
    let read = |first: &str| {
        let text = format!("struct S {{ a: {first}, b: Vec<u8>, c: u8 }}");
        let item = syn::parse_str(&text).expect("a struct");
        DeriveItem::read(input(&item).expect("a type"), &is_active).expect("an item")
    };
    let item = read("u8").as_written(read("number!()"));
    let around = Some(Around {
        compiler: last(),
        known: &[],
    });
    let made = item.expand(BuiltinDerive::PartialEq, around);
    let wanted = "self.c == other.c && self.a == other.a && self.b == other.b";
    assert!(made.expect("an impl").contains(wanted));
}

#[test]
fn impls_are_those_of_each_compared_rustc() {
    COMPARED.into_iter().for_each(assert_same_impls);
    let release = |version| ComparedRustc::find(version).map(ComparedRustc::release);
    assert_eq!(release("1.101.0 (4fe83d837 2026-12-22)"), Some("1.101.0"));
    assert_eq!(release("1.101.0"), Some("1.101.0"));
    assert_eq!(release("1.101.0-nightly (4fe83d837 2026-11-01)"), None);
    assert_eq!(release("1.100.0 (4fe83d837 2026-11-12)"), None);
}

fn assert_same_impls(release: &str) {
    let compiler = ComparedRustc::find(release).expect("compared");
    let mut impls = Impls::new();
    let mut made = 0;
    for item in types(&read("derives.rs"), &mut HashMap::new()) {
        for text in derive(item, compiler) {
            let text = text.expect("an impl");
            add(&mut impls, syn::parse_str(&text).expect("an impl"));
            made += 1;
        }
    }
    let text = read(&format!("derives_{release}.txt"));
    assert!(text.starts_with(&format!("rustc {release} (")));
    let expanded = text.splitn(3, '\n').nth(2).expect("after two lines");
    let mut saved = Impls::new();
    saved_impls(syn::parse_file(expanded).expect("Rust").items, &mut saved);

    for (name, saved) in &saved {
        assert_eq!(impls.get(name), Some(saved), "{name}");
    }
    let count: usize = saved.values().map(Vec::len).sum();
    assert_eq!((impls.len(), made), (saved.len(), count));
    assert_eq!(saved.len(), 69, "none was lost on the way");
}

fn last() -> ComparedRustc {
    let release = COMPARED.last().expect("a release");
    ComparedRustc::find(release).expect("compared")
}

/// What rustc says in place of this fault.
fn message(fault: &DeriveFault) -> &'static str {
    match fault {
        DeriveFault::NoList => "malformed `derive` attribute",
        DeriveFault::NoPath => "expected path to a trait, found literal",
        DeriveFault::Arguments => "traits in `#[derive(...)]` don't accept",
        DeriveFault::Union => "this trait cannot be derived for unions",
        DeriveFault::PackedEnum => "the `repr(packed)` attribute cannot be used on enums",
        DeriveFault::MacroInField => "`derive` cannot be used on items with type macros",
        DeriveFault::NoDefault => "`#[derive(Default)]` on enum with no `#[default]`",
        DeriveFault::TwoDefaults => "multiple declared defaults",
        DeriveFault::DefaultFields | DeriveFault::DefaultPlace => {
            "the `#[default]` attribute may only be used on unit enum variants"
        }
        DeriveFault::DefaultOpen => "default variant must be exhaustive",
        DeriveFault::DefaultRepeated => "multiple `#[default]` attributes",
        DeriveFault::DefaultArguments => "`#[default]` attribute does not accept a value",
        other => panic!("not one of rustc's: {other}"),
    }
}

#[test]
fn what_rustc_refuses_is_refused_at_the_same_line() {
    let text = read("derives_rejected.rs");
    let mut refused = BTreeMap::new();
    let mut accepted = 0;
    for item in syn::parse_file(&text).expect("Rust").items {
        if input(&item).is_none_or(|input| !DerivePath::has_some(input.attributes())) {
            continue;
        }
        for made in derive(item, last()) {
            let Err(error) = made else {
                accepted += 1;
                continue;
            };
            let start = error.at.expect("a place");
            let line = text[..start].matches('\n').count() + 1;
            refused.insert(line, error.fault);
        }
    }
    // `derives_rejected.rs:13:1: error[E0774]: message`
    let saved = read("derives_rejected.txt");
    let mut count = 0;
    for error in saved.lines() {
        let Some(error) = error.strip_prefix("derives_rejected.rs:") else {
            continue;
        };
        // On another item than a type. `syn_parser` finds those: `a_derive_that_rustc_refuses_says_why`.
        if error.contains("may only be applied to") {
            continue;
        }
        let line: usize = error.split(':').next().unwrap().parse().expect("a line");
        let fault = refused.get(&line).unwrap_or_else(|| panic!("{error}"));
        assert!(error.contains(message(fault)), "{fault:?}, but {error}");
        count += 1;
    }
    assert_eq!((refused.len(), accepted), (count, 1), "{refused:#?}");
}

/// rustc accepts these, so nothing may be left out in silence.
#[test]
fn what_is_not_supported_is_an_error() {
    let fault = |text: &str| {
        let mut made = derive(syn::parse_str(text).expect("an item"), last());
        made.pop().expect("a derive").expect_err("an error").fault
    };
    let made = fault("#[derive_const(Clone)] struct S;");
    assert_eq!(made, DeriveFault::Const);
    let made = fault("#[derive(Clone)] struct S<T>(T, [u8; { #[cfg(any())] {} 1 }]);");
    assert_eq!(made, DeriveFault::ConditionInField);
}

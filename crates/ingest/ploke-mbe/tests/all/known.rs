//! The lines of `KnownMacro` against what rustc makes of the uses in `rustc/known.rs`. `rustc/make.sh` has saved that, with the
//! versions of the packages.

use std::collections::{BTreeMap, BTreeSet};

use ploke_mbe::KnownMacro;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::visit::{self, Visit};

fn read(path: &str) -> String {
    let path = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// What a module has, at any depth, also in functions.
#[derive(Default)]
struct Found {
    /// The header of each impl, with the last name of its trait and the name of its type.
    impls: Vec<(String, Option<String>, String)>,
    /// What others can name: each item that is in no function, with the names of what it is in.
    items: BTreeSet<String>,
    /// All of each function that is in no other one, but for its name and the code in its braces.
    heads: BTreeMap<String, String>,
    around: Vec<String>,
    is_in_code: bool,
}

/// The name of a type without its arguments.
fn name_of(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(ty) => ty.path.segments.last().expect("a name").ident.to_string(),
        ty => ty.to_token_stream().to_string(),
    }
}

fn has_impl(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(name) => name == "impl",
        TokenTree::Group(group) => has_impl(group.stream()),
        _ => false,
    })
}

impl Found {
    fn of(module: &syn::ItemMod) -> Self {
        let mut found = Self::default();
        let (_, items) = module.content.as_ref().expect("the module is here");
        items.iter().for_each(|item| found.visit_item(item));
        found
    }

    fn add(&mut self, name: String) {
        if !self.is_in_code {
            self.items
                .insert([&self.around[..], &[name]].concat().join("::"));
        }
    }

    fn add_head(&mut self, attributes: &[syn::Attribute], sig: &syn::Signature, rest: &str) {
        if !self.is_in_code {
            let name = [&self.around[..], &[sig.ident.to_string()]].concat();
            let attributes = attributes.iter().map(|one| one.to_token_stream());
            let attributes: String = attributes.map(|one| format!("{one}\n")).collect();
            let sig = sig.to_token_stream().to_string();
            // rustc prints no comma after the last parameter or the last part of a `where`.
            let sig = sig.replace(" ,)", ")");
            let sig = sig.trim_end_matches([',', ' ']);
            let head = format!("{attributes}{rest} {sig}");
            let other = self.heads.insert(name.join("::"), head);
            assert_eq!(other, None, "two functions with one name");
        }
    }

    fn inside(&mut self, name: String, visit: impl FnOnce(&mut Self)) {
        self.add(name.clone());
        self.around.push(name);
        visit(self);
        self.around.pop();
    }
}

impl<'a> Visit<'a> for Found {
    fn visit_block(&mut self, block: &'a syn::Block) {
        let was_in_code = std::mem::replace(&mut self.is_in_code, true);
        visit::visit_block(self, block);
        self.is_in_code = was_in_code;
    }

    fn visit_item(&mut self, item: &'a syn::Item) {
        match item {
            syn::Item::Fn(item) => {
                self.add(format!("fn {}", item.sig.ident));
                let vis = item.vis.to_token_stream().to_string();
                self.add_head(&item.attrs, &item.sig, &vis);
            }
            syn::Item::Struct(item) => self.add(format!("struct {}", item.ident)),
            syn::Item::Enum(item) => self.add(format!("enum {}", item.ident)),
            // `#[test]` of rustc makes these beside the function, for the list of tests.
            syn::Item::ExternCrate(item) if item.ident == "test" => return,
            syn::Item::Static(item) if item.attrs.iter().any(is_marker) => return,
            syn::Item::Const(item) => self.add(format!("const {}", item.ident)),
            syn::Item::Use(item) => self.add(item.to_token_stream().to_string()),
            syn::Item::Trait(item) => {
                let name = format!("trait {}", item.ident);
                return self.inside(name, |found| visit::visit_item_trait(found, item));
            }
            syn::Item::Impl(item) => {
                let of_trait = item.trait_.as_ref().map(|(_, path, _)| path);
                let name =
                    of_trait.map(|path| path.segments.last().expect("a name").ident.to_string());
                let header = format!(
                    "impl {} for {}",
                    of_trait.to_token_stream(),
                    item.self_ty.to_token_stream()
                );
                self.impls
                    .push((header.clone(), name, name_of(&item.self_ty)));
                // Those of derives are in `impls` alone.
                self.around.push(header);
                visit::visit_item_impl(self, item);
                self.around.pop();
                return;
            }
            // Of another kind than those in the uses
            item if !self.is_in_code => panic!("an item more: {}", item.to_token_stream()),
            _ => {}
        }
        visit::visit_item(self, item);
    }

    fn visit_trait_item(&mut self, item: &'a syn::TraitItem) {
        if let syn::TraitItem::Fn(item) = item {
            let has_code = if item.default.is_some() { "{}" } else { ";" };
            self.add_head(&item.attrs, &item.sig, has_code);
        }
        self.add(associated(match item {
            syn::TraitItem::Fn(item) => ("fn", &item.sig.ident, item.default.is_some()),
            syn::TraitItem::Const(item) => ("const", &item.ident, item.default.is_some()),
            syn::TraitItem::Type(item) => ("type", &item.ident, item.default.is_some()),
            item => panic!("an item more: {}", item.to_token_stream()),
        }));
        visit::visit_trait_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'a syn::ImplItem) {
        if let syn::ImplItem::Fn(item) = item {
            // ploke takes from this that a type with such a macro has no `Drop` from it.
            assert_ne!(item.sig.ident, "drop", "a known macro makes this");
            let vis = item.vis.to_token_stream();
            let rest = format!("{} {vis}", item.defaultness.to_token_stream());
            self.add_head(&item.attrs, &item.sig, &rest);
        }
        self.add(associated(match item {
            syn::ImplItem::Fn(item) => ("fn", &item.sig.ident, true),
            syn::ImplItem::Const(item) => ("const", &item.ident, true),
            syn::ImplItem::Type(item) => ("type", &item.ident, true),
            item => panic!("an item more: {}", item.to_token_stream()),
        }));
        visit::visit_impl_item(self, item);
    }

    /// Of `std`, which rustc prints as they are
    fn visit_macro(&mut self, call: &'a syn::Macro) {
        assert!(!has_impl(call.tokens.clone()), "{}", call.to_token_stream());
    }
}

/// `has_value`: an impl can leave out the item of the trait.
fn associated((kind, name, has_value): (&str, &syn::Ident, bool)) -> String {
    format!("item {kind} {name} {has_value}")
}

fn is_marker(attribute: &syn::Attribute) -> bool {
    attribute.path().is_ident("rustc_test_marker")
}

fn modules(text: &str) -> BTreeMap<String, Found> {
    let file = syn::parse_file(text).expect("a file");
    let modules = file.items.iter().filter_map(|item| match item {
        syn::Item::Mod(module) => Some((module.ident.to_string(), Found::of(module))),
        _ => None,
    });
    modules.collect()
}

/// `ValueEnum` is used in the module `value_enum`.
fn module_of(name: &str) -> String {
    let mut module = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !module.is_empty() {
            module.push('_');
        }
        module.extend(letter.to_lowercase());
    }
    module
}

#[test]
fn a_known_macro_makes_what_its_line_says() {
    let written = modules(&read("tests/rustc/known.rs"));
    let saved = read("tests/rustc/known.txt");
    let (_, saved) = saved.split_once("#![feature").expect("the text of rustc");
    let made = modules(&format!("#![feature{saved}"));
    let lines = KnownMacro::ALL.iter().map(|known| module_of(known.name));
    assert_eq!(
        lines.collect::<BTreeSet<_>>(),
        written.keys().cloned().collect()
    );
    for known in KnownMacro::ALL {
        let module = module_of(known.name);
        let (written, made) = (&written[&module], &made[&module]);
        let mut more = made.impls.clone();
        for own in &written.impls {
            let at = more.iter().position(|other| other == own);
            more.remove(at.unwrap_or_else(|| panic!("{module}: {own:?} is gone")));
        }
        let mut traits = BTreeSet::new();
        for (header, of_trait, ty) in &more {
            // Of `derive(Clone)`, which a value of clap needs
            if header == "impl :: core :: clone :: Clone for Plain" && module == "value_enum" {
                continue;
            }
            let is_own = ["struct", "enum"]
                .iter()
                .any(|kind| written.items.contains(&format!("{kind} {ty}")));
            assert!(is_own, "{module}: {header}");
            let of_trait = of_trait.as_deref();
            traits.insert(of_trait.unwrap_or_else(|| panic!("{module}: {header}")));
        }
        assert_eq!(traits, known.traits.iter().copied().collect(), "{module}");

        // The methods of the impls that are new
        let new: BTreeSet<_> = more.iter().map(|(header, ..)| header).collect();
        let items = made.items.iter().filter(|item| {
            let home = item.split("::item ").next().expect("a part");
            !new.contains(&home.to_string())
        });
        assert_eq!(
            items.collect::<BTreeSet<_>>(),
            written.items.iter().collect(),
            "{module}"
        );
    }
}

/// `keeps_signature` is about all that stands before the code.
#[test]
fn a_known_attribute_keeps_what_its_line_says() {
    let read = |path, start: &str| {
        let text = read(path);
        let (_, text) = text.split_once(start).expect("the start");
        modules(&format!("{start}{text}"))
    };
    let written = read("tests/rustc/known.rs", "#![allow(dead_code)]");
    let made = read("tests/rustc/known.txt", "#![feature");
    for known in KnownMacro::ALL {
        let module = module_of(known.name);
        let (written, made) = (&written[&module].heads, &made[&module].heads);
        let own = written.iter().map(|(name, head)| {
            let is_own = |line: &str| {
                line.starts_with("# [") && line.contains(&format!(":: {}", known.name))
            };
            let lines: Vec<_> = head.lines().filter(|line| !is_own(line)).collect();
            (name.clone(), lines.join("\n"))
        });
        let own: BTreeMap<_, _> = own.collect();
        if known.keeps_signature {
            assert!(own.len() > 1, "{module}");
            assert_eq!(&own, made, "{module}");
        } else if matches!(known.name, "async_trait" | "main" | "test") {
            assert_ne!(&own, made, "{module}");
        } else {
            assert!(known.package.starts_with("clap_derive "), "{module}");
        }
    }
}

/// If this fails after an update: look at the new source of the macro, and run `rustc/make.sh` with the new version. Without a
/// line for the version, all that the macro could change in a package is open.
#[test]
fn the_lines_are_for_the_versions_of_this_workspace() {
    let saved = read("tests/rustc/known_versions.txt");
    let saved: BTreeSet<_> = saved.lines().collect();
    let known: BTreeSet<_> = KnownMacro::ALL.iter().map(|known| known.package).collect();
    assert_eq!(known, saved);
    let lock = read("../../../Cargo.lock");
    for package in known {
        let (name, version) = package.split_once(' ').expect("a version");
        let own = format!("name = \"{name}\"\nversion = \"{version}\"\n");
        assert!(lock.contains(&own), "{package}");
    }
}

#[test]
fn only_the_version_that_was_compared_has_a_line() {
    let find = |package, name| KnownMacro::find(package, name).is_some();
    assert!(find("clap_derive 4.5.49", "Parser"));
    for (package, name) in [
        ("clap_derive 4.5.50", "Parser"),
        ("clap_derive 4.5.4", "Parser"),
        ("clap_derive", "Parser"),
        ("clap_derive 4.5.49", "test"),
        ("other 4.5.49", "Parser"),
    ] {
        assert!(!find(package, name), "{package} {name}");
    }
}

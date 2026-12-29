//! Compares the impls that built-in derives make with those of rustc, for a whole package:
//!
//! ```bash
//! cargo run --release -p ploke-mbe --example derives -- <package>.kept.rs <package>.rustc.rs
//! ```
//!
//! Both files are the package as `-Zunpretty=expanded` shows it, after macros and `cfg`. For the first one,
//! `examples/derives.sh` renames each `derive` to `ploke::derive`, which rustc leaves alone. So the first file has the
//! derives, and the second one the impls.
//!
//! It prints each impl that only one side has, without the bodies of methods, and then the totals.

use std::collections::BTreeMap;
use std::error::Error;
use std::time::Instant;

use ploke_mbe::{
    BuiltinDerive, CrateName, DeriveItem, DeriveOutcome, DerivePath, DerivedImpl, Piece,
    parse_tokens, part_tokens,
};
use quote::ToTokens;
use syn::visit::{Visit, visit_item_mod};

/// Calls `found` with the module and each item, also those in functions.
struct Items<F> {
    module: String,
    found: F,
}

impl<'ast, F: FnMut(&str, &'ast syn::Item)> Visit<'ast> for Items<F> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        (self.found)(&self.module, item);
        syn::visit::visit_item(self, item);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let outside = self.module.len();
        self.module.push_str(&format!("::{}", module.ident));
        visit_item_mod(self, module);
        self.module.truncate(outside);
    }
}

fn visit<'ast>(file: &'ast syn::File, found: impl FnMut(&str, &'ast syn::Item)) {
    let module = "crate".to_owned();
    Items { module, found }.visit_file(file);
}

const INTERNAL: [&str; 2] = ["StructuralPartialEq", "TrivialClone"];

/// Whether a built-in derive has made the impl. Derives of packages also write `#[automatically_derived]`, but not the
/// path of these traits with `::core`.
fn is_built_in(item: &syn::ItemImpl) -> bool {
    let is_derived = |it: &syn::Attribute| it.path().is_ident("automatically_derived");
    let Some((_, path, _)) = &item.trait_ else {
        return false;
    };
    let names: Vec<_> = path
        .segments
        .iter()
        .map(|it| it.ident.to_string())
        .collect();
    let last = names.last().map_or("", String::as_str);
    item.attrs.iter().any(is_derived)
        && path.leading_colon.is_some()
        && names[0] == "core"
        && (BuiltinDerive::from_name(last).is_some() || INTERNAL.contains(&last))
}

/// The text without the bodies of methods, and how many items it has: the impl and its methods.
fn text(mut item: syn::ItemImpl) -> (String, usize) {
    for part in &mut item.items {
        if let syn::ImplItem::Fn(method) = part {
            method.block.stmts.clear();
        }
    }
    let text = item.to_token_stream().to_string();
    (text.replace(":: core ::", "core ::"), 1 + item.items.len())
}

/// How many more of an impl this crate makes than rustc.
type Balance = BTreeMap<String, isize>;

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [kept, expanded] = &args[..] else {
        return Err("give two files".to_owned());
    };
    let read =
        |path: &String| std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let mut balance = Balance::new();
    let mut saved = 0;
    let file = syn::parse_file(&read(expanded)?).map_err(|error| error.to_string())?;
    visit(&file, |module, item| {
        if let syn::Item::Impl(item) = item
            && is_built_in(item)
        {
            *balance
                .entry(format!("{module}: {}", text(item.clone()).0))
                .or_default() -= 1;
            saved += 1;
        }
    });

    let kept = read(kept)?.replace("ploke::derive", "derive");
    let piece = Piece::lex_file(&kept).map_err(|error| error.to_string())?;
    let types = parse_tokens(piece.tokens(), |input| {
        let mut types = Vec::new();
        visit(&input.parse()?, |module, item| {
            if matches!(
                item,
                syn::Item::Struct(_) | syn::Item::Enum(_) | syn::Item::Union(_)
            ) {
                types.push((module.to_owned(), part_tokens(item, piece.tokens())));
            }
        });
        Ok(types)
    });
    let core = CrateName::foreign("core").expect("an identifier");
    let (mut made, mut other, mut refused) = (Vec::<(String, DerivedImpl)>::new(), 0, 0);
    let start = Instant::now();
    for (module, tokens) in types.map_err(|error| error.to_string())? {
        let tokens = tokens.ok_or("a type without a place")?;
        // rustc has removed what a `cfg` excludes.
        let condition = |text: &str| Err(format!("`{text}` is left"));
        let item = DeriveItem::read(tokens, condition).map_err(|error| error.to_string())?;
        for derived in item.expect("no `cfg`").expand(&core, named_as_in_std) {
            match derived.outcome {
                DeriveOutcome::Made(impls) => {
                    made.extend(impls.into_iter().map(|one| (module.clone(), one)));
                }
                DeriveOutcome::NotBuiltIn => other += 1,
                DeriveOutcome::Refused(error) => {
                    println!("REFUSED {module}: {}: {error}", derived.path);
                    refused += 1;
                }
            }
        }
    }
    let time = start.elapsed();
    let mut items = [0; 2];
    for (module, one) in &made {
        let read = parse_tokens(one.tokens(), |input| Ok(text(input.parse()?)));
        let (text, count) = read.map_err(|error| error.to_string())?;
        items[usize::from(one.is_internal())] += count;
        *balance.entry(format!("{module}: {text}")).or_default() += 1;
    }
    let mut differ = 0;
    for (text, count) in balance.iter().filter(|(_, count)| **count != 0) {
        let side = if *count > 0 {
            "ONLY HERE"
        } else {
            "ONLY RUSTC"
        };
        println!("{side} {text}");
        differ += count.unsigned_abs();
    }
    println!(
        "TOTAL rustc {saved} impls, here {}, differ {differ}, refused {refused}, not built in {other}, \
         items {} and {} internal, {time:?}",
        made.len(),
        items[0],
        items[1],
    );
    Ok(())
}

/// Wrong where a package has a derive of the same name, which the comparison then shows.
fn named_as_in_std(path: &DerivePath) -> Option<BuiltinDerive> {
    let text = path.to_string();
    BuiltinDerive::from_name(text.rsplit("::").next()?)
}

fn main() -> Result<(), Box<dyn Error>> {
    // `syn` calls itself for each level of nesting, and some files nest deeply.
    let thread = std::thread::Builder::new().stack_size(256 * 1024 * 1024);
    let done = thread.spawn(run)?.join();
    Ok(done.map_err(|_| "a file made it panic")??)
}

//! Can the input of a macro be made from the source text alone, without rustc? Reads each file with `syn`, takes the item without the
//! attribute that is being expanded, and looks for the same tokens among the recorded inputs of ploke's own packages.
use crate::{is_own, log};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use std::{collections::{BTreeMap, HashMap, HashSet}, path::Path};
use syn::visit_mut::{self, VisitMut};
include!("../../instrument/src/literal.rs");

fn bare(ts: TokenStream, out: &mut String) {
    for t in ts { match t {
        TokenTree::Group(g) => { let d = match g.delimiter() { Delimiter::Parenthesis => ("(", ")"), Delimiter::Brace => ("{", "}"), Delimiter::Bracket => ("[", "]"), Delimiter::None => ("", "") }; out.push_str(d.0); bare(g.stream(), out); out.push_str(d.1); out.push(' '); }
        TokenTree::Literal(l) => { out.push_str(&literal(&l.to_string())); out.push(' '); }
        t => { out.push_str(&t.to_string()); out.push(' '); }
    } }
}
#[derive(Default)]
struct Items { found: HashSet<String>, cfg: bool }
impl Items {
    fn with(&mut self, attrs: &[syn::Attribute], tokens: &dyn Fn(Vec<syn::Attribute>) -> TokenStream) {
        for (i, a) in attrs.iter().enumerate() {
            let mut rest = attrs.to_vec();
            rest.remove(i);
            let mut both = vec![rest.clone()];
            if a.path().is_ident("derive") { both.push(attrs.iter().filter(|a| !a.path().is_ident("derive")).cloned().collect()); }
            for r in both { let mut s = String::new(); bare(tokens(r), &mut s); self.found.insert(s); }
        }
    }
}
impl VisitMut for Items {
    fn visit_item_mut(&mut self, i: &mut syn::Item) {
        match i {
            syn::Item::Struct(x) => { let y = x.clone(); self.with(&y.attrs, &|a| syn::ItemStruct { attrs: a, ..y.clone() }.into_token_stream()) }
            syn::Item::Enum(x) => { let y = x.clone(); self.with(&y.attrs, &|a| syn::ItemEnum { attrs: a, ..y.clone() }.into_token_stream()) }
            syn::Item::Fn(x) => { let y = x.clone(); self.with(&y.attrs, &|a| syn::ItemFn { attrs: a, ..y.clone() }.into_token_stream()) }
            syn::Item::Trait(x) => { let y = x.clone(); self.with(&y.attrs, &|a| syn::ItemTrait { attrs: a, ..y.clone() }.into_token_stream()) }
            syn::Item::Impl(x) => { let y = x.clone(); self.with(&y.attrs, &|a| syn::ItemImpl { attrs: a, ..y.clone() }.into_token_stream()) }
            _ => {}
        }
        visit_mut::visit_item_mut(self, i);
    }
    fn visit_impl_item_fn_mut(&mut self, x: &mut syn::ImplItemFn) { let y = x.clone(); self.with(&y.attrs, &|a| syn::ImplItemFn { attrs: a, ..y.clone() }.into_token_stream()); visit_mut::visit_impl_item_fn_mut(self, x); }
}
pub fn run(dir: &Path, repo: &Path) {
    let mut s = Items::default();
    for part in ["crates", "xtask", "proc_macros"] { for e in walkdir::WalkDir::new(repo.join(part)).into_iter().filter_map(Result::ok).filter(|e| e.path().extension().is_some_and(|x| x == "rs")) {
        if let Ok(mut f) = syn::parse_file(&std::fs::read_to_string(e.path()).unwrap()) { s.visit_file_mut(&mut f); }
    } }
    let _ = s.cfg;
    let mut seen: BTreeMap<String, HashMap<String, bool>> = BTreeMap::new();
    let mut missing: BTreeMap<String, Vec<String>> = BTreeMap::new();
    log::each(dir, |c| {
        if !is_own(&c.caller) { return }
        let mut t = String::new();
        for x in c.args.last().unwrap() { match x.kind {
            '<' | '>' => {}
            '(' | '{' | '[' => t.push(x.kind),
            ')' | '}' | ']' => { t.push(x.kind); t.push(' ') }
            'l' => { t.push_str(&literal(&crate::tables::unescape(&x.text))); t.push(' ') }
            'p' => { t.push_str(x.text.trim_end_matches(|c| c == '+' && x.text.len() > 1)); t.push(' ') }
            _ => { t.push_str(&x.text); t.push(' ') }
        } }
        let name = format!("{} {}", c.pkg, c.name);
        let hit = s.found.contains(&t);
        if seen.entry(name.clone()).or_default().insert(t.clone(), hit).is_none() && !hit { missing.entry(name).or_default().push(format!("{}: {}", c.caller, t.chars().take(170).collect::<String>())); }
    });
    println!("macro | different inputs | made from the source text alone | not");
    for (k, v) in &seen { let hit = v.values().filter(|h| **h).count(); println!("{k} | {} | {hit} | {}", v.len(), v.len() - hit); }
    for (k, v) in missing { println!("## {k}"); for x in v.iter().take(6) { println!("  {x}"); } }
}

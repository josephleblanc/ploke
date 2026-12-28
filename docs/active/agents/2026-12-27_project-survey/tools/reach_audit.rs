//! Scratch audit: compares what ploke keeps with the files rustc compiled, and says why local imports fail.
use proc_macro2::{TokenStream, TokenTree};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use syn_parser::GraphAccess;
use syn_parser::parser::nodes::AnyNodeId;
use syn_parser::parser::visitor::{ActiveCfg, parse_cfg_expr_from_inner_tokens};

#[derive(Default)]
struct Seen {
    mac_mods: HashSet<String>, mac_names: HashSet<String>, ext_names: HashSet<String>, cfg_names: HashSet<String>, plain: HashSet<String>,
    cfg_mods: HashSet<String>, vis_mods: HashSet<String>,
    defs: HashMap<(PathBuf, String, String, char), BTreeSet<String>>, atoms: BTreeMap<String, usize>, atom_set: BTreeSet<String>,
    c: BTreeMap<&'static str, usize>,
}
fn toks(t: TokenStream, s: &mut Seen) {
    let mut prev = String::new();
    for x in t {
        match x {
            TokenTree::Ident(i) => { let i = i.to_string();
                if prev == "mod" { s.mac_mods.insert(i.clone()); }
                if ["mod", "struct", "enum", "trait", "fn", "type", "const", "static", "union"].contains(&prev.as_str()) { s.mac_names.insert(i.clone()); }
                prev = i; }
            TokenTree::Group(g) => { toks(g.stream(), s); prev.clear() }
            _ => prev.clear(),
        }
    }
}
fn idents(t: TokenStream, out: &mut HashSet<String>) { for x in t { match x { TokenTree::Ident(i) => { out.insert(i.to_string()); } TokenTree::Group(g) => idents(g.stream(), out), _ => {} } } }
fn atoms(m: &syn::Meta, s: &mut Seen) {
    if let syn::Meta::List(l) = m { if let Ok(v) = l.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated) { for x in &v { atoms(x, s) } } return }
    let k = m.path().get_ident().map(|i| i.to_string()).unwrap_or_default();
    let class = if k == "feature" { "feature" } else if k.starts_with("target_") || k == "unix" || k == "windows" { "target" } else if ["test", "doc", "docsrs", "doctest"].contains(&k.as_str()) { "test/doc" } else if ["debug_assertions", "panic", "miri", "proc_macro", "overflow_checks"].contains(&k.as_str()) { "compiler" } else { "custom" };
    *s.atoms.entry(class.into()).or_default() += 1; s.atom_set.insert(quote::quote!(#m).to_string());
}
fn use_names(t: &syn::UseTree, out: &mut Vec<String>) { match t { syn::UseTree::Path(p) => use_names(&p.tree, out), syn::UseTree::Name(n) => out.push(n.ident.to_string()), syn::UseTree::Rename(n) => out.push(n.rename.to_string()), syn::UseTree::Group(g) => for x in &g.items { use_names(x, out) }, _ => {} } }
fn walk(items: &[syn::Item], file: &Path, path: &str, dropped: bool, a: &ActiveCfg, s: &mut Seen) {
    use syn::Item::*;
    for i in items {
        let (names, ns, attrs): (Vec<String>, char, &[syn::Attribute]) = match i {
            Const(x) => (vec![x.ident.to_string()], 'v', &x.attrs), Static(x) => (vec![x.ident.to_string()], 'v', &x.attrs), Fn(x) => (vec![x.sig.ident.to_string()], 'v', &x.attrs),
            Enum(x) => (vec![x.ident.to_string()], 't', &x.attrs), Struct(x) => (vec![x.ident.to_string()], 't', &x.attrs), Union(x) => (vec![x.ident.to_string()], 't', &x.attrs),
            Trait(x) => (vec![x.ident.to_string()], 't', &x.attrs), Type(x) => (vec![x.ident.to_string()], 't', &x.attrs), Mod(x) => (vec![x.ident.to_string()], 't', &x.attrs),
            Use(x) => { let mut v = vec![]; use_names(&x.tree, &mut v); v.retain(|n| n != "_" && n != "self"); (v, 'u', &x.attrs) }
            Impl(x) => (vec![], 'i', &x.attrs), ForeignMod(x) => (vec![], 'f', &x.attrs), Macro(x) => (vec![], 'm', &x.attrs), _ => (vec![], '-', &[]),
        };
        let cfgs: Vec<_> = attrs.iter().filter(|x| x.path().is_ident("cfg")).filter_map(|x| x.meta.require_list().ok()).collect();
        *s.c.entry("items").or_default() += 1;
        if !cfgs.is_empty() { *s.c.entry("cfg_items").or_default() += 1; }
        for l in &cfgs { if let Ok(m) = l.parse_args::<syn::Meta>() { atoms(&m, s) } }
        let test = cfgs.iter().any(|l| l.tokens.to_string() == "test");
        let keep = test || cfgs.iter().all(|l| parse_cfg_expr_from_inner_tokens(&l.tokens.to_string()).is_some_and(|e| a.eval(&e)));
        let gone = dropped || !keep;
        let key = cfgs.iter().map(|l| l.tokens.to_string()).collect::<Vec<_>>().join(" && ");
        for n in &names { s.defs.entry((file.into(), path.into(), n.clone(), if ns == 'u' { 't' } else { ns })).or_default().insert(key.clone()); if ns != 'u' { if gone { s.cfg_names.insert(n.clone()); } else { s.plain.insert(n.clone()); } } }
        match i {
            Mod(x) => { let n = x.ident.to_string(); s.vis_mods.insert(n.clone()); if gone { s.cfg_mods.insert(n.clone()); } if let Some((_, c)) = &x.content { walk(c, file, &format!("{path}::{n}"), gone, a, s) } }
            Macro(x) => { *s.c.entry(if x.ident.is_some() { "macro_def" } else { "macro_call" }).or_default() += 1; if x.ident.is_none() { toks(x.mac.tokens.clone(), s) } else { toks(x.mac.tokens.clone(), s) } }
            ForeignMod(x) => for y in &x.items { *s.c.entry("extern_items").or_default() += 1; match y { syn::ForeignItem::Fn(f) => { s.ext_names.insert(f.sig.ident.to_string()); } syn::ForeignItem::Static(f) => { s.ext_names.insert(f.ident.to_string()); } syn::ForeignItem::Type(f) => { s.ext_names.insert(f.ident.to_string()); } _ => {} } },
            _ => {}
        }
    }
}
fn rs(d: &Path, out: &mut Vec<PathBuf>) { for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); if p.is_dir() { rs(&p, out) } else if p.extension().is_some_and(|x| x == "rs") { out.push(p) } } }
fn count(items: &[syn::Item], c: &mut BTreeMap<&'static str, usize>) { use syn::Item::*; for i in items { let k = match i { Fn(_) => "fn", Struct(_) | Enum(_) | Union(_) | Type(_) => "types", Trait(_) => "trait", Impl(_) => "impl", Const(_) => "const", Static(_) => "static", Use(_) => "use", Mod(m) => { if let Some((_, x)) = &m.content { count(x, c) } "mod" } ForeignMod(x) => { *c.entry("extern_items").or_default() += x.items.len(); continue } _ => continue }; *c.entry(k).or_default() += 1; } }
fn main() {
    let p = PathBuf::from(std::env::args().nth(1).unwrap());
    if p.extension().is_some_and(|x| x == "rs") { let f = syn::parse_file(&std::fs::read_to_string(&p).unwrap()).unwrap(); let mut c = BTreeMap::new(); count(&f.items, &mut c); println!("{}", json!(c)); return }
    let name = p.file_name().unwrap().to_string_lossy().to_string();
    let rustc: BTreeSet<PathBuf> = std::fs::read_to_string(std::env::args().nth(2).unwrap()).unwrap().lines().map(PathBuf::from).filter(|f| f.starts_with(p.join("src"))).collect();
    let mut out = match syn_parser::try_run_phases_and_merge(&p) { Ok(o) => o, Err(_) => { println!("{}", json!({"name": name, "error": "parse"})); return } };
    let g = out.extract_merged_graph().unwrap(); let tree = out.extract_module_trees().remove(0); let ctx = g.crate_context.clone().unwrap();
    let a = ActiveCfg::from_crate_context(&ctx);
    let mut s = Seen::default(); let mut files = vec![]; rs(&p.join("src"), &mut files);
    for f in &files { if let Ok(t) = std::fs::read_to_string(f) { if let Ok(x) = syn::parse_file(&t) { walk(&x.items, f, "", false, &a, &mut s) } } }
    let kept: BTreeSet<PathBuf> = g.modules().iter().filter_map(|m| m.file_path().map(|f| f.to_path_buf())).collect();
    let mut why: BTreeMap<&str, usize> = BTreeMap::new(); let mut ex = vec![]; let miss: Vec<_> = rustc.iter().filter(|f| !kept.contains(*f)).collect();
    let stem = |f: &Path| { let n = f.file_stem().unwrap().to_string_lossy().to_string(); if n == "mod" { f.parent().unwrap().file_name().unwrap().to_string_lossy().to_string() } else { n } };
    let cause = |f: &Path| -> Option<&'static str> { let n = stem(f); if s.vis_mods.contains(&n) { if s.cfg_mods.contains(&n) { Some("cfg") } else { None } } else if s.mac_mods.contains(&n) { Some("macro") } else { Some("other") } };
    for f in &miss { // own cause, else the cause of the nearest missing ancestor module
        let mut k = cause(f); let mut d = f.parent();
        while k.is_none() { let Some(x) = d else { break }; if x == p.join("src") { break } let m = [x.join("mod.rs"), x.with_extension("rs")]; if let Some(m) = m.iter().find(|m| miss.contains(m) && **m != **f) { k = cause(m) } d = x.parent(); }
        let k = k.unwrap_or("unclear"); *why.entry(k).or_default() += 1; if ex.len() < 4 { ex.push(format!("{k}:{}", f.strip_prefix(&p).unwrap().display())) } }
    let mut imp: BTreeMap<&str, usize> = BTreeMap::new(); let mut iex: BTreeMap<&str, String> = BTreeMap::new(); let mut local = 0;
    for r in tree.tree_relations() { if let syn_parser::parser::relations::SyntacticRelation::ImportedBy { source, target } = r.rel() {
        let Some(n) = g.use_statements().iter().find(|n| n.id == *target) else { continue }; let q = n.source_path(); let q: Vec<_> = q.iter().filter(|x| !x.is_empty()).cloned().collect();
        if !q.first().is_some_and(|x| ["crate", "self", "super"].contains(&x.as_str())) { continue } local += 1;
        if !matches!(AnyNodeId::from(*source), AnyNodeId::Unresolved(_)) { continue }
        let hit = |set: &HashSet<String>| q.iter().skip(1).any(|x| set.contains(x)); let last = q.last().unwrap();
        let k = if s.ext_names.contains(last) && !s.plain.contains(last) { "extern" } else if hit(&s.mac_names) && !s.plain.contains(last) { "macro" } else if hit(&s.cfg_names) { "cfg" } else if miss.iter().any(|f| q.contains(&stem(f))) { "missing_file" } else { "other" };
        *imp.entry(k).or_default() += 1; iex.entry(k).or_insert_with(|| q.join("::")); } }
    let twins: Vec<_> = s.defs.iter().filter(|(_, v)| v.len() > 1).collect();
    println!("{}", json!({"name": name, "rustc": rustc.len(), "kept_of_rustc": rustc.len() - miss.len(), "extra": kept.iter().filter(|f| !rustc.contains(*f)).count(), "why": why, "ex": ex, "local_imports": local, "fail": imp, "fail_ex": iex,
        "names": s.defs.len(), "twins": twins.len(), "twin_ex": twins.iter().take(2).map(|(k, v)| format!("{}: {:?}", k.2, v)).collect::<Vec<_>>(), "atoms": s.atoms, "distinct_atoms": s.atom_set.len(), "c": s.c,
        "graph": {"fn": g.functions().len(), "types": g.defined_types().len(), "impl": g.impls().len(), "trait": g.traits().len(), "mod": g.modules().len(), "const": g.consts().len(), "static": g.statics().len(), "use": g.use_statements().len()}}));
}

//! Scratch audit: what `syn` sees in a crate vs what reaches the merged graph.
//! Not part of the build. To run: copy to crates/ingest/syn_parser/examples/, then
//! `cargo run -p syn_parser --features typed_type_graph --example ploke_audit -- <crate dir>`.
//! Set UNION=1 to use union mode.
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use serde_json::json;
use syn_parser::parser::type_nodes::TypeNode;
use syn_parser::parser::visitor::{ActiveCfg, parse_cfg_expr_from_inner_tokens};
use syn_parser::parser::nodes::{AnyNodeId, GraphNode};
use syn_parser::GraphAccess;

type T3 = Option<bool>;
fn eval(m: &syn::Meta, feats: Option<&HashSet<String>>) -> T3 {
    let key = m.path().get_ident().map(|i| i.to_string()).unwrap_or_default();
    match m {
        syn::Meta::Path(_) => match key.as_str() {
            "unix" => Some(true),
            "windows" | "test" | "doc" | "doctest" | "miri" => Some(false),
            _ => None,
        },
        syn::Meta::NameValue(nv) => {
            let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = &nv.value else { return None };
            let v = s.value();
            match key.as_str() {
                "target_os" => Some(v == "linux"),
                "target_arch" => Some(v == "x86_64"),
                "target_family" => Some(v == "unix"),
                "target_env" => Some(v == "gnu"),
                "target_pointer_width" => Some(v == "64"),
                "target_endian" => Some(v == "little"),
                "target_vendor" => Some(v == "unknown"),
                "target_has_atomic" => Some(["8", "16", "32", "64", "ptr"].contains(&v.as_str())),
                "target_feature" => Some(["sse", "sse2", "fxsr"].contains(&v.as_str())),
                "feature" => feats.map(|f| f.contains(&v)),
                _ => None,
            }
        }
        syn::Meta::List(l) => {
            let a: Vec<T3> = l
                .parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                .ok()?
                .iter()
                .map(|m| eval(m, feats))
                .collect();
            match key.as_str() {
                "all" => if a.contains(&Some(false)) { Some(false) } else if a.contains(&None) { None } else { Some(true) },
                "any" => if a.contains(&Some(true)) { Some(true) } else if a.contains(&None) { None } else { Some(false) },
                "not" => a.first().copied().flatten().map(|b| !b),
                _ => None,
            }
        }
    }
}
fn all3(v: Vec<T3>) -> T3 {
    if v.contains(&Some(false)) { Some(false) } else if v.contains(&None) { None } else { Some(true) }
}
#[derive(Default)]
struct Tally { c: BTreeMap<String, usize>, ex: Vec<String> }
impl Tally {
    fn add(&mut self, k: &str) { *self.c.entry(k.into()).or_default() += 1; }
}
fn cfg_check(attrs: &[syn::Attribute], active: &ActiveCfg, feats: &HashSet<String>, what: &str, t: &mut Tally) {
    let cfgs: Vec<_> = attrs.iter().filter(|a| a.path().is_ident("cfg")).filter_map(|a| a.meta.require_list().ok()).collect();
    if cfgs.is_empty() { return; }
    t.add("cfg_items");
    let metas: Vec<syn::Meta> = cfgs.iter().filter_map(|l| l.parse_args().ok()).collect();
    if metas.len() != cfgs.len() { t.add("cfg_unparsed"); return; }
    let is_test = metas.iter().any(|m| matches!(m, syn::Meta::Path(p) if p.is_ident("test")));
    let kept = is_test || cfgs.iter().all(|l| parse_cfg_expr_from_inner_tokens(&l.tokens.to_string()).is_some_and(|e| active.eval(&e)));
    let sure = all3(metas.iter().map(|m| eval(m, None)).collect());
    let dflt = all3(metas.iter().map(|m| eval(m, Some(feats))).collect());
    if !kept { t.add("cfg_dropped"); }
    match (kept, sure) {
        (false, Some(true)) => { t.add("wrong_drop_sure"); if t.ex.len() < 3 { t.ex.push(format!("{what} {}", cfgs[0].tokens)); } }
        (true, Some(false)) if !is_test => t.add("wrong_keep_sure"),
        _ => {}
    }
    match (kept, dflt) {
        (false, Some(true)) => t.add("wrong_drop_default"),
        (true, Some(false)) if !is_test => t.add("wrong_keep_default"),
        (_, None) => t.add("cfg_custom_or_unknown"),
        _ => {}
    }
}
fn walk(items: &[syn::Item], a: &ActiveCfg, f: &HashSet<String>, t: &mut Tally) {
    use syn::Item::*;
    for i in items {
        let (k, attrs): (&str, &[syn::Attribute]) = match i {
            Const(x) => ("const", &x.attrs), Enum(x) => ("enum", &x.attrs), ExternCrate(x) => ("extern_crate", &x.attrs),
            Fn(x) => ("fn", &x.attrs), ForeignMod(x) => ("extern_block", &x.attrs), Impl(x) => ("impl", &x.attrs),
            Macro(x) => (if x.ident.is_some() { "macro_def" } else { "macro_call" }, &x.attrs), Mod(x) => ("mod", &x.attrs),
            Static(x) => ("static", &x.attrs), Struct(x) => ("struct", &x.attrs), Trait(x) => ("trait", &x.attrs),
            TraitAlias(x) => ("trait_alias", &x.attrs), Type(x) => ("type", &x.attrs), Union(x) => ("union", &x.attrs),
            Use(x) => ("use", &x.attrs), Verbatim(_) => ("verbatim", &[]), _ => ("other", &[]),
        };
        t.add(k);
        cfg_check(attrs, a, f, k, t);
        match i {
            ForeignMod(x) => for y in &x.items { t.add(match y { syn::ForeignItem::Fn(_) => "extern_fn", syn::ForeignItem::Static(_) => "extern_static", syn::ForeignItem::Macro(_) => "extern_macro", syn::ForeignItem::Type(_) => "extern_type", _ => "extern_verbatim" }) },
            Impl(x) => for y in &x.items { match y { syn::ImplItem::Macro(_) => t.add("impl_macro_call"), syn::ImplItem::Verbatim(_) => t.add("impl_verbatim"), _ => {} } },
            Trait(x) => for y in &x.items { match y { syn::TraitItem::Macro(_) => t.add("trait_macro_call"), syn::TraitItem::Verbatim(_) => t.add("trait_verbatim"), _ => {} } },
            Mod(x) => if let Some((_, c)) = &x.content { walk(c, a, f, t) },
            _ => {}
        }
    }
}
fn default_features(p: &Path) -> HashSet<String> {
    let mut on = HashSet::new();
    let Ok(m) = cargo_toml::Manifest::from_path(p.join("Cargo.toml")) else { return on };
    let mut todo = vec!["default".to_string()];
    while let Some(f) = todo.pop() {
        let name = f.split('/').next().unwrap().trim_end_matches('?').to_string();
        if f.starts_with("dep:") || (f.contains("?/")) || !on.insert(name.clone()) { continue; }
        if let Some(v) = m.features.get(&name) { todo.extend(v.iter().cloned()); }
    }
    on
}
fn rs(d: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { rs(&p, out) } else if p.extension().is_some_and(|x| x == "rs") { out.push(p) }
    }
}
fn main() {
    let p = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let name = p.file_name().unwrap().to_string_lossy().to_string();
    let out = if std::env::var("UNION").is_ok() { syn_parser::try_run_phases_union_for_crate(&p) } else { syn_parser::try_run_phases_and_merge(&p) };
    let mut out = match out { Ok(o) => o, Err(e) => { println!("{}", json!({"name": name, "error": format!("{e:?}").chars().take(200).collect::<String>()})); return } };
    let g = out.extract_merged_graph().unwrap();
    let ctx = g.crate_context.clone().unwrap();
    let active = ActiveCfg::from_crate_context(&ctx);
    let feats = default_features(&p);
    let mut t = Tally::default();
    let mut files = vec![]; rs(&p.join("src"), &mut files);
    for f in &files { if let Ok(s) = std::fs::read_to_string(f) { if let Ok(f) = syn::parse_file(&s) { walk(&f.items, &active, &feats, &mut t) } else { t.add("file_unparsed") } } }
    let unknown: Vec<_> = g.type_graph().iter().filter_map(|n| if let TypeNode::Unknown(u) = n { Some(u.type_str.clone()) } else { None }).collect();
    let mac = g.type_graph().iter().filter(|n| matches!(n, TypeNode::Macro(_))).count();
    let mut ids: HashSet<AnyNodeId> = HashSet::new();
    ids.extend(g.functions().iter().map(|n| n.any_id())); ids.extend(g.defined_types().iter().map(|n| n.any_id()));
    ids.extend(g.modules().iter().map(|n| n.any_id())); ids.extend(g.consts().iter().map(|n| n.any_id()));
    ids.extend(g.statics().iter().map(|n| n.any_id())); ids.extend(g.macros().iter().map(|n| n.any_id()));
    ids.extend(g.use_statements().iter().map(|n| n.any_id()));
    for n in g.impls() { ids.insert(n.any_id()); ids.extend(n.methods.iter().map(|m| m.any_id())); }
    for n in g.traits() { ids.insert(n.any_id()); ids.extend(n.methods.iter().map(|m| m.any_id())); }
    let tree = out.extract_module_trees().remove(0);
    let (mut unres, mut linked) = (0usize, 0usize); let mut un: BTreeMap<&str, usize> = BTreeMap::new(); let mut un_ex: Vec<String> = vec![];
    for r in tree.tree_relations() { if let syn_parser::parser::relations::SyntacticRelation::ImportedBy { source, target } = r.rel() { if matches!(AnyNodeId::from(*source), AnyNodeId::Unresolved(_)) { unres += 1; if let Some(n) = g.use_statements().iter().find(|n| n.id == *target) { let p = n.source_path(); let s = p.iter().find(|s| !s.is_empty()).cloned().unwrap_or_default(); let k = if ["crate","self","super"].contains(&s.as_str()) { un_ex.push(p.join("::")); "local" } else if ["std","core","alloc"].contains(&s.as_str()) { "std" } else if g.iter_dependency_names().any(|d| d.replace('-', "_") == s) { "dependency" } else { "other" }; *un.entry(k).or_insert(0usize) += 1; } } else { linked += 1 } } }
    println!("{}", json!({"name": name, "imports_unresolved": unres, "un": un, "un_ex": un_ex.iter().take(3).collect::<Vec<_>>(), "imports_linked": linked, "graph": {"fn": g.functions().len(), "types": g.defined_types().len(), "impl": g.impls().len(), "trait": g.traits().len(),
        "mod": g.modules().len(), "const": g.consts().len(), "static": g.statics().len(), "macro": g.macros().len(), "use": g.use_statements().len(),
        "type_nodes": g.type_graph().len(), "unknown_types": unknown.len(), "macro_types": mac, "unresolved_nodes": g.unresolved_nodes().len(), "relations": g.relations().len()},
        "unknown_ex": unknown.iter().take(3).collect::<Vec<_>>(), "syn": t.c, "cfg_ex": t.ex}));
}

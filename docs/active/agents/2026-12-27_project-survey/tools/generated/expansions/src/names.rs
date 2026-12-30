//! Way 1: which names can a macro write, read from its source alone? Compared with what it did write.
//! Vocabulary = names in the tokens of any macro call or `macro_rules!` body, and words in any string, in the package and all it is linked with.
//! What is in neither the input nor the vocabulary was computed: those need the places where text becomes a name.
use crate::log;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, path::Path};
use syn::visit::Visit;

const DOORS: &[&str] = &["Command", "spawn", "exec", "output", "status", "abort", "exit", "kill", "File", "OpenOptions", "DirBuilder", "write", "copy", "rename", "remove_file", "remove_dir", "remove_dir_all", "create_dir", "create_dir_all", "hard_link", "symlink", "set_permissions", "set_len", "create_new", "open", "TcpStream", "TcpListener", "UdpSocket", "UnixStream", "UnixListener", "connect", "bind", "fs", "process", "net", "thread"];
const RULES: &[&str] = &["unsafe", "asm", "global_asm", "naked_asm", "extern", "no_mangle", "export_name", "link_section", "include", "include_str", "include_bytes", "env", "option_env"];
const MAKERS: &[&str] = &["new", "new_raw", "from_str", "parse", "parse_str", "parse_with", "parse_any"];

#[derive(Default)]
struct Source { quoted: HashSet<String>, words: HashSet<String>, sites: Vec<String>, reads: Vec<String>, file: String }
pub fn plain(s: &str) -> &str { s.strip_prefix("r#").unwrap_or(s) }
pub fn words(s: &str, to: &mut HashSet<String>) {
    for w in s.split(|c: char| !(c.is_alphanumeric() || c == '_')) { if !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()) { to.insert(w.into()); } }
}
impl Source {
    fn tokens(&mut self, ts: TokenStream) {
        for t in ts { match t {
            TokenTree::Group(g) => self.tokens(g.stream()),
            TokenTree::Ident(i) => { self.quoted.insert(plain(&i.to_string()).into()); }
            TokenTree::Literal(l) => words(&l.to_string(), &mut self.words),
            _ => {}
        } }
    }
}
impl<'a> Visit<'a> for Source {
    fn visit_macro(&mut self, m: &'a syn::Macro) {
        let name = m.path.segments.last().unwrap().ident.to_string();
        if name == "format_ident" { self.sites.push(format!("{}: format_ident!({})", self.file, m.tokens)); }
        if name.starts_with("env") || name.starts_with("include") { self.reads.push(format!("{}: {}", self.file, m.to_token_stream())); }
        self.tokens(m.tokens.clone());
    }
    fn visit_lit(&mut self, l: &'a syn::Lit) { words(&l.to_token_stream().to_string(), &mut self.words); }
    fn visit_expr_call(&mut self, c: &'a syn::ExprCall) {
        let f = c.func.to_token_stream().to_string().replace(' ', "");
        let last = f.rsplit("::").next().unwrap();
        let of = f.trim_end_matches(last).trim_end_matches("::");
        if MAKERS.contains(&last) && (of.ends_with("Ident") || of.ends_with("TokenStream") || last == "parse_str" || of.ends_with("Lifetime")) { self.sites.push(format!("{}: {}({})", self.file, f, c.args.to_token_stream())); }
        if ["std::env", "env::var", "std::fs", "fs::", "File::", "Command", "SystemTime", "Instant"].iter().any(|p| f.contains(p)) { self.reads.push(format!("{}: {}", self.file, c.to_token_stream())); }
        syn::visit::visit_expr_call(self, c);
    }
}

pub fn run(dir: &Path, meta: &Path) {
    let m: serde_json::Value = serde_json::from_slice(&std::fs::read(meta).unwrap()).unwrap();
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    let mut place: HashMap<String, (String, String, String)> = HashMap::new(); // id -> name-version, name, folder
    for p in m["packages"].as_array().unwrap() { place.insert(s(&p["id"]), (format!("{}-{}", s(&p["name"]), s(&p["version"])), s(&p["name"]), s(&p["manifest_path"]).trim_end_matches("/Cargo.toml").into())); }
    let mut deps: HashMap<String, Vec<String>> = HashMap::new();
    for n in m["resolve"]["nodes"].as_array().unwrap() {
        deps.insert(s(&n["id"]), n["deps"].as_array().unwrap().iter().filter(|d| d["dep_kinds"].as_array().unwrap().iter().any(|k| k["kind"].is_null())).map(|d| s(&d["pkg"])).collect());
    }
    let mut read: HashMap<String, Source> = HashMap::new();
    // All that was called, by package: made names, computed names.
    #[derive(Default)]
    struct Seen { calls: usize, idents: usize, given: usize, made: BTreeSet<String>, computed: BTreeMap<String, String> }
    let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
    let mut pending: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    log::each(dir, |c| {
        let mut input = HashSet::new();
        for t in c.args.iter().flatten() { if t.kind == 'i' { input.insert(plain(&t.text).to_string()); } else if t.kind == 'l' { words(&t.text.replace("\\n", " ").replace("\\t", " "), &mut input); } }
        let r = seen.entry(c.pkg.clone()).or_default();
        r.calls += 1;
        for t in c.out.iter().filter(|t| t.kind == 'i') {
            r.idents += 1;
            let n = plain(&t.text);
            if input.contains(n) { r.given += 1 } else { r.made.insert(n.into()); pending.entry(c.pkg.clone()).or_default().entry(n.into()).or_insert_with(|| c.caller.clone()); }
        }
    });
    println!("package | calls | names out | from the input | different names made | in its own vocabulary | in that of its libraries | computed | vocabulary own / with libraries | door words made | door words in own vocabulary | in all");
    let mut detail = String::new();
    for (pkg, r) in &mut seen {
        let id = place.iter().find(|(_, p)| &p.0 == pkg || p.2.ends_with(&format!("/{pkg}"))).map(|(i, _)| i.clone()).unwrap_or_else(|| panic!("{pkg}"));
        let mut all = vec![id.clone()];
        let mut i = 0;
        while i < all.len() { for d in deps[&all[i]].clone() { if !all.contains(&d) { all.push(d) } } i += 1 }
        for p in &all {
            if read.contains_key(p) { continue }
            let mut src = Source::default();
            let root = &place[p].2;
            for e in walkdir::WalkDir::new(root).into_iter().filter_entry(|e| e.depth() == 0 || !["tests", "benches", "examples", "target"].contains(&e.file_name().to_str().unwrap())) {
                let e = e.unwrap();
                if e.path().extension().is_none_or(|x| x != "rs") || e.file_name() == "build.rs" { continue }
                let text = std::fs::read_to_string(e.path()).unwrap();
                src.file = e.path().strip_prefix(root).unwrap().display().to_string();
                match syn::parse_file(&text) { Ok(f) => src.visit_file(&f), Err(x) => println!("NOT READ {} {}: {x}", place[p].0, src.file) }
            }
            read.insert(p.clone(), src);
        }
        let own: Vec<&Source> = all.iter().filter(|p| !["syn", "quote", "proc-macro2", "unicode-ident"].contains(&place[*p].1.as_str())).map(|p| &read[p]).collect();
        let every: Vec<&Source> = all.iter().map(|p| &read[p]).collect();
        let has = |set: &[&Source], n: &str| set.iter().any(|s| s.quoted.contains(n) || s.words.contains(n));
        let (mut a, mut b) = (0, 0);
        for n in &r.made { if has(&own, n) { a += 1 } else if has(&every, n) { b += 1 } else { r.computed.insert(n.clone(), pending[pkg][n].clone()); } }
        let size = |set: &[&Source]| set.iter().flat_map(|s| s.quoted.iter().chain(&s.words)).collect::<HashSet<_>>().len();
        let hit = |set: &[&Source]| DOORS.iter().chain(RULES).filter(|d| has(set, d)).copied().collect::<Vec<_>>();
        let made: Vec<&str> = DOORS.iter().chain(RULES).filter(|d| r.made.contains(**d)).copied().collect();
        println!("{pkg} | {} | {} | {} | {} | {a} | {b} | {} | {} / {} | {} | {} | {}", r.calls, r.idents, r.given, r.made.len(), r.computed.len(), size(&own), size(&every), made.join(" "), hit(&own).join(" "), hit(&every).len());
        detail.push_str(&format!("## {pkg}\ncomputed: {:?}\n", r.computed.keys().take(60).collect::<Vec<_>>()));
        for s in &own { for x in &s.sites { detail.push_str(&format!("  site {}\n", x.replace('\n', " "))); } for x in &s.reads { detail.push_str(&format!("  READS {}\n", x.replace('\n', " "))); } }
    }
    println!("{detail}");
}

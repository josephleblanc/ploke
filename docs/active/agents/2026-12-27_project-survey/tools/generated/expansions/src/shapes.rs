//! Way 2, first step: are the paths and methods that a macro writes already visible in one `quote!` template of its source,
//! with holes (`#x`) as "anything"? And which paths does the made code of ploke's own packages name?
use crate::{is_own, log, names::plain};
use proc_macro2::{TokenStream, TokenTree};
use std::{collections::{BTreeMap, BTreeSet}, path::Path};
use syn::visit::Visit;

/// One part of a template path: a name, or a hole that stands for one or more names.
type Part = Option<String>;
#[derive(Default)]
struct Shapes { paths: BTreeSet<Vec<Part>>, methods: BTreeSet<Part>, strings: BTreeSet<String> }
impl Shapes {
    fn read(&mut self, ts: TokenStream) {
        let t: Vec<TokenTree> = ts.into_iter().collect();
        let punct = |i: usize, c: char| matches!(t.get(i), Some(TokenTree::Punct(p)) if p.as_char() == c);
        // One part at `i`, and where it ends.
        let part = |i: usize| -> Option<(Part, usize)> { match t.get(i)? {
            TokenTree::Ident(n) => Some((Some(plain(&n.to_string()).into()), i + 1)),
            TokenTree::Punct(p) if p.as_char() == '#' => match t.get(i + 1)? { TokenTree::Ident(_) => Some((None, i + 2)), _ => None },
            _ => None,
        } };
        let mut i = 0;
        while i < t.len() {
            if let Some((first, mut j)) = part(i) {
                if i > 0 && punct(i - 1, '.') { self.methods.insert(first.clone()); }
                let mut path = vec![first];
                while punct(j, ':') && punct(j + 1, ':') { let Some((p, k)) = part(j + 2) else { break }; path.push(p); j = k; }
                self.paths.insert(path);
                i = j;
            } else { if let TokenTree::Group(g) = &t[i] { self.read(g.stream()); } i += 1; }
        }
    }
}
impl<'a> Visit<'a> for Shapes {
    fn visit_macro(&mut self, m: &'a syn::Macro) { self.read(m.tokens.clone()); }
    fn visit_lit_str(&mut self, s: &'a syn::LitStr) { self.strings.insert(s.value()); }
}
fn fits(shape: &[Part], path: &[String]) -> bool {
    match shape { [] => path.is_empty(), [Some(n), rest @ ..] => path.first() == Some(n) && fits(rest, &path[1..]), [None, rest @ ..] => (1..=path.len()).any(|k| fits(rest, &path[k..])) }
}
pub fn run(dir: &Path, registry: &Path, repo: &Path) {
    #[derive(Default)]
    struct Made { paths: BTreeMap<Vec<String>, usize>, methods: BTreeMap<String, usize>, calls: usize }
    let mut made: BTreeMap<String, Made> = BTreeMap::new();
    log::each(dir, |c| {
        if !is_own(&c.caller) { return }
        let given: BTreeSet<(u32, u32, &str)> = c.args.iter().flatten().map(|t| (t.lo, t.hi, t.text.as_str())).collect();
        let m = made.entry(c.pkg.clone()).or_default();
        m.calls += 1;
        let t = &c.out;
        let is = |i: usize, s: &str| t.get(i).is_some_and(|t| t.kind == 'p' && t.text.trim_end_matches('+') == s);
        let mine = |i: usize| !given.contains(&(t[i].lo, t[i].hi, t[i].text.as_str()));
        let mut i = 0;
        while i < t.len() {
            if t[i].kind != 'i' { i += 1; continue }
            let (mut path, mut j, mut new) = (vec![plain(&t[i].text).to_string()], i + 1, mine(i));
            while is(j, ":") && is(j + 1, ":") && t.get(j + 2).is_some_and(|t| t.kind == 'i') { new |= mine(j + 2); path.push(plain(&t[j + 2].text).into()); j += 3; }
            if new && path.len() > 1 { *m.paths.entry(path).or_default() += 1; }
            else if new && i > 0 && is(i - 1, ".") && t.get(j).is_some_and(|t| t.kind == '(' || t.kind == 'p') { *m.methods.entry(path.remove(0)).or_default() += 1; }
            i = j;
        }
    });
    println!("package | own calls | different paths made | in one template, no hole | with holes | only as a hole | not seen | methods made | in a template | not seen");
    let mut missing = String::new();
    let mut all: BTreeMap<String, usize> = BTreeMap::new();
    for (pkg, m) in &made {
        let mut root = registry.join(pkg);
        if !root.exists() { root = walkdir::WalkDir::new(repo.join("proc_macros")).into_iter().filter_map(Result::ok).find(|e| e.file_name() == pkg.as_str()).unwrap().into_path(); }
        let mut s = Shapes::default();
        for e in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok).filter(|e| e.path().extension().is_some_and(|x| x == "rs")) { if let Ok(f) = syn::parse_file(&std::fs::read_to_string(e.path()).unwrap()) { s.visit_file(&f) } }
        let (mut exact, mut holes, mut any, mut none) = (0, 0, 0, 0);
        for p in m.paths.keys() {
            *all.entry(p.join("::")).or_default() += m.paths[p];
            let shape: Vec<Part> = p.iter().cloned().map(Some).collect();
            if s.paths.contains(&shape) { exact += 1 } else if s.paths.iter().any(|t| t.iter().any(Option::is_some) && t.len() > 1 && fits(t, p)) { holes += 1 } else if s.paths.iter().any(|t| t.iter().all(Option::is_none) && fits(t, p)) { any += 1; missing.push_str(&format!("  {pkg} hole only: {}\n", p.join("::"))) } else { none += 1; missing.push_str(&format!("  {pkg} not seen: {}\n", p.join("::"))) }
        }
        let (mut yes, mut no) = (0, 0);
        for n in m.methods.keys() { *all.entry(format!(".{n}")).or_default() += m.methods[n]; if s.methods.contains(&Some(n.clone())) { yes += 1 } else { no += 1; missing.push_str(&format!("  {pkg} method not seen: .{n}\n")) } }
        println!("{pkg} | {} | {} | {exact} | {holes} | {any} | {none} | {} | {yes} | {no}", m.calls, m.paths.len(), m.methods.len());
    }
    println!("{missing}\nall names of made code, {}:", all.len());
    for (p, n) in all { println!("  {n} {p}"); }
}

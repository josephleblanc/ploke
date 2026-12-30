//! Throwaway probe for design-bodies-independent.md. Run as an example of `syn_parser`:
//! `cargo run --release -p syn_parser --example body_probe -- <workspace> [<registry src>]`
//! 1. Bodies as a flat tree: time beside that of `syn`, bytes, counts.
//! 2. With a registry: how far a deny list spreads if methods are known by name only.
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};

/// What a node of the tree would cost: 16 bytes. `up` gives the tree, `at` the place in the function.
#[allow(dead_code)]
struct Node {
    kind: u8,
    flags: u8,
    len: u16,
    up: u32,
    at: u32,
    data: u32,
}

#[derive(Default)]
struct Body {
    nodes: Vec<Node>,
}

#[derive(Default)]
struct Function {
    name: String,
    /// The type of the impl, the trait, or the module.
    home: String,
    is_method: bool,
    package: usize,
    methods: Vec<String>,
    /// The last two names of a path.
    paths: Vec<(String, String)>,
    has_opaque_macro: bool,
}

#[derive(Default)]
struct File {
    bodies: Vec<Body>,
    names: HashMap<String, u32>,
    counts: BTreeMap<&'static str, usize>,
    macros: BTreeMap<String, usize>,
    functions: Vec<Function>,
    stack: Vec<(Body, u32, usize)>,
    homes: Vec<String>,
    package: usize,
    imports: HashMap<String, String>,
}

impl File {
    fn count(&mut self, what: &'static str) {
        *self.counts.entry(what).or_default() += 1;
    }
    fn name(&mut self, name: &syn::Ident) -> u32 {
        let next = self.names.len() as u32;
        *self.names.entry(name.to_string()).or_insert(next)
    }
    fn node(&mut self, kind: u8, data: u32, at: u32) -> Option<u32> {
        let (body, up, _) = self.stack.last_mut()?;
        let id = body.nodes.len() as u32;
        body.nodes.push(Node { kind, flags: 0, len: 0, up: *up, at, data });
        Some(std::mem::replace(up, id))
    }
    fn leave(&mut self, up: Option<u32>) {
        if let (Some(up), Some(top)) = (up, self.stack.last_mut()) {
            top.1 = up;
        }
    }
    fn function(&mut self, name: String, is_method: bool, visit: impl FnOnce(&mut Self)) {
        let home = self.homes.last().cloned().unwrap_or_default();
        self.functions.push(Function { name, home, is_method, package: self.package, ..Default::default() });
        let at = self.functions.len() - 1;
        if !self.stack.is_empty() {
            self.count("functions inside of bodies");
        }
        self.stack.push((Body::default(), 0, at));
        visit(self);
        let (mut body, _, _) = self.stack.pop().unwrap();
        body.nodes.shrink_to_fit();
        self.bodies.push(body);
        self.count("functions");
    }
    fn at(&mut self) -> Option<&mut Function> {
        let at = self.stack.last()?.2;
        self.functions.get_mut(at)
    }
}

fn start(span: proc_macro2::Span) -> u32 {
    span.byte_range().start as u32
}

impl<'a> Visit<'a> for File {
    fn visit_item_fn(&mut self, item: &'a syn::ItemFn) {
        self.function(item.sig.ident.to_string(), false, |this| visit::visit_block(this, &item.block));
    }
    fn visit_impl_item_fn(&mut self, item: &'a syn::ImplItemFn) {
        self.function(item.sig.ident.to_string(), true, |this| visit::visit_block(this, &item.block));
    }
    fn visit_trait_item_fn(&mut self, item: &'a syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.function(item.sig.ident.to_string(), true, |this| visit::visit_block(this, block));
        }
    }
    fn visit_item_impl(&mut self, item: &'a syn::ItemImpl) {
        let mut ty = &*item.self_ty;
        while let syn::Type::Reference(inner) = ty {
            ty = &inner.elem;
        }
        let name = match ty {
            syn::Type::Path(path) => path.path.segments.last().unwrap().ident.to_string(),
            _ => String::new(),
        };
        if !self.stack.is_empty() {
            self.count("impls inside of bodies");
        }
        self.homes.push(name);
        visit::visit_item_impl(self, item);
        self.homes.pop();
    }
    fn visit_item_trait(&mut self, item: &'a syn::ItemTrait) {
        self.homes.push(item.ident.to_string());
        visit::visit_item_trait(self, item);
        self.homes.pop();
    }
    fn visit_item_mod(&mut self, item: &'a syn::ItemMod) {
        self.homes.push(item.ident.to_string());
        visit::visit_item_mod(self, item);
        self.homes.pop();
    }
    fn visit_item_use(&mut self, item: &'a syn::ItemUse) {
        if !self.stack.is_empty() {
            self.count("`use` inside of bodies");
        }
        fn names(tree: &syn::UseTree, last: &str, found: &mut HashMap<String, String>) {
            match tree {
                syn::UseTree::Path(path) => names(&path.tree, &path.ident.to_string(), found),
                syn::UseTree::Name(name) => {
                    found.insert(name.ident.to_string(), last.to_string());
                }
                syn::UseTree::Rename(name) => {
                    found.insert(name.rename.to_string(), last.to_string());
                }
                syn::UseTree::Group(group) => group.items.iter().for_each(|tree| names(tree, last, found)),
                syn::UseTree::Glob(_) => {}
            }
        }
        names(&item.tree, "", &mut self.imports);
    }
    fn visit_expr(&mut self, expr: &'a syn::Expr) {
        use syn::Expr::*;
        if self.stack.is_empty() {
            return visit::visit_expr(self, expr);
        }
        self.count("expressions");
        let (kind, data, at) = match expr {
            MethodCall(call) => {
                self.count("method calls");
                let name = call.method.to_string();
                self.at().unwrap().methods.push(name);
                (1, self.name(&call.method), start(call.method.span()))
            }
            Call(call) => {
                self.count(if let Path(_) = &*call.func { "calls of a path" } else { "calls of another expression" });
                (2, call.args.len() as u32, start(call.paren_token.span.open()))
            }
            Path(path) => {
                let names = &path.path.segments;
                let last = &names.last().unwrap().ident;
                let before = names.len().checked_sub(2).map(|at| names[at].ident.to_string());
                let is_name = before.is_none();
                let pair = (before.unwrap_or_default(), last.to_string());
                self.at().unwrap().paths.push(pair);
                self.count(if is_name { "single names" } else { "paths" });
                (3, self.name(last), start(last.span()))
            }
            Closure(it) => (4, it.inputs.len() as u32, start(it.or1_token.span)),
            Try(it) => (5, 0, start(it.question_token.span)),
            Await(it) => (6, 0, start(it.await_token.span)),
            ForLoop(it) => (7, 0, start(it.for_token.span)),
            Field(it) => match &it.member {
                syn::Member::Named(name) => (8, self.name(name), start(name.span())),
                syn::Member::Unnamed(index) => (8, index.index, 0),
            },
            Struct(it) => (9, self.name(&it.path.segments.last().unwrap().ident), start(it.brace_token.span.open())),
            Binary(it) => (10, 0, start(syn::spanned::Spanned::span(&it.op))),
            Index(it) => (11, 0, start(it.bracket_token.span.open())),
            Macro(_) => (12, 0, 0),
            Unary(_) => (13, 0, 0),
            _ => (14, 0, 0),
        };
        match kind {
            4 => self.count("closures"),
            5 => self.count("`?`"),
            6 => self.count("`.await`"),
            7 => self.count("`for`"),
            9 => self.count("struct literals"),
            10 => self.count("operators"),
            11 => self.count("`x[i]`"),
            _ => {}
        }
        let up = self.node(kind, data, at);
        visit::visit_expr(self, expr);
        self.leave(up);
    }
    fn visit_pat(&mut self, pat: &'a syn::Pat) {
        if self.stack.is_empty() {
            return visit::visit_pat(self, pat);
        }
        self.count("patterns");
        let data = match pat {
            syn::Pat::Ident(it) => self.name(&it.ident),
            _ => 0,
        };
        let up = self.node(20, data, 0);
        visit::visit_pat(self, pat);
        self.leave(up);
    }
    fn visit_type(&mut self, ty: &'a syn::Type) {
        if self.stack.is_empty() {
            return visit::visit_type(self, ty);
        }
        self.count("types in bodies");
        let data = match ty {
            syn::Type::Path(it) => self.name(&it.path.segments.last().unwrap().ident),
            _ => 0,
        };
        let up = self.node(30, data, 0);
        visit::visit_type(self, ty);
        self.leave(up);
    }
    fn visit_macro(&mut self, call: &'a syn::Macro) {
        if self.stack.is_empty() {
            return;
        }
        self.count("macro calls");
        let name = call.path.segments.last().unwrap().ident.to_string();
        *self.macros.entry(name.clone()).or_default() += 1;
        let up = self.node(12, 0, 0);
        if BUILT_IN.contains(&&name[..]) {
            self.count("macro calls of the language");
        }
        let parser = Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        match call.parse_body_with(parser) {
            Ok(args) => {
                self.count("macro calls whose arguments are expressions");
                args.iter().for_each(|arg| self.visit_expr(arg));
            }
            Err(_) => self.at().unwrap().has_opaque_macro = true,
        }
        self.leave(up);
    }
}

const BUILT_IN: &[&str] = &[
    "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne", "format", "format_args",
    "print", "println", "eprint", "eprintln", "write", "writeln", "panic", "unreachable", "unimplemented", "todo", "vec",
    "matches", "concat", "stringify", "env", "option_env", "include_str", "include_bytes", "include", "line", "file",
    "column", "module_path", "cfg", "compile_error", "dbg", "thread_local", "addr_of", "addr_of_mut", "pin", "try",
];

/// (home, name) of `std` that start a process or write to disk.
const SEEDS: &[(&str, &str)] = &[
    ("Command", "spawn"), ("Command", "status"), ("Command", "output"), ("Command", "exec"),
    ("CommandExt", "exec"), ("fs", "write"), ("fs", "create_dir"), ("fs", "create_dir_all"),
    ("fs", "remove_file"), ("fs", "remove_dir"), ("fs", "remove_dir_all"), ("fs", "rename"),
    ("fs", "copy"), ("fs", "hard_link"), ("fs", "set_permissions"), ("fs", "symlink"),
    ("File", "create"), ("File", "create_new"), ("File", "set_len"), ("OpenOptions", "open"),
];

fn sources(root: &Path) -> Vec<PathBuf> {
    let files = walkdir::WalkDir::new(root).into_iter().filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        entry.depth() == 0 || !(name == "target" || name.starts_with('.') || name.contains("fixture"))
    });
    files
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|end| end == "rs"))
        .map(|entry| entry.into_path())
        .collect()
}

thread_local!(static SPENT: RefCell<(Duration, Duration)> = const { RefCell::new((Duration::ZERO, Duration::ZERO)) });

fn read(path: &Path, package: usize) -> Option<File> {
    let text = std::fs::read_to_string(path).ok()?;
    proc_macro2::extra::invalidate_current_thread_spans();
    let began = Instant::now();
    let tree = syn::parse_file(&text).ok()?;
    let parsed = began.elapsed();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let stem = if stem == "mod" { path.parent()?.file_name()?.to_string_lossy().into_owned() } else { stem };
    let mut file = File { package, homes: vec![stem], ..Default::default() };
    let began = Instant::now();
    file.visit_file(&tree);
    let lowered = began.elapsed();
    SPENT.with_borrow_mut(|spent| {
        spent.0 += parsed;
        spent.1 += lowered;
    });
    Some(file)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = Path::new(&args[0]);
    let paths: Vec<PathBuf> =
        ["crates", "proc_macros", "xtask"].iter().flat_map(|dir| sources(&root.join(dir))).collect();
    let began = Instant::now();
    let files: Vec<File> = paths.par_iter().filter_map(|path| read(path, 0)).collect();
    println!("{} of {} files, {} ms on {} threads", files.len(), paths.len(), began.elapsed().as_millis(), rayon::current_num_threads());
    let spent = rayon::broadcast(|_| SPENT.take());
    let sum = |of: fn(&(Duration, Duration)) -> Duration| spent.iter().map(of).sum::<Duration>().as_millis();
    println!("syn {} ms, bodies {} ms, all threads together", sum(|s| s.0), sum(|s| s.1));
    let nodes: usize = files.iter().flat_map(|file| &file.bodies).map(|body| body.nodes.capacity()).sum();
    let names: usize = files.iter().flat_map(|file| file.names.keys()).map(|name| name.len() + 28).sum();
    println!("nodes {nodes}, {} MB; names per file {} MB", nodes * size_of::<Node>() / 1_000_000, names / 1_000_000);
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut macros: BTreeMap<&str, usize> = BTreeMap::new();
    for file in &files {
        file.counts.iter().for_each(|(what, count)| *counts.entry(what).or_default() += count);
        file.macros.iter().for_each(|(what, count)| *macros.entry(what).or_default() += count);
    }
    counts.iter().for_each(|(what, count)| println!("{count:>9} {what}"));
    let mut macros: Vec<_> = macros.into_iter().filter(|(name, _)| !BUILT_IN.contains(name)).collect();
    macros.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    println!("other macros: {:?}", &macros[..macros.len().min(25)]);
    let mut pairs = 0;
    for function in files.iter().flat_map(|file| &file.functions) {
        let methods: HashSet<_> = function.methods.iter().collect();
        let paths: HashSet<_> = function.paths.iter().filter(|path| !path.0.is_empty()).collect();
        pairs += methods.len() + paths.len();
    }
    println!("{pairs} different pairs of function and name");
    let mut targets = HashSet::new();
    for (path, file) in paths.iter().zip(&files) {
        let folders = path.strip_prefix(root).unwrap().iter();
        let package: PathBuf = folders.take_while(|part| *part != "src" && *part != "tests").collect();
        for function in &file.functions {
            targets.extend(function.methods.iter().map(|name| (package.clone(), String::new(), name.clone())));
            targets.extend(function.paths.iter().map(|path| (package.clone(), path.0.clone(), path.1.clone())));
        }
    }
    println!("{} different pairs of package and name, names of variables among them", targets.len());
    if args.len() >= 2 {
        spread(files, Path::new(&args[1]), &std::fs::read_to_string(root.join("Cargo.lock")).unwrap());
    }
}

fn spread(own: Vec<File>, registry: &Path, lock: &str) {
    let mut packages = Vec::new();
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if let Some(name) = line.strip_prefix("name = ") {
            let version = lines.next().unwrap().trim_start_matches("version = ");
            packages.push(registry.join(format!("{}-{}", name.trim_matches('"'), version.trim_matches('"'))).join("src"));
        }
    }
    packages.retain(|path| path.is_dir());
    println!("{} packages of the lock file are here", packages.len());
    let paths: Vec<(usize, PathBuf)> = packages
        .iter()
        .enumerate()
        .flat_map(|(at, package)| sources(package).into_iter().map(move |path| (at + 1, path)))
        .collect();
    let began = Instant::now();
    let deps: Vec<File> = paths.par_iter().filter_map(|(at, path)| read(path, *at)).collect();
    println!("{} files of them in {} ms", deps.len(), began.elapsed().as_millis());
    let nodes: usize = deps.iter().flat_map(|file| &file.bodies).map(|body| body.nodes.len()).sum();
    println!("{nodes} nodes, {} functions", deps.iter().map(|file| file.functions.len()).sum::<usize>());
    for by_method_name in [false, true] {
        let mut by_pair: HashSet<(String, String)> =
            SEEDS.iter().map(|(home, name)| (home.to_string(), name.to_string())).collect();
        let mut by_name: HashSet<String> =
            SEEDS.iter().filter(|(home, _)| *home != "fs").map(|(_, name)| name.to_string()).collect();
        let mut free: HashSet<(usize, String)> = HashSet::new();
        let hits = |file: &File, function: &Function, by_pair: &HashSet<(String, String)>, by_name: &HashSet<String>, free: &HashSet<(usize, String)>| {
            let is_path = function.paths.iter().any(|(home, name)| {
                if home.is_empty() {
                    let home = file.imports.get(name);
                    return free.contains(&(function.package, name.clone()))
                        || home.is_some_and(|home| by_pair.contains(&(home.clone(), name.clone())));
                }
                let home = if home == "Self" { &function.home } else { home };
                by_pair.contains(&(home.clone(), name.clone()))
            });
            is_path || by_method_name && function.methods.iter().any(|name| by_name.contains(name))
        };
        let mut open: Vec<(&File, &Function)> =
            deps.iter().flat_map(|file| file.functions.iter().map(move |function| (file, function))).collect();
        let all = open.len();
        for round in 1.. {
            let (reach, rest): (Vec<_>, Vec<_>) =
                open.into_par_iter().partition(|(file, function)| hits(file, function, &by_pair, &by_name, &free));
            open = rest;
            if reach.is_empty() {
                let own_hits = own.iter().flat_map(|file| file.functions.iter().map(move |function| (file, function)));
                let total = own_hits.clone().count();
                let hit = own_hits.filter(|(file, function)| hits(file, function, &by_pair, &by_name, &free)).count();
                println!("methods by name: {by_method_name}. After {round} rounds {} of {all} functions of dependencies, {} method names; {hit} of {total} own functions name one", all - open.len(), by_name.len());
                break;
            }
            for (_, function) in reach {
                by_pair.insert((function.home.clone(), function.name.clone()));
                if function.is_method {
                    by_name.insert(function.name.clone());
                } else {
                    free.insert((function.package, function.name.clone()));
                }
            }
            if round <= 2 {
                let own_hits = own.iter().flat_map(|file| file.functions.iter().map(move |function| (file, function)));
                let hit = own_hits.filter(|(file, function)| hits(file, function, &by_pair, &by_name, &free)).count();
                println!("  round {round}: {} functions, {hit} own ones name one", all - open.len());
            }
        }
        if by_method_name {
            // What stays if only the deny list itself counts, without dependencies.
            let names: HashSet<&str> = SEEDS.iter().filter(|(home, _)| *home != "fs").map(|(_, name)| *name).collect();
            let functions = own.iter().flat_map(|file| &file.functions);
            let calls = functions.clone().flat_map(|function| &function.methods).filter(|name| names.contains(&name[..])).count();
            let hit = functions.filter(|function| function.methods.iter().any(|name| names.contains(&name[..]))).count();
            println!("deny list alone: {calls} method calls with such a name, in {hit} functions");
        }
    }
}

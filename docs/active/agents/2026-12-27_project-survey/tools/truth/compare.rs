// truth_compare <root> <x> <y> [package] : compares what `packages` wrote for the versions x and y (folders under root).
// Lines: class, bucket, package, detail. X is only in x, Y only in y, NEW belongs to a node that the other version does not have.
#[path = "model.rs"]
#[allow(dead_code)]
pub mod model;
use model::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;

const NODES: &[&str] = &["function","struct","enum","union","trait","type_alias","impl","macro","const","static","module","import","method","assoc_const","assoc_type","field","variant","generic_type","generic_lifetime","generic_const"];
const TYPE_COLS: &[&str] = &["self_type","trait_type","ty_id","return_type_id","type_id","bounds","default","root_type_id"];

pub struct View<'a> {
    pub side: &'a Side,
    pub ty: Types<'a>,
    pub node: HashMap<&'a str, (&'static str, &'a Table, &'a [V])>,
    pub parent: HashMap<&'a str, &'a str>,
    pub file: HashMap<&'a str, &'a str>,
    pub causes: HashMap<&'a str, &'a str>,
    pub icause: HashMap<&'a str, &'a str>,
}
impl<'a> View<'a> {
    pub fn new(side: &'a Side) -> Self {
        let flavor = side.flavor();
        let mut node = HashMap::new();
        for k in NODES {
            let t = side.table(k);
            let Some(i) = t.col("id") else { continue };
            for r in &t.rows { node.insert(r[i].s(), (*k, t, r.as_slice())); }
        }
        let mut parent = HashMap::new();
        let t = side.table("syntax_edge");
        for r in &t.rows {
            let k = get(t, r, "relation_kind").s();
            if ["ResolvesToDefinition","CustomPath","Sibling","ReExports","ImportedBy","ModuleImports"].contains(&k) { continue }
            parent.insert(get(t, r, "target_id").s(), get(t, r, "source_id").s());
        }
        for k in ["field","variant","generic_type","generic_lifetime","generic_const","method","assoc_const","assoc_type"] {
            let t = side.table(k);
            for r in &t.rows { let o = get(t, r, "owner_id").s(); if !o.is_empty() { parent.insert(get(t, r, "id").s(), o); } }
        }
        let t = side.table("module");
        let _ = t;
        let t = side.table("file_mod");
        let file = t.rows.iter().map(|r| (get(t, r, "owner_id").s(), get(t, r, "file_path").s())).collect();
        let mut causes = HashMap::new();
        for u in side.extra.get("un_type").into_iter().flatten() { causes.insert(u[0].split(':').nth(1).unwrap_or(""), u[1].as_str()); }
        let mut icause = HashMap::new();
        for u in side.extra.get("un_import").into_iter().flatten() { icause.insert(u[0].as_str(), u[1].as_str()); }
        View { side, ty: Types::new(side, flavor), node, parent, file, causes, icause }
    }
    pub fn kind(&self, id: &str) -> &'static str { self.node.get(id).map_or("?", |n| n.0) }
    pub fn describe(&self, id: &str) -> String {
        let Some(&(k, t, r)) = self.node.get(id) else { return format!("?{id}") };
        let name = match k {
            "impl" => { let tr = get(t, r, "trait_type"); let tr = if tr.is_null() { String::new() } else { format!("{} for ", self.ty.show(tr.s())) }; format!("<{tr}{}>", self.ty.show(get(t, r, "self_type").s())) }
            "import" => format!("{{{} as {}{}}}", get(t, r, "source_path").l().iter().map(V::s).collect::<Vec<_>>().join("::"), get(t, r, "name").s(), if get(t, r, "is_glob").b() { " *" } else { "" }),
            "module" => get(t, r, "path").l().iter().map(V::s).collect::<Vec<_>>().join("::"),
            _ => get(t, r, "name").s().to_string(),
        };
        let mut up = String::new();
        let mut at = id;
        let mut file = "";
        for _ in 0..40 {
            if let Some(f) = self.file.get(at) { file = f; break }
            let Some(p) = self.parent.get(at) else { break };
            at = p;
        }
        let mut at = id;
        if k != "module" { for _ in 0..5 {
            let Some(p) = self.parent.get(at) else { break };
            let (pk, pt, pr) = match self.node.get(p) { Some(x) => *x, None => break };
            if pk == "module" { up = format!("{}::{up}", get(pt, pr, "path").l().iter().map(V::s).collect::<Vec<_>>().join("::")); break }
            if pk == "impl" { up = format!("<{}>::{up}", self.ty.show(get(pt, pr, "self_type").s())); } else { up = format!("{}::{up}", get(pt, pr, "name").s()); }
            at = p;
        } }
        let span = get(t, r, "span").l().iter().map(|v| v.i().to_string()).collect::<Vec<_>>().join("-");
        let file = file.split("/registry/src/").nth(1).and_then(|f| f.splitn(3, '/').nth(2)).unwrap_or(file);
        format!("{k} {up}{name} @{file}:{span}")
    }
    /// (owner, role, slot) -> root types
    pub fn uses(&self) -> Vec<(&'a str, &'a str, String, &'a str, String)> {
        let mut slots: HashMap<&str, Vec<String>> = HashMap::new();
        let mut binders: HashMap<&str, String> = HashMap::new();
        for (name, t) in &self.side.t {
            if !name.starts_with("type_use_") { continue }
            for r in &t.rows {
                let s = slots.entry(get(t, r, "type_use_id").s()).or_default();
                if t.col("binder").is_some() { binders.insert(get(t, r, "type_use_id").s(), names(get(t, r, "binder"))); }
                for c in ["param_index","field_index","supertrait_index","generic_param_index","predicate_index"] {
                    if t.col(c).is_some() { s.push(get(t, r, c).i().to_string()); }
                }
            }
        }
        let t = self.side.table("type_use");
        let mut out = Vec::new();
        for r in &t.rows {
            let mut owner = get(t, r, "owner_id").s();
            let role = get(t, r, "role").s();
            if role == "AssociatedTypeBound" && self.kind(owner) == "assoc_type" { owner = self.parent.get(owner).copied().unwrap_or(owner); }
            let mut front = if get(t, r, "polarity").s() == "Maybe" { "?".to_string() } else { String::new() };
            front += &names(get(t, r, "for_lifetimes"));
            if let Some(b) = binders.get(get(t, r, "id").s()) { front += b; }
            out.push((owner, role, slots.get(get(t, r, "id").s()).map_or(String::new(), |s| s.join(".")), get(t, r, "root_type_id").s(), front));
        }
        if !t.rows.iter().any(|r| get(t, r, "role").s() == "ConstParamType") {
            for (table, col, role) in [("generic_const", "type_id", "ConstParamType"), ("generic_type", "default", "GenericParamDefault")] {
                let t = self.side.table(table);
                for r in &t.rows { let id = get(t, r, col).s(); if !id.is_empty() { out.push((get(t, r, "id").s(), role, String::new(), id, String::new())); } }
            }
        }
        out
    }
}
fn names(v: &V) -> String { if v.l().is_empty() { String::new() } else { format!("for<{}>", v.l().iter().map(|x| format!("'{}", x.s().trim_start_matches('\''))).collect::<Vec<_>>().join(",")) } }
fn show(v: &V) -> String { let s = format!("{v:?}"); if s.len() > 160 { s.chars().take(160).collect() } else { s } }

type Key<'a> = (&'a str, &'a str, String, String); // owner, role, slot, path

fn links<'a>(v: &View<'a>) -> (BTreeMap<Key<'a>, BTreeSet<(&'a str, &'a str)>>, HashMap<Key<'a>, (&'a str, String)>, usize, usize) {
    let t = v.side.table("type_relation");
    let mut of: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for r in &t.rows { of.entry(get(t, r, "source_id").s()).or_default().push((get(t, r, "relation_kind").s(), get(t, r, "target_id").s())); }
    let mut found: BTreeMap<Key, BTreeSet<(&str, &str)>> = BTreeMap::new();
    let mut all: HashMap<Key, (&str, String)> = HashMap::new();
    let mut reached = BTreeSet::new();
    for (owner, role, slot, root, _) in v.uses() {
        let mut todo = vec![root];
        let mut seen = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) { continue }
            reached.insert(id);
            let kind = v.ty.kind.get(id).map_or("?", |k| k.0);
            if ["named_type","trait_bound_type","trait_ref_type","macro_type"].contains(&kind) {
                let path = v.ty.path(id);
                // `<T as Tr>::Out` is told apart by its qualifier
                let mut path = path;
                let q: Vec<_> = v.ty.show(id).chars().take_while(|_| true).collect();
                if q.first() == Some(&'<') { path = format!("<..>::{path}"); }
                let key = (owner, role, slot.clone(), path);
                if let Some(l) = of.get(id) { found.entry(key.clone()).or_default().extend(l.iter().copied()); }
                all.entry(key).or_insert((v.causes.get(id).copied().unwrap_or("no cause"), v.ty.show(root)));
            }
            todo.extend(v.ty.children(id));
        }
    }
    let orphans = of.keys().filter(|k| !reached.contains(*k)).count();
    let types_orphan = v.ty.kind.keys().filter(|k| !reached.contains(*k)).count();
    (found, all, orphans, types_orphan)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (root, x, y) = (&a[0], &a[1], &a[2]);
        let only: Option<&String> = a.get(3);
    let mut names: Vec<String> = std::fs::read_dir(format!("{root}/{x}")).unwrap().filter_map(|e| e.unwrap().file_name().into_string().unwrap().strip_suffix(".st").map(String::from)).collect();
    names.sort();
    if let Some(o) = only { names.retain(|n| n == o); }
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::sync_channel::<String>(8);
    std::thread::scope(|s| {
        for _ in 0..4 {
            let (tx, names, next) = (tx.clone(), &names, &next);
            s.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(p) = names.get(i) else { break };
                let mut text = String::new();
                one(root, x, y, p, &mut text);
                tx.send(text).unwrap();
            });
        }
        drop(tx);
        for t in rx { out.write_all(t.as_bytes()).unwrap(); }
    });
}

fn one(root: &str, x: &str, y: &str, p: &str, text: &mut String) {
    use std::fmt::Write as _;
    let sx = load(&format!("{root}/{x}"), p);
    let sy = load(&format!("{root}/{y}"), p);
    let (okx, oky) = (sx.status.starts_with("OK"), sy.status.starts_with("OK"));
    macro_rules! emit { ($c:expr, $b:expr, $($d:tt)*) => { let _ = writeln!(text, "{}\t{}\t{p}\t{}", $c, $b, format!($($d)*).replace(['\n', '\t'], " ")); } }
    if !(okx && oky) { emit!("STATUS", format!("{okx}/{oky}"), "{} ||| {}", sx.status.chars().take(300).collect::<String>(), sy.status.chars().take(300).collect::<String>()); return }
    let (vx, vy) = (View::new(&sx), View::new(&sy));
    // Items
    let mut same = 0;
    for (id, n) in &vx.node { if !vy.node.contains_key(id) { emit!("NODE_ONLY_X", n.0, "{}", vx.describe(id)); } else { same += 1; } }
    for (id, n) in &vy.node { if !vx.node.contains_key(id) { emit!("NODE_ONLY_Y", n.0, "{}", vy.describe(id)); } }
    emit!("N", "nodes_same", "{same}");
    for (id, (k, t, r)) in &vx.node {
        let Some((k2, t2, r2)) = vy.node.get(id) else { continue };
        if k != k2 { emit!("KIND", format!("{k}/{k2}"), "{}", vx.describe(id)); continue }
        for (i, c) in t.cols.iter().enumerate() {
            if TYPE_COLS.contains(&c.as_str()) { continue }
            let Some(j) = t2.col(c) else { continue };
            let (u, w) = (&r[i], &r2[j]);
            if u != w {
                // a list that is only in another order
                let sorted = |v: &V| { let mut l: Vec<_> = v.l().iter().map(|v| format!("{v:?}")).collect(); l.sort(); l };
                let how = if !u.l().is_empty() && sorted(u) == sorted(w) { "order" } else if u.is_null() { "x null" } else if w.is_null() { "y null" } else { "differs" };
                emit!("COL", format!("{k}.{c} {how}"), "{} | x={} | y={}", vx.describe(id), show(u), show(w));
            }
        }
    }
    // Side tables by key
    for (name, keys) in [("param", &["function_id","param_index"][..]), ("attribute", &["owner_id","index"][..]), ("file_mod", &["owner_id"][..])] {
        let index = |s: &Side| -> BTreeMap<String, (Vec<(String, String)>, String)> {
            let t = s.table(name);
            t.rows.iter().map(|r| (keys.iter().map(|k| format!("{:?}", get(t, r, k))).collect::<Vec<_>>().join("/"), (t.cols.iter().zip(r).filter(|(c, _)| !TYPE_COLS.contains(&c.as_str())).map(|(c, v)| (c.clone(), show(v))).collect(), get(t, r, keys[0]).s().to_string()))).collect()
        };
        let (ix, iy) = (index(&sx), index(&sy));
        for (k, (row, o)) in &ix {
            if !vy.node.contains_key(o.as_str()) { emit!("NEW", format!("X {name}"), "-"); continue }
            match iy.get(k) {
                None => { emit!("ROW_ONLY_X", format!("{name} of {}", vx.kind(o)), "{} {row:?}", vx.describe(o)); }
                Some((row2, _)) => for (c, v) in row { if let Some((_, v2)) = row2.iter().find(|q| q.0 == *c) { if v != v2 { emit!("COL", format!("{name}.{c}"), "{} | x={v} | y={v2}", vx.describe(o)); } } }
            }
        }
        for (k, (row, o)) in &iy { if !ix.contains_key(k) { if !vx.node.contains_key(o.as_str()) { emit!("NEW", format!("Y {name}"), "-"); continue } emit!("ROW_ONLY_Y", format!("{name} of {}", vy.kind(o)), "{} {row:?}", vy.describe(o)); } }
    }
    // Links between items
    let edges = |s: &Side| -> BTreeSet<(String, String, String)> { let t = s.table("syntax_edge"); t.rows.iter().map(|r| (get(t, r, "relation_kind").s().into(), get(t, r, "source_id").s().into(), get(t, r, "target_id").s().into())).collect() };
    let (ex, ey) = (edges(&sx), edges(&sy));
    emit!("N", "edges_same", "{}", ex.intersection(&ey).count());
    for (side, here, there, v, o) in [("X", &ex, &ey, &vx, &vy), ("Y", &ey, &ex, &vy, &vx)] {
        for e in here.difference(there) {
            if !o.node.contains_key(e.1.as_str()) || !o.node.contains_key(e.2.as_str()) { emit!("NEW", format!("{side} edge {}", e.0), "-"); continue }
            let import = if v.kind(&e.1) == "import" { &e.1 } else { &e.2 };
            let cause = o.icause.get(import.as_str()).copied().unwrap_or("-");
            emit!(format!("EDGE_ONLY_{side}"), format!("{} [{cause}]", e.0), "{} => {}", v.describe(&e.1), v.describe(&e.2));
        }
    }
    // Imports without a link
    for (side, v, o) in [("X", &vx, &vy), ("Y", &vy, &vx)] { for (i, c) in &v.icause { match o.icause.get(i) { None if o.node.contains_key(i) => { emit!(format!("UNIMPORT_ONLY_{side}"), c, "{}", v.describe(i)); } Some(d) if d != c && side == "X" => { emit!("UNIMPORT_CAUSE", format!("{c} / {d}"), "{}", v.describe(i)); } _ => {} } } }
    // Type links
    let (lx, ax, ox, tx) = links(&vx);
    let (ly, ay, oy, ty) = links(&vy);
    emit!("N", "typelinks_x", "{}", lx.len());
    emit!("N", "typelinks_y", "{}", ly.len());
    emit!("N", "orphan_links_x", "{ox}");
    emit!("N", "orphan_links_y", "{oy}");
    emit!("N", "orphan_types_x", "{tx}");
    emit!("N", "orphan_types_y", "{ty}");
    let mut both = 0;
    for (k, l) in &lx {
        match ly.get(k) {
            Some(m) => if l == m { both += 1 } else {
                let d = |v: &View, l: &BTreeSet<(&str, &str)>| l.iter().map(|e| format!("{}:{}", e.0, v.describe(e.1))).collect::<Vec<_>>().join(" & ");
                emit!("TLINK_DIFF", format!("{}", k.1), "`{}` in {} {} of {} | x={} | y={}", k.3, k.1, k.2, vx.describe(k.0), d(&vx, l), d(&vy, m));
            },
            None if !vy.node.contains_key(k.0) => { emit!("NEW", "X type link", "-"); }
            None => { let (c, root) = ay.get(k).cloned().unwrap_or(("no such type", ax[k].1.clone())); let first = l.iter().next().unwrap();
                emit!("TLINK_ONLY_X", format!("{} {} [{c}]", k.1, first.0), "`{}` in `{root}` {} of {} => {}", k.3, k.2, vx.describe(k.0), l.iter().map(|e| vx.describe(e.1)).collect::<Vec<_>>().join(" & ")); }
        }
    }
    emit!("N", "typelinks_same", "{both}");
    for (k, l) in &ly {
        if lx.contains_key(k) { continue }
        if !vx.node.contains_key(k.0) { emit!("NEW", "Y type link", "-"); continue }
        let (c, root) = ax.get(k).cloned().unwrap_or(("no such type", ay[k].1.clone())); let first = l.iter().next().unwrap();
        emit!("TLINK_ONLY_Y", format!("{} {} [{c}]", k.1, first.0), "`{}` in `{root}` {} of {} => {}", k.3, k.2, vy.describe(k.0), l.iter().map(|e| vy.describe(e.1)).collect::<Vec<_>>().join(" & "));
    }
    // Causes
    for (k, (c, root)) in &ax { if let Some((d, _)) = ay.get(k) { if c != d && !lx.contains_key(k) && !ly.contains_key(k) { emit!("CAUSE", format!("{c} / {d}"), "`{}` in `{root}` {} {} of {}", k.3, k.1, k.2, vx.describe(k.0)); } } }
    // Printed roots
    let roots = |v: &View| -> BTreeMap<String, BTreeSet<String>> { let mut m: BTreeMap<String, BTreeSet<String>> = BTreeMap::new(); for (o, r, s, t, f) in v.uses() { m.entry(format!("{r} {s} {o}")).or_default().insert(f + &squeeze(&v.ty.show(t))); } m };
    let (rx, ry) = (roots(&vx), roots(&vy));
    for (k, l) in &rx { match ry.get(k) { None if !vy.node.contains_key(k.rsplit(' ').next().unwrap()) => {} None => { emit!("ROOT_ONLY_X", k.split(' ').next().unwrap(), "{l:?} {}", vx.describe(k.rsplit(' ').next().unwrap())); } Some(m) if l != m => { emit!("ROOT_TEXT", k.split(' ').next().unwrap(), "x={l:?} y={m:?} {}", vx.describe(k.rsplit(' ').next().unwrap())); } _ => {} } }
    for (k, l) in &ry { if !rx.contains_key(k) && vx.node.contains_key(k.rsplit(' ').next().unwrap()) { emit!("ROOT_ONLY_Y", k.split(' ').next().unwrap(), "{l:?} {}", vy.describe(k.rsplit(' ').next().unwrap())); } }
    for k in ["macro_call", "foreign_type", "skipped_target", "unread"] {
        let c = |s: &Side| { let mut m: BTreeMap<String, i64> = BTreeMap::new(); for e in s.extra.get(k).into_iter().flatten() { *m.entry(e.join(" ")).or_default() += 1; } m };
        let (cx, cy) = (c(&sx), c(&sy));
        for (e, n) in &cx { let m = cy.get(e).copied().unwrap_or(0); if *n != m { emit!("EXTRA", k, "{e} x={n} y={m}"); } }
        for (e, n) in &cy { if !cx.contains_key(e) { emit!("EXTRA", k, "{e} x=0 y={n}"); } }
    }
}

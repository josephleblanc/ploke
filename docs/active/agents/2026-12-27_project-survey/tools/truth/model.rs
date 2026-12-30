// Reads the text that `packages` writes. One package of one side.
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub enum V { Null, Bool(bool), Int(i64), S(String), Id(String), L(Vec<V>) }
impl V {
    pub fn s(&self) -> &str { match self { V::S(s) | V::Id(s) => s, _ => "" } }
    pub fn b(&self) -> bool { matches!(self, V::Bool(true)) }
    pub fn i(&self) -> i64 { match self { V::Int(i) => *i, _ => -1 } }
    pub fn l(&self) -> &[V] { match self { V::L(l) => l, _ => &[] } }
    pub fn is_null(&self) -> bool { matches!(self, V::Null) }
}
fn parse(b: &[u8], at: &mut usize) -> V {
    match b[*at] {
        b'~' => { *at += 1; V::Null }
        b'"' => {
            *at += 1;
            let mut out = Vec::new();
            while b[*at] != b'"' {
                if b[*at] == b'\\' {
                    *at += 1;
                    out.push(match b[*at] { b'n' => b'\n', b'r' => b'\r', b't' => b'\t', c => c });
                } else { out.push(b[*at]); }
                *at += 1;
            }
            *at += 1;
            V::S(String::from_utf8_lossy(&out).into_owned())
        }
        b'[' => {
            *at += 1;
            let mut l = Vec::new();
            while b[*at] != b']' {
                if b[*at] == b',' { *at += 1; }
                l.push(parse(b, at));
            }
            *at += 1;
            V::L(l)
        }
        _ => {
            let start = *at;
            while *at < b.len() && b[*at] != b',' && b[*at] != b']' { *at += 1; }
            let t = std::str::from_utf8(&b[start..*at]).unwrap();
            match t { "true" => V::Bool(true), "false" => V::Bool(false), _ => t.parse().map(V::Int).unwrap_or_else(|_| V::Id(t.to_string())) }
        }
    }
}
#[derive(Default)]
pub struct Table { pub cols: Vec<String>, pub rows: Vec<Vec<V>> }
impl Table {
    pub fn col(&self, name: &str) -> Option<usize> { self.cols.iter().position(|c| c == name) }
}
#[derive(Default)]
pub struct Side {
    pub t: HashMap<String, Table>,
    pub extra: BTreeMap<String, Vec<Vec<String>>>,
    pub status: String,
}
pub fn get<'a>(t: &Table, r: &'a [V], name: &str) -> &'a V { static N: V = V::Null; t.col(name).map_or(&N, |i| &r[i]) }

pub fn load(dir: &str, pkg: &str) -> Side {
    let mut side = Side { status: std::fs::read_to_string(format!("{dir}/{pkg}.st")).unwrap_or("NONE".into()), ..Default::default() };
    let mut child = Command::new("gzip").arg("-dc").arg(format!("{dir}/{pkg}.gz")).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut text = Vec::new();
    child.stdout.take().unwrap().read_to_end(&mut text).unwrap();
    child.wait().unwrap();
    for line in text.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let mut parts = line.split(|b| *b == b'\t');
        let head = std::str::from_utf8(parts.next().unwrap()).unwrap();
        if let Some(h) = head.strip_prefix('!') {
            side.extra.entry(h.into()).or_default().push(parts.map(|p| String::from_utf8_lossy(p).into_owned()).collect());
        } else if let Some(h) = head.strip_prefix('@') {
            side.t.insert(h.into(), Table { cols: parts.map(|p| String::from_utf8_lossy(p).into_owned()).collect(), rows: vec![] });
        } else {
            let row = parts.map(|p| parse(p, &mut 0)).collect();
            side.t.get_mut(head).unwrap().rows.push(row);
        }
    }
    side
}
impl Side {
    /// How this version stores the parts of a type: `b` by place (wren), `a` by position (nomon), `s` the start.
    pub fn flavor(&self) -> char {
        let t = self.table("type_contains");
        if t.col("place").is_some() { 'b' } else if t.col("for_lifetimes").is_some() { 'a' } else { 's' }
    }
    pub fn table(&self, name: &str) -> &Table {
        static E: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
        self.t.get(name).unwrap_or_else(|| E.get_or_init(Table::default))
    }
}

/// Text without spaces that say nothing.
pub fn squeeze(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '"';
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_whitespace() {
            let mut j = i;
            while j < c.len() && c[j].is_whitespace() { j += 1; }
            if i > 0 && j < c.len() && word(c[i - 1]) && word(c[j]) { out.push(' '); }
            i = j;
        } else { out.push(c[i]); i += 1; }
    }
    out
}

/// How a type is printed from the stored rows.
pub struct Types<'a> {
    pub kind: HashMap<&'a str, (&'static str, &'a Table, &'a [V])>,
    contains: HashMap<&'a str, Vec<(&'a str, &'a str, Vec<i64>, Option<&'a V>, &'a [V])>>, // kind, child, place, polarity, for
    args: HashMap<&'a str, Vec<(&'a Table, &'a [V])>>,
    parts: HashMap<&'a str, Vec<(Vec<i64>, &'a str, &'a V, &'a V)>>,
    pub flavor: char,
}
const KINDS: &[&str] = &["named_type","reference_type","slice_type","array_type","tuple_type","function_type","never_type","inferred_type","raw_pointer_type","trait_object_type","impl_trait_type","trait_bound_type","trait_ref_type","paren_type","macro_type"];
fn life(s: &str) -> String { format!("'{}", s.trim_start_matches('\'')) }
fn binder(v: &[V]) -> String { if v.is_empty() { String::new() } else { format!("for<{}>", v.iter().map(|x| life(x.s())).collect::<Vec<_>>().join(",")) } }
impl<'a> Types<'a> {
    pub fn new(side: &'a Side, flavor: char) -> Self {
        let mut kind = HashMap::new();
        for k in KINDS {
            let t = side.table(k);
            let Some(i) = t.col("type_id") else { continue };
            for r in &t.rows { kind.insert(r[i].s(), (*k, t, r.as_slice())); }
        }
        let mut contains: HashMap<_, Vec<_>> = HashMap::new();
        let t = side.table("type_contains");
        for r in &t.rows {
            let place = match flavor { 'b' => get(t, r, "place").l().iter().map(V::i).collect(), _ => vec![get(t, r, "position").i()] };
            contains.entry(get(t, r, "parent_type_id").s()).or_default().push((get(t, r, "kind").s(), get(t, r, "child_type_id").s(), place, t.col("polarity").map(|i| &r[i]), get(t, r, "for_lifetimes").l()));
        }
        for l in contains.values_mut() { l.sort_by(|a, b| a.2.cmp(&b.2)); }
        let mut args: HashMap<_, Vec<_>> = HashMap::new();
        let t = side.table("type_argument");
        for r in &t.rows { args.entry(get(t, r, "type_id").s()).or_default().push((t, r.as_slice())); }
        for l in args.values_mut() { l.sort_by_key(|(t, r)| get(t, r, "position").i()); }
        let mut parts: HashMap<_, Vec<_>> = HashMap::new();
        let t = side.table("type_part");
        for r in &t.rows { parts.entry(get(t, r, "type_id").s()).or_default().push((get(t, r, "place").l().iter().map(V::i).collect(), get(t, r, "kind").s(), &r[t.col("name").unwrap()], &r[t.col("text").unwrap()])); }
        for l in parts.values_mut() { l.sort_by(|a: &(Vec<i64>, &str, &V, &V), b| a.0.cmp(&b.0)); }
        Types { kind, contains, args, parts, flavor }
    }
    pub fn children(&self, id: &str) -> impl Iterator<Item = &'a str> + '_ {
        self.contains.get(id).into_iter().flatten().map(|c| c.1)
    }
    /// The path as one text, without arguments.
    pub fn path(&self, id: &str) -> String {
        let Some((k, t, r)) = self.kind.get(id) else { return "?".into() };
        match *k {
            "named_type" | "trait_bound_type" | "trait_ref_type" => {
                let p: Vec<_> = get(t, r, "path").l().iter().map(V::s).collect();
                let g = if get(t, r, "global").b() { "::" } else { "" };
                format!("{g}{}", p.join("::"))
            }
            "macro_type" => format!("{}!", squeeze(get(t, r, "name").s())),
            k => k.into(),
        }
    }
    pub fn show(&self, id: &str) -> String { self.show_in(id, 0) }
    fn show_in(&self, id: &str, depth: usize) -> String {
        if depth > 60 { return "<deep>".into() }
        let Some(&(k, t, r)) = self.kind.get(id) else { return format!("<no type {id}>") };
        let sub = |c: &str| self.show_in(c, depth + 1);
        let kids: &[_] = self.contains.get(id).map_or(&[], |v| v.as_slice());
        let of = |kind: &str| kids.iter().filter(|c| c.0 == kind).map(|c| c.1).collect::<Vec<_>>();
        let all = |ids: Vec<&str>| ids.into_iter().map(sub).collect::<Vec<_>>().join(",");
        match k {
            "reference_type" => {
                let l = get(t, r, "lifetime");
                let l = if l.is_null() { String::new() } else { format!("{} ", life(l.s())) };
                let m = if get(t, r, "is_mutable").b() { "mut " } else { "" };
                format!("&{l}{m}{}", sub(get(t, r, "references_type").s()))
            }
            "slice_type" => format!("[{}]", sub(get(t, r, "element_type").s())),
            "array_type" => {
                let len = get(t, r, "length"); // the start has `size`, always null for non numbers
                let len = if len.is_null() { match get(t, r, "size") { V::Int(i) => i.to_string(), _ => "?LEN".into() } } else { len.s().to_string() };
                format!("[{};{len}]", sub(get(t, r, "element_type").s()))
            }
            "tuple_type" => {
                let e: Vec<_> = get(t, r, "element_types").l().iter().map(V::s).collect();
                if e.len() == 1 { format!("({},)", sub(e[0])) } else { format!("({})", all(e)) }
            }
            "never_type" => "!".into(),
            "inferred_type" => "_".into(),
            "raw_pointer_type" => format!("*{} {}", if get(t, r, "is_mutable").b() { "mut" } else { "const" }, sub(get(t, r, "points_to").s())),
            "paren_type" => format!("({})", sub(get(t, r, "inner_type").s())),
            "macro_type" => {
                let (o, c) = match get(t, r, "brackets") { V::S(b) => match b.as_str() { "Paren" => ("(", ")"), "Brace" => ("{", "}"), _ => ("[", "]") }, _ => ("?OPEN", "?CLOSE") };
                format!("{}!{o}{}{c}", get(t, r, "name").s(), get(t, r, "tokens").s())
            }
            "function_type" => {
                let b = binder(if self.flavor == 'b' { get(t, r, "binder").l() } else { get(t, r, "for_lifetimes").l() });
                let u = if get(t, r, "is_unsafe").b() { "unsafe " } else { "" };
                let e = if get(t, r, "is_extern").b() { match get(t, r, "abi") { V::S(a) => format!("extern \"{a}\" "), _ => "extern ".into() } } else { String::new() };
                let none = vec![];
                let parts = self.parts.get(id).unwrap_or(&none);
                let mut ps: Vec<String> = kids.iter().filter(|c| c.0 == "FunctionParam").map(|c| {
                    let n = parts.iter().find(|p| p.1 == "ParamName" && p.0 == c.2).map_or(String::new(), |p| format!("{}:", p.2.s()));
                    n + &sub(c.1)
                }).collect();
                if get(t, r, "is_variadic").b() { ps.push("...".into()); }
                for p in parts.iter().filter(|p| p.1 == "Variadic") { ps.push(if p.2.is_null() { "...".into() } else { format!("{}:...", p.2.s()) }); }
                let out = of("FunctionReturn").first().map_or(String::new(), |c| format!("->{}", sub(c)));
                format!("{b}{u}{e}fn({}){out}", ps.join(","))
            }
            "trait_object_type" | "impl_trait_type" => {
                let head = if k == "impl_trait_type" { "impl " } else if get(t, r, "dyn_token").b() { "dyn " } else { "" };
                let mut bounds: Vec<String> = Vec::new();
                if self.flavor == 'b' { bounds = self.bounds_b(id, &[], "TraitBound", 0, depth); }
                else {
                    for c in kids.iter().filter(|c| c.0 == "TraitBound") {
                        let q = match c.3 { Some(V::S(p)) if p == "Maybe" => "?", _ => "" };
                        bounds.push(format!("{q}{}{}", binder(c.4), sub(c.1)));
                    }
                    bounds.extend(get(t, r, "lifetimes").l().iter().map(|l| life(l.s())));
                    if let V::L(c) = get(t, r, "captures") { bounds.push(format!("use<{}>", c.iter().map(V::s).collect::<Vec<_>>().join(","))); }
                }
                format!("{head}{}", bounds.join("+"))
            }
            "named_type" | "trait_bound_type" | "trait_ref_type" => {
                let names: Vec<_> = get(t, r, "path").l().iter().map(|v| v.s().to_string()).collect();
                let mut segs: Vec<String> = vec![String::new(); names.len()];
                match self.flavor {
                    'a' => {
                        let empty = vec![];
                        let rows = self.args.get(id).unwrap_or(&empty);
                        for (s, seg) in segs.iter_mut().enumerate() {
                            let mine: Vec<_> = rows.iter().filter(|(t, r)| get(t, r, "segment").i() == s as i64).collect();
                            if mine.is_empty() { continue }
                            let child = |p: i64| kids.iter().find(|c| c.2 == [p] && !c.0.starts_with("Qual")).map_or("?".to_string(), |c| sub(c.1));
                            let is_fn = mine.iter().any(|(t, r)| get(t, r, "kind").s().starts_with("Function"));
                            let mut ins = Vec::new();
                            let mut out = String::new();
                            for (t, r) in mine {
                                let p = get(t, r, "position").i();
                                let own = get(t, r, "own_args").s();
                                let name = get(t, r, "name").s();
                                match get(t, r, "kind").s() {
                                    "Lifetime" => ins.push(life(name)),
                                    "Type" | "FunctionParam" => ins.push(child(p)),
                                    "Const" => ins.push(get(t, r, "value").s().into()),
                                    "AssocType" => ins.push(format!("{name}{own}={}", child(p))),
                                    "AssocConst" => ins.push(format!("{name}{own}={}", get(t, r, "value").s())),
                                    "AssocBounds" => ins.push(format!("{name}{own}:{}", child(p).trim_start_matches("impl "))),
                                    "FunctionReturn" => out = format!("->{}", child(p)),
                                    _ => ins.push("?".into()),
                                }
                            }
                            *seg = if is_fn { format!("({}){out}", ins.join(",")) } else { format!("<{}>", ins.join(",")) };
                        }
                    }
                    'b' => {
                        for (s, seg) in segs.iter_mut().enumerate() {
                            let here = |k: &str| self.parts.get(id).is_some_and(|p| p.iter().any(|p| p.0 == [s as i64] && p.1 == k));
                            if here("Paren") {
                                let i: Vec<_> = kids.iter().filter(|c| c.0 == "ParenInput" && c.2[0] == s as i64).map(|c| sub(c.1)).collect();
                                let o = kids.iter().find(|c| c.0 == "ParenOutput" && c.2[0] == s as i64).map_or(String::new(), |c| format!("->{}", sub(c.1)));
                                *seg = format!("({}){o}", i.join(","));
                            } else {
                                let a = self.args_b(id, &[s as i64], depth);
                                if !a.is_empty() || here("Angle") { *seg = format!("<{}>", a.join(",")); }
                            }
                        }
                    }
                    _ => {
                        // The start: arguments without their segment; put on the last
                        let a = of("Argument");
                        if !a.is_empty() { *segs.last_mut().unwrap() = format!("<{}>", all(a)); }
                    }
                }
                let path = names.iter().zip(&segs).map(|(n, s)| format!("{n}{s}")).collect::<Vec<_>>().join("::");
                let g = if get(t, r, "global").b() { "::" } else { "" };
                let qs = of("QualifiedSelf");
                let mut out = if let Some(q) = qs.first() {
                    let tr = of("QualifiedTrait").first().map_or(String::new(), |c| format!(" as {}", sub(c)));
                    format!("<{}{tr}>::{path}", sub(q))
                } else { format!("{g}{path}") };
                if self.flavor == 'b' && k == "trait_bound_type" {
                    let q = if get(t, r, "is_maybe").b() { "?" } else { "" };
                    let c = if get(t, r, "is_tilde_const").b() { "~const " } else { "" };
                    out = format!("{q}{c}{}{out}", binder(get(t, r, "binder").l()));
                    if get(t, r, "is_paren").b() { out = format!("({out})"); }
                }
                out
            }
            _ => "?".into(),
        }
    }
    fn args_b(&self, id: &str, at: &[i64], depth: usize) -> Vec<String> {
        // every place one longer than `at`
        let mut found: BTreeMap<i64, String> = BTreeMap::new();
        let n = at.len();
        let is = |p: &Vec<i64>| p.len() == n + 1 && p[..n] == *at;
        let none = vec![];
        let own = |i: i64| { let mut p = at.to_vec(); p.push(i); p };
        for p in self.parts.get(id).unwrap_or(&none).iter().filter(|p| is(&p.0)) {
            let i = p.0[n];
            let text = match p.1 {
                "Lifetime" => life(p.2.s()),
                "Const" => p.3.s().into(),
                "AssocType" | "AssocConst" => {
                    let o = self.args_b(id, &own(i), depth);
                    let o = if o.is_empty() { String::new() } else { format!("<{}>", o.join(",")) };
                    let v = if p.1 == "AssocConst" { p.3.s().to_string() } else {
                        self.contains.get(id).into_iter().flatten().find(|c| c.0 == "AssocType" && c.2 == p.0).map_or("?".into(), |c| self.show_in(c.1, depth + 1)) };
                    format!("{}{o}={v}", p.2.s())
                }
                "AssocBound" => {
                    let o = self.args_b(id, &own(i), depth);
                    let b = self.bounds_b(id, &own(i), "AssocBound", o.len() as i64, depth);
                    let o = if o.is_empty() { String::new() } else { format!("<{}>", o.join(",")) };
                    format!("{}{o}:{}", p.2.s(), b.join("+"))
                }
                _ => continue,
            };
            found.insert(i, text);
        }
        for c in self.contains.get(id).into_iter().flatten().filter(|c| c.0 == "Argument" && is(&c.2)) {
            found.insert(c.2[n], self.show_in(c.1, depth + 1));
        }
        found.into_values().collect()
    }
    fn bounds_b(&self, id: &str, at: &[i64], kind: &str, first: i64, depth: usize) -> Vec<String> {
        let n = at.len();
        let is = |p: &Vec<i64>| p.len() == n + 1 && p[..n] == *at && p[n] >= first;
        let mut found: BTreeMap<i64, String> = BTreeMap::new();
        let none = vec![];
        let parts = self.parts.get(id).unwrap_or(&none);
        for p in parts.iter().filter(|p| is(&p.0)) {
            let text = match p.1 {
                "LifetimeBound" => life(p.2.s()),
                "Captures" => {
                    let c: Vec<_> = parts.iter().filter(|q| q.0.len() == n + 2 && q.0[..n + 1] == p.0[..] && q.1.starts_with("Captured")).map(|q| if q.1 == "CapturedLifetime" { life(q.2.s()) } else { q.2.s().into() }).collect();
                    format!("use<{}>", c.join(","))
                }
                _ => continue,
            };
            found.insert(p.0[n], text);
        }
        for c in self.contains.get(id).into_iter().flatten().filter(|c| c.0 == kind && is(&c.2)) { found.insert(c.2[n], self.show_in(c.1, depth + 1)); }
        found.into_values().collect()
    }
}

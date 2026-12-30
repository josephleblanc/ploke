//! Recorded calls -> tables for the stand-ins. A key with two outputs keeps the first.
use crate::{hash, log};
use std::{collections::{BTreeMap, HashMap}, path::Path};
include!("../../instrument/src/literal.rs");
pub fn unescape(s: &str) -> String {
    let (mut out, mut c) = (String::new(), s.chars());
    while let Some(x) = c.next() { if x == '\\' { out.push(match c.next().unwrap() { 'n' => '\n', 't' => '\t', y => y }) } else { out.push(x) } }
    out
}
pub fn run(dir: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    let mut done: HashMap<u64, u64> = HashMap::new();
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    let mut second: BTreeMap<String, usize> = BTreeMap::new();
    log::each(dir, |c| {
        let mut key = format!("{} {}\n{}\n", c.pkg, c.name, c.home);
        for a in &c.args { for t in a { match t.kind { '<' | '>' => {} 'l' => key.push_str(&format!("l{}\n", literal(&unescape(&t.text)))), k => key.push_str(&format!("{k}{}\n", t.text)) } } key.push_str("|\n"); }
        let all: Vec<&log::Tok> = c.args.iter().flatten().filter(|t| t.kind != '<' && t.kind != '>').collect();
        let mut place: HashMap<(u32, u32), usize> = HashMap::new();
        let mut names: HashMap<&str, usize> = HashMap::new();
        let mut same: HashMap<(u32, u32, &str, char, &str), usize> = HashMap::new();
        for (i, t) in all.iter().enumerate() { place.entry((t.lo, t.hi)).or_insert(i); names.entry(&t.ctx).or_insert(i); same.entry((t.lo, t.hi, &t.ctx, t.kind, &t.text)).or_insert(i); }
        let (cs, ms) = (log::span(&c.call_site), log::span(&c.mixed_site));
        let mut out = String::from("OUT\n");
        // A group that was handed through whole is given back as it was: only so it keeps what rustc knows of its spacing.
        let (mut skip, id) = (0, |t: &log::Tok| (t.lo, t.hi, t.ctx.clone(), t.kind, t.text.clone()));
        for (at, t) in c.out.iter().enumerate() {
            if skip > 0 { skip -= 1; continue }
            if let '(' | '{' | '[' = t.kind {
                let (mut depth, mut len) = (0, 0);
                loop { match c.out[at + len].kind { '(' | '{' | '[' | '<' => depth += 1, ')' | '}' | ']' | '>' => depth -= 1, _ => {} } len += 1; if depth == 0 { break } }
                let whole = (0..all.len()).find(|&i| i + len <= all.len() && id(all[i]) == id(t) && (0..len).all(|k| id(all[i + k]) == id(&c.out[at + k])));
                if let Some(i) = whole { *n.entry("in groups handed through").or_default() += len; out.push_str(&format!("g\t\t={i}\n")); skip = len - 1; continue }
            }
            *n.entry("tokens").or_default() += 1;
            if let (Some(i), 'i' | 'p' | 'l') = (same.get(&(t.lo, t.hi, &t.ctx, t.kind, &t.text)), t.kind) { *n.entry("the input's own token").or_default() += 1; out.push_str(&format!("{}\t{}\t={i}\n", t.kind, t.text)); continue }
            let at = if (t.lo, t.hi) == (cs.1, cs.2) { "c".into() } else if let Some(i) = place.get(&(t.lo, t.hi)) { i.to_string() } else { *n.entry("place not exact (messages only)").or_default() += 1; "c".into() };
            let name = if t.ctx == cs.0 { *n.entry("hygiene: call site").or_default() += 1; "c".into() } else if t.ctx == ms.0 { *n.entry("hygiene: mixed site").or_default() += 1; "m".into() } else if let Some(i) = names.get(t.ctx.as_str()) { *n.entry("hygiene: of an input token").or_default() += 1; i.to_string() } else { *n.entry("HYGIENE NOT KNOWN").or_default() += 1; "c".into() };
            out.push_str(&format!("{}\t{}\t{at} {name}\n", t.kind, t.text));
        }
        *n.entry("calls").or_default() += 1;
        let (k, o) = (hash(&key), hash(&out));
        match done.get(&k) {
            None => { done.insert(k, o); std::fs::write(to.join(format!("{k:016x}")), key + &out).unwrap(); }
            Some(x) if *x != o => *second.entry(format!("{} {} in {}", c.pkg, c.name, c.caller)).or_default() += 1,
            _ => {}
        }
    });
    println!("{n:?}\nentries: {}\nkeys with a second, different output: {second:?}", done.len());
}

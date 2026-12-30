//! Reads what `instrument/record.rs` wrote.
use std::{io::{BufRead, BufReader}, path::Path};

#[derive(Clone, Debug)]
pub struct Tok { pub kind: char, pub text: String, pub ctx: String, pub lo: u32, pub hi: u32 }
#[derive(Default, Debug)]
pub struct Call { pub pkg: String, pub name: String, pub caller: String, pub krate: String, pub us: u64, pub home: String, pub args: Vec<Vec<Tok>>, pub call_site: String, pub mixed_site: String, pub out: Vec<Tok> }

pub fn span(s: &str) -> (String, u32, u32) {
    let (ctx, rest) = s.split_once(' ').unwrap();
    let r = rest.trim_start_matches("bytes(").trim_end_matches(')');
    let (a, b) = r.split_once("..").unwrap();
    (ctx.into(), a.parse().unwrap(), b.parse().unwrap())
}
pub fn each(dir: &Path, mut f: impl FnMut(Call)) {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for file in files {
        let mut call = Call::default();
        let mut in_out = false;
        for line in BufReader::new(std::fs::File::open(&file).unwrap()).lines() {
            let line = line.unwrap();
            let p: Vec<&str> = line.split('\t').collect();
            match p[0] {
                "CALL" => { call = Call { pkg: p[1].into(), name: p[2].into(), caller: p[3].into(), krate: p[4].into(), us: p[5].parse().unwrap(), home: p.get(6).unwrap_or(&"").to_string(), ..Call::default() }; in_out = false; }
                "ARG" => call.args.push(vec![]),
                "SITE" => { call.call_site = p[1].into(); call.mixed_site = p[2].into(); }
                "OUT" => in_out = true,
                "END" => f(std::mem::take(&mut call)),
                k => {
                    let (ctx, lo, hi) = span(p[2]);
                    let t = Tok { kind: k.chars().next().unwrap(), text: p[1].into(), ctx, lo, hi };
                    if in_out { call.out.push(t) } else { call.args.last_mut().unwrap().push(t) }
                }
            }
        }
    }
}
/// The text of tokens without places: the key of a recorded call.
pub fn key(toks: &[Tok]) -> String { toks.iter().map(|t| format!("{}{}\n", t.kind, t.text)).collect() }

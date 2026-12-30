//! Questions about recorded expansions. `expansions counts <log> [<log of a second run>]`, `expansions names <log> <metadata.json>`.
mod log;
mod inputs;
mod names;
mod scripts;
mod shapes;
mod tables;
use std::{collections::{BTreeMap, BTreeSet, HashMap}, hash::{DefaultHasher, Hash, Hasher}, path::Path};

pub fn hash(s: &str) -> u64 { let mut h = DefaultHasher::new(); s.hash(&mut h); h.finish() }
pub fn is_own(caller: &str) -> bool { caller.starts_with("ploke") || caller.starts_with("syn_parser") || caller == "xtask" || caller == "derive_test_helpers" }

fn counts(dir: &Path, second: Option<&Path>) {
    #[derive(Default)]
    struct Row { calls: usize, own: usize, inputs: BTreeSet<u64>, us: u64, made: usize, out: usize, callers: BTreeSet<String> }
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    // (macro, input) -> outputs. The caller's name is part of the input: macros read CARGO_PKG_NAME.
    let mut fun: HashMap<(String, String, u64), BTreeSet<u64>> = HashMap::new();
    let mut again: HashMap<(String, String, u64), BTreeSet<u64>> = HashMap::new();
    let mut own_crates: BTreeMap<String, usize> = BTreeMap::new();
    let mut total = (0usize, 0usize, 0usize, 0u64);
    let id = |c: &log::Call| (format!("{} {}", c.pkg, c.name), c.caller.clone(), hash(&c.args.iter().map(|a| log::key(a) + "|").collect::<String>()));
    log::each(dir, |c| {
        let k = id(&c);
        let r = rows.entry(k.0.clone()).or_default();
        r.calls += 1; r.us += c.us; r.out += c.out.len(); r.inputs.insert(k.2); r.callers.insert(c.caller.clone());
        let given: BTreeSet<(u32, u32, &str)> = c.args.iter().flatten().map(|t| (t.lo, t.hi, t.text.as_str())).collect();
        r.made += c.out.iter().filter(|t| !given.contains(&(t.lo, t.hi, t.text.as_str()))).count();
        if is_own(&c.caller) { r.own += 1; *own_crates.entry(c.caller.clone()).or_default() += 1; }
        total.0 += 1; total.1 += c.out.len(); total.2 += is_own(&c.caller) as usize; total.3 += c.us;
        fun.entry(k).or_default().insert(hash(&log::key(&c.out)));
    });
    let mut v: Vec<_> = rows.iter().collect();
    v.sort_by_key(|(_, r)| std::cmp::Reverse((r.own, r.calls)));
    println!("calls {} (own {}), tokens made {}, time in macros {} ms", total.0, total.2, total.1, total.3 / 1000);
    println!("macro | calls | own | different inputs | callers | tokens out | of these not from the input | ms");
    for (k, r) in v { println!("{k} | {} | {} | {} | {} | {} | {} | {}", r.calls, r.own, r.inputs.len(), r.callers.len(), r.out, r.made, r.us / 1000); }
    println!("own crates: {own_crates:?}");
    let two: Vec<_> = fun.iter().filter(|(_, o)| o.len() > 1).collect();
    println!("inputs with more than one output in one run: {}", two.len());
    for (k, o) in two { println!("  {} in {}: {}", k.0, k.1, o.len()); }
    if let Some(s) = second {
        log::each(s, |c| { again.entry(id(&c)).or_default().insert(hash(&log::key(&c.out))); });
        let diff: Vec<_> = fun.iter().filter(|(k, o)| again.get(*k) != Some(o)).collect();
        println!("different or missing in the second run: {} of {}", diff.len(), fun.len());
        for (k, _) in diff.iter().take(20) { println!("  {} in {}", k.0, k.1); }
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "counts" => counts(Path::new(&a[2]), a.get(3).map(Path::new)),
        "shapes" => shapes::run(Path::new(&a[2]), Path::new(&a[3]), Path::new(&a[4])),
        "inputs" => inputs::run(Path::new(&a[2]), Path::new(&a[3])),
        "scripts" => scripts::run(Path::new(&a[2]), Path::new(&a[3])),
        "tables" => tables::run(Path::new(&a[2]), Path::new(&a[3])),
        "names" => names::run(Path::new(&a[2]), Path::new(&a[3])),
        _ => panic!("unknown"),
    }
}

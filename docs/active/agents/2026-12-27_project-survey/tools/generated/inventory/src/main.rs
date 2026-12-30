//! Which locked packages make code: procedural macros and build scripts, from `cargo metadata`.
//! `cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-unknown-linux-gnu > m.json; inventory m.json`
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

fn s(v: &Value) -> &str { v.as_str().unwrap_or("") }

fn main() {
    let path = std::env::args().nth(1).expect("metadata file");
    let m: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let members: BTreeSet<&str> = m["workspace_members"].as_array().unwrap().iter().map(s).collect();
    let pkgs: HashMap<&str, &Value> = m["packages"].as_array().unwrap().iter().map(|p| (s(&p["id"]), p)).collect();
    let nodes: HashMap<&str, &Value> = m["resolve"]["nodes"].as_array().unwrap().iter().map(|n| (s(&n["id"]), n)).collect();
    let has = |p: &Value, k: &str| p["targets"].as_array().unwrap().iter().any(|t| t["kind"].as_array().unwrap().iter().any(|x| s(x) == k));
    // Reach from members: `normal` = without dev-dependencies, `all` = with those of the members.
    let walk = |dev: bool| {
        let mut seen: BTreeSet<&str> = members.clone();
        let mut q: VecDeque<&str> = members.iter().copied().collect();
        while let Some(id) = q.pop_front() {
            for d in nodes[id]["deps"].as_array().unwrap() {
                let ok = d["dep_kinds"].as_array().unwrap().iter().any(|k| s(&k["kind"]) != "dev" || (dev && members.contains(id)));
                if ok && seen.insert(s(&d["pkg"])) { q.push_back(s(&d["pkg"])); }
            }
        }
        seen
    };
    let (normal, all) = (walk(false), walk(true));
    println!("packages for this platform: {} ({} without dev-dependencies)", all.len(), normal.len());
    for (kind, label) in [("proc-macro", "PROC MACRO"), ("custom-build", "BUILD SCRIPT")] {
        let mut rows: BTreeMap<String, String> = BTreeMap::new();
        for id in &all {
            let p = pkgs[id];
            if !has(p, kind) { continue; }
            let own = members.contains(id);
            let users: BTreeSet<&str> = nodes.iter().filter(|(_, n)| n["deps"].as_array().unwrap().iter().any(|d| s(&d["pkg"]) == *id)).map(|(i, _)| s(&pkgs[i]["name"])).collect();
            let own_users: Vec<&str> = members.iter().filter(|w| nodes[*w]["deps"].as_array().unwrap().iter().any(|d| s(&d["pkg"]) == *id)).map(|w| s(&pkgs[w]["name"])).collect();
            rows.insert(format!("{} {}", s(&p["name"]), s(&p["version"])),
                format!("{}{} links={} users={} own_users=[{}] dir={}", if own { "OWN " } else { "" }, if normal.contains(id) { "normal" } else { "dev" }, s(&p["links"]), users.len(), own_users.join(","), s(&p["manifest_path"]).trim_end_matches("/Cargo.toml")));
        }
        println!("== {label}: {}", rows.len());
        for (k, v) in rows { println!("{k}\t{v}"); }
    }
}

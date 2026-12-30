//! Throwaway.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cozo::ScriptMutability;
use ploke_db::Database;

use super::facts::{Facts, Target, ZZ_OWN};
use super::failed;
use crate::XtaskError;

fn mb(what: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("status");
    let line = status.lines().find_map(|line| line.strip_prefix(what)).expect("line");
    line.trim().trim_end_matches("kB").trim().parse::<u64>().expect("number") / 1024
}

pub fn say(what: &str) {
    println!("ZZ {what}: now {} MB, most {} MB", mb("VmRSS:"), mb("VmHWM:"));
}

fn count_rows(db: &Database) -> Vec<(usize, String)> {
    let run = |text: &str| db.run_script(text, BTreeMap::new(), ScriptMutability::Immutable).expect("query").rows;
    let mut all = Vec::new();
    for row in run("::relations") {
        let name = row[0].get_str().expect("name").to_string();
        if name.contains(':') { continue; }
        let key = run(&format!("::columns {name}"))[0][0].get_str().expect("key").to_string();
        let count = run(&format!("?[count({key})] := *{name}{{{key}}}"));
        all.push((count[0][0].get_int().expect("int") as usize, name));
    }
    all.sort_by(|a, b| b.cmp(a));
    all
}

pub fn load(db: &Database, dir: &Path) -> Result<(), XtaskError> {
    say("workspace indexed");
    let rows = db.run_script("?[n] := *crate_context{namespace, name: n @ 'NOW'}", BTreeMap::new(), ScriptMutability::Immutable).expect("names").rows;
    let own: HashSet<String> = rows.iter().map(|row| row[0].get_str().expect("name").replace('-', "_")).collect();
    println!("ZZ own packages {}", own.len());
    ZZ_OWN.set(own).expect("once");
    let before = count_rows(db);
    println!("ZZ rows of the workspace {}", before.iter().map(|one| one.0).sum::<usize>());
    let Ok(list) = std::env::var("ZZ_TREE") else { return Ok(()) };
    let limit: u64 = std::env::var("ZZ_LIMIT").map_or(6200, |text| text.parse().expect("number"));
    let root = dir.canonicalize().map_err(|e| failed(dir.display(), e))?;
    let known = syn_parser::KnownPackages::default();
    let list = std::fs::read_to_string(&list).map_err(|e| failed(&list, e))?;
    let (mut read, mut store) = (Duration::ZERO, Duration::ZERO);
    let (mut changes, mut refused, mut files, mut scripts) = (Vec::new(), 0, 0, 0);
    let mut slow = Vec::new();
    let total = list.lines().count();
    for (number, line) in list.lines().enumerate() {
        let (folder, features) = line.split_once('|').expect("a bar");
        let name = folder.rsplit('/').next().unwrap_or(folder).to_string();
        let features: Vec<String> = features.split(',').filter(|one| !one.is_empty()).map(str::to_string).collect();
        let start = Instant::now();
        let output = catch_unwind(AssertUnwindSafe(|| syn_parser::zz_read_library(&PathBuf::from(folder), &features, &root, &known)));
        let time = start.elapsed();
        read += time;
        let start = Instant::now();
        let stored = match output {
            Err(_) => Err("a panic while it was read".to_string()),
            Ok(Err(error)) => Err(error.to_string()),
            Ok(Ok(None)) => Err("no library".to_string()),
            Ok(Ok(Some((mut output, count, is_open)))) => {
                files += count;
                if is_open { scripts += 1; println!("ZZ script open {name}"); }
                let graph = output.extract_merged_graph().expect("a graph");
                let trees = output.extract_module_trees();
                drop(output);
                db.zz_store_unlinked(graph, &trees).map_err(|error| error.to_string())
            }
        };
        store += start.elapsed();
        slow.push((time + start.elapsed(), name.clone()));
        match stored {
            Ok(change) => {
                for one in &change.unread_files { println!("ZZ unread file {name}: {}", one.path.display()); }
                if let Some(problem) = &change.build_script_problem { println!("ZZ script problem {name}: {}", problem.chars().take(200).collect::<String>()); }
                changes.push(change);
            }
            Err(error) => {
                refused += 1;
                println!("ZZ refused {name}: {}", error.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(400).collect::<String>());
            }
        }
        if number % 25 == 24 {
            say(&format!("after {} of {total}, read {:.1} s, store {:.1} s", number + 1, read.as_secs_f64(), store.as_secs_f64()));
        }
        if mb("VmRSS:") > limit {
            println!("ZZ STOPPED at the limit of memory after {} of {total}", number + 1);
            break;
        }
    }
    slow.sort();
    for (time, name) in slow.iter().rev().take(12) { println!("ZZ slow {name} {:.1} s", time.as_secs_f64()); }
    println!("ZZ stored {} refused {refused} files {files} open scripts {scripts} rows {} read {:.1} s store {:.1} s", changes.len(), changes.iter().map(|one| one.rows).sum::<usize>(), read.as_secs_f64(), store.as_secs_f64());
    say("all stored");
    drop(known);
    say("without the known packages");
    let start = Instant::now();
    let linked = db.zz_link(&changes).map_err(|e| failed("links", e))?;
    println!("ZZ linked {linked} rows in {:.1} s", start.elapsed().as_secs_f64());
    drop(changes);
    say("linked");
    let after = count_rows(db);
    println!("ZZ rows of all {}", after.iter().map(|one| one.0).sum::<usize>());
    let before: HashMap<String, usize> = before.into_iter().map(|(count, name)| (name, count)).collect();
    for (count, name) in after.iter().take(30) { println!("ZZ table {name} {} -> {count}", before[name]); }
    if let Ok(file) = std::env::var("ZZ_SAVE") {
        let start = Instant::now();
        db.write_backup_to_path(&file).map_err(|e| failed(&file, e))?;
        println!("ZZ saved {} MB in {:.1} s", std::fs::metadata(&file).expect("file").len() / 1_000_000, start.elapsed().as_secs_f64());
        say("saved");
    }
    Ok(())
}

pub fn sizes(facts: &Facts) {
    say("facts");
    let own = ZZ_OWN.get().expect("set");
    let mut to = vec![Vec::new(); facts.pieces.len()];
    let mut counts = [[0usize; 4]; 2];
    for (number, piece) in facts.pieces.iter().enumerate() {
        let (steps, gaps) = super::spread::parts(&piece.runs);
        let of = &mut counts[usize::from(own.contains(&piece.package))];
        of[0] += 1;
        of[1] += steps.len();
        of[2] += gaps.len();
        of[3] += steps.iter().map(|step| match &step.to { Target::Outside(path) => path.len(), _ => 4 }).sum::<usize>() + gaps.iter().map(|gap| gap.name.len() + 5).sum::<usize>() + piece.path.len();
        for step in steps { if let Target::Piece(id) = &step.to { to[number].push(id.index()); } }
    }
    println!("ZZ pieces, steps, gaps, bytes: ploke {:?}, packages {:?}", counts[1], counts[0]);
    let mut seen = vec![false; to.len()];
    let mut open: Vec<_> = (0..to.len()).filter(|n| own.contains(&facts.pieces[*n].package) && !facts.pieces[*n].is_test).collect();
    for one in &open { seen[*one] = true; }
    while let Some(one) = open.pop() {
        for next in &to[one] { if !std::mem::replace(&mut seen[*next], true) { open.push(*next); } }
    }
    let reached: Vec<_> = facts.pieces.iter().zip(&seen).filter(|(piece, seen)| **seen && !own.contains(&piece.package)).collect();
    let packages: HashSet<_> = reached.iter().map(|(piece, _)| &piece.package).collect();
    println!("ZZ pieces of packages that steps from ploke lead to: {} in {} packages", reached.len(), packages.len());
}

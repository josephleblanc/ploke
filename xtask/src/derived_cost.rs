//! For a measurement only.
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Instant;

use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::Database;
use syn_parser::parse_workspace;
use syn_parser::parser::bodies::{BodyOwnerId, UseKind};
use syn_parser::parser::graph::GraphAccess;
use syn_parser::resolve::type_resolution_v2::bodies::{How, LeadTo, resolve_types_and_bodies};

use crate::XtaskError;
use crate::compare_rustc::failed;

fn memory(name: &str) -> usize {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find_map(|line| line.strip_prefix(name)).unwrap();
    line.trim_matches([':', ' ', '\t', 'k', 'B']).trim().parse::<usize>().unwrap() / 1024
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let dir = &args[0];
    let show = args.get(1).is_some();
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let start = Instant::now();
    let parsed = parse_workspace(&root, None).map_err(|e| failed(dir, e))?;
    let parse = start.elapsed();
    let rest = memory("VmRSS");
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut whole: BTreeMap<String, usize> = BTreeMap::new();
    let (mut words, mut exprs, mut all) = (0, 0, 0);
    let mut resolve = std::time::Duration::ZERO;
    for package in &parsed.crates {
        let output = &package.parser_output;
        let graph = output.merged_graph.as_ref().unwrap();
        let start = Instant::now();
        let (_, code) = resolve_types_and_bodies(graph, &output.module_trees)
            .map_err(|e| failed(&package.crate_context.name, e))?;
        resolve += start.elapsed();
        let derives = graph.macro_calls().iter();
        let derives = derives.filter(|call| call.place.derives_on().is_some() && call.path.last().is_some_and(|name| ["Clone", "PartialEq", "PartialOrd", "Ord", "Hash", "Default", "Debug"].contains(&&name[..])));
        let derives: HashSet<_> = derives.map(|call| call.id).collect();
        let mut methods = std::collections::HashMap::new();
        for node in graph.impls() {
            if node.span.call().is_some_and(|call| derives.contains(&call)) {
                methods.extend(node.methods.iter().map(|it| (it.id, it.name.clone())));
            }
        }
        for body in &code.bodies {
            all += body.code.exprs.len();
            let BodyOwnerId::Method(id) = body.owner else { continue };
            let Some(name) = methods.get(&id) else { continue };
            words += 1;
            exprs += body.code.exprs.len();
            let mut open = std::collections::BTreeSet::new();
            for one in &body.uses {
                if !matches!(one.kind, UseKind::Call | UseKind::Operator | UseKind::MethodCall | UseKind::MacroCall | UseKind::Value) {
                    if let Answer::AtLeast(it) = &one.leads {
                        open.insert(format!("{:?}: {}", one.kind, it.gaps()[0].label()));
                    }
                    continue;
                }
                let of = |found: &Vec<_>| -> String {
                    let kinds = found.iter().map(|lead: &syn_parser::resolve::type_resolution_v2::bodies::Lead| {
                        let to = match &lead.to {
                            LeadTo::Item(_) => "ours",
                            LeadTo::Outside(_) => "outside",
                            LeadTo::Std(_) => "std",
                            LeadTo::InCode => "in code",
                            LeadTo::Foreign(_) => "foreign",
                        };
                        let how = match lead.how { How::One => "", How::OneOf => "one of ", How::AnyImpl => "any impl of " };
                        format!("{how}{to}")
                    });
                    kinds.unique().sorted().join("+")
                };
                let label = match &one.leads {
                    Answer::All(found) => of(found),
                    Answer::AtLeast(more) => {
                        let gaps = more.gaps().iter().map(|gap| { let text = format!("{gap:?}"); let text = text.split(|c| "(?".contains(c)).take(2).map(|it| it.split("same type").next().unwrap().to_string()).collect::<Vec<_>>().join("("); text.split(": ").next().unwrap().to_string() }).join(",");
                        open.insert(more.gaps()[0].label().to_string());
                        format!("GAP {gaps} (found: {})", of(&more.found))
                    }
                };
                let last = one.path.last().copied().unwrap_or("");
                let is_own = ["clone", "eq", "cmp", "partial_cmp", "hash", "default", "fmt"].contains(&last);
                if label.contains("any impl") { open.insert("any impl".into()); }
                if show && label.contains("GAP") { println!("{name} {} {label}", one.path.join("::")); }
                *counts.entry((format!("{name} {:?} {}", one.kind, if is_own || one.kind == UseKind::Operator { "field" } else { "other" }), label)).or_default() += 1;
            }
            *whole.entry(if open.is_empty() { "all known".into() } else { open.iter().join(", ") }).or_default() += 1;
        }
    }
    let db = Database::init_with_schema().map_err(|e| failed("the database", e))?;
    let start = Instant::now();
    db.store_workspace(parsed).map_err(|e| failed(dir, e))?;
    let store = start.elapsed();
    let mut total = 0;
    let mut rows = BTreeMap::new();
    for table in db.raw_query("::relations").map_err(|e| failed("db", e))?.rows {
        let name = table[0].get_str().unwrap().to_string();
        if name.contains(':') { continue; }
        let columns = db.raw_query(&format!("::columns {name}")).map_err(|e| failed("db", e))?.rows;
        let keys = columns.iter().filter(|row| row[1].get_bool() == Some(true)).map(|row| row[0].get_str().unwrap().to_string()).collect::<Vec<_>>();
        if keys.is_empty() { continue; }
        let vars = keys.iter().filter(|key| *key != "at").join(", ");
        let count = db.raw_query(&format!("?[count(a)] := *{name}{{ {vars} @ 'NOW' }}, a = 1")).or_else(|_| db.raw_query(&format!("?[count(a)] := *{name}{{ {vars} }}, a = 1")));
        let Ok(count) = count else { println!("not counted: {name}"); continue };
        let count = count.rows[0][0].get_int().unwrap();
        total += count;
        rows.insert(name, count);
    }
    let file = std::env::temp_dir().join("derived-cost.sqlite");
    let _ = std::fs::remove_file(&file);
    db.backup_db(&file).map_err(|e| failed("save", format!("{e:?}")))?;
    let size = std::fs::metadata(&file).map_err(|e| failed("save", e))?.len();
    let _ = std::fs::remove_file(&file);
    println!("derived methods with code: {words}, expressions {exprs} of {all}, std derives in code {}", syn_parser::resolve::type_resolution_v2::bodies::IN_CODE.load(std::sync::atomic::Ordering::Relaxed));
    println!("parse {parse:.2?} resolve {resolve:.2?} store {store:.2?} rows {total} saved {:.1} MB rss after parse {rest} MB peak {} MB", size as f64 / 1e6, memory("VmHWM"));
    println!("{}", rows.iter().filter(|(name, _)| name.contains("body") || name.contains("method") || name.contains("macro")).map(|(name, count)| format!("{name} {count}")).join(", "));
    for ((name, label), count) in counts { println!("  {count:6} {name}: {label}"); }
    println!("whole methods:");
    for (label, count) in whole { println!("  {count:6} {label}"); }
    Ok(())
}

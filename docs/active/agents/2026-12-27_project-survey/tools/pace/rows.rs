//! Parses and stores packages one by one and writes every stored row as text.
//! truth_packages <out folder> <first> <count> [names...]
use cozo::{DataValue, Db, MemStorage, Num, ScriptMutability};
use ploke_transform::{schema::create_schema_all, transform::transform_parsed_graph};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use syn_parser::GraphAccess;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

fn esc(text: &str, out: &mut String) {
    if text.len() > 300 && !FULL.load(std::sync::atomic::Ordering::Relaxed) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let head: String = text.chars().take(60).collect();
        let _ = write!(out, "\"#{:016x}:{}:", hasher.finish(), text.len());
        esc_in(&head, out);
        out.push('"');
        return;
    }
    out.push('"');
    esc_in(text, out);
    out.push('"');
}
fn esc_in(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
}
fn val(value: &DataValue, out: &mut String) {
    match value {
        DataValue::Null => out.push('~'),
        DataValue::Bool(b) => {
            let _ = write!(out, "{b}");
        }
        DataValue::Num(Num::Int(i)) => {
            let _ = write!(out, "{i}");
        }
        DataValue::Num(Num::Float(f)) => {
            let _ = write!(out, "{f}");
        }
        DataValue::Str(s) => esc(s, out),
        DataValue::Uuid(u) => {
            let _ = write!(out, "{}", u.0);
        }
        DataValue::List(l) => {
            out.push('[');
            for (i, v) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                val(v, out);
            }
            out.push(']');
        }
        DataValue::Bytes(b) => {
            let _ = write!(out, "bytes{}", b.len());
        }
        other => esc(&format!("{other:?}"), out),
    }
}

const SKIP: &[&str] = &[
    "id_crate",
    "crate_ids",
    "type_use_by_root",
    "type_contains_by_child",
    "type_relation_by_target",
    "module_at",
    "type_impl",
];

static FULL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn dump(dir: &Path, out: &mut String) -> Result<String, String> {
    let mut output =
        syn_parser::try_run_phases_and_merge(dir).map_err(|e| format!("PARSE {e} || {e:?}"))?;
    let graph = output.extract_merged_graph().ok_or("NOGRAPH")?;
    let trees = output.extract_module_trees();
    for t in &graph.skipped_targets {
        let _ = write!(out, "!skipped_target\t");
        esc(&t.root.display().to_string(), out);
        out.push('\t');
        let e = format!("{}", t.error);
        esc_in(&e.chars().take(280).collect::<String>(), out);
        out.push('\n');
    }
    let reports =
        resolve_types_of_trees(&graph, &trees).map_err(|e| format!("TYPES {e} || {e:?}"))?;
    let label = |c: &syn_parser::resolve::unresolved::Cause| {
        format!(
            "{}|{}",
            c.label(),
            format!("{c:?}").split(['(', '{']).next().unwrap().trim()
        )
    };
    for (tree, report) in trees.iter().zip(&reports) {
        for u in tree.unresolved_imports() {
            let _ = write!(
                out,
                "!un_import\t{}\t{}\n",
                uuid_in(&format!("{:?}", u.import)),
                label(&u.cause)
            );
        }
        for u in &report.unresolved {
            let _ = write!(
                out,
                "!un_type\t{}\t{}\t{}\n",
                src_text(&u.source),
                label(&u.cause),
                u.path.join("::").replace(['\n', '\t'], " ")
            );
        }
    }
    for c in graph.macro_calls() {
        let _ = write!(out, "!macro_call\t{}\n", c.path.join("::"));
    }
    for c in graph.foreign_types() {
        let _ = write!(out, "!foreign_type\t{}\n", c.name);
    }
    let db = Db::new(MemStorage::default()).map_err(|e| format!("{e}"))?;
    db.initialize().map_err(|e| format!("{e}"))?;
    create_schema_all(&db).map_err(|e| format!("SCHEMA {e}"))?;
    transform_parsed_graph(&db, graph, &trees).map_err(|e| format!("STORE {e} || {e:?}"))?;
    let q = |s: &str| {
        db.run_script(s, BTreeMap::new(), ScriptMutability::Immutable)
            .map_err(|e| format!("QUERY {s}: {e:?}"))
    };
    let mut summary = String::new();
    for row in q("::relations")?.rows {
        let DataValue::Str(name) = &row[0] else {
            continue;
        };
        if name.contains(':') {
            continue;
        }
        let cols: Vec<String> = q(&format!("::columns {name}"))?
            .rows
            .iter()
            .map(|r| match &r[0] {
                DataValue::Str(s) => s.to_string(),
                _ => String::new(),
            })
            .collect();
        let has_at = cols.iter().any(|c| c == "at");
        let cols: Vec<_> = cols
            .into_iter()
            .filter(|c| c != "at" && c != "embedding")
            .collect();
        let list = cols.join(", ");
        let at = if has_at { " @ 'NOW'" } else { "" };
        let rows = q(&format!("?[{list}] := *{name}{{{list}{at}}}"))?;
        let _ = write!(summary, "{name}={} ", rows.rows.len());
        if SKIP.contains(&name.as_str()) || rows.rows.is_empty() {
            continue;
        }
        let _ = write!(out, "@{name}\t{}\n", rows.headers.join("\t"));
        FULL.store(name == "macro_call", std::sync::atomic::Ordering::Relaxed);
        for r in &rows.rows {
            out.push_str(name);
            for v in r {
                out.push('\t');
                val(v, out);
            }
            out.push('\n');
        }
    }
    Ok(summary)
}
fn uuid_in(t: &str) -> String {
    t.split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .find(|p| p.len() == 36)
        .unwrap_or("")
        .to_string()
}
fn src_text(s: &syn_parser::resolve::unresolved::UnresolvedTypeSource) -> String {
    // the UUID inside the Debug text; type IDs differ by side anyway
    let t = format!("{s:?}");
    let kind = t.split('(').next().unwrap_or("").to_string();
    let id = t
        .split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .find(|p| p.len() == 36)
        .unwrap_or("");
    format!("{kind}:{id}")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out).unwrap();
    let sources = PathBuf::from(std::env::var("HOME").unwrap()).join(".cargo/registry/src");
    let reg = std::fs::read_dir(sources)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut names: Vec<String> = match args.len() {
        3 => std::fs::read_dir(&reg)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        _ => args[3..].to_vec(),
    };
    names.sort();
    let (first, count): (usize, usize) = (args[1].parse().unwrap(), args[2].parse().unwrap());
    std::panic::set_hook(Box::new(|i| {
        let t = format!("{i}");
        eprintln!("PANIC {}", t.replace('\n', " "));
    }));
    for name in names
        .into_iter()
        .skip(first)
        .step_by(args.get(3).map_or(1, |_| 1))
        .take(count)
    {
        let file = out.join(format!("{name}.gz"));
        let done = out.join(format!("{name}.st"));
        if done.exists() {
            continue;
        }
        // Written first, so that an abort leaves a trace.
        std::fs::write(&done, "ABORT").unwrap();
        let dir = if Path::new(&name).is_absolute() {
            PathBuf::from(&name)
        } else {
            reg.join(&name)
        };
        let start = std::time::Instant::now();
        let thread = std::thread::Builder::new()
            .stack_size(512 << 20)
            .spawn(move || {
                let mut text = String::new();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    dump(&dir, &mut text)
                }));
                let r = match r {
                    Ok(r) => r,
                    Err(p) => Err(format!(
                        "PANIC {}",
                        p.downcast_ref::<String>()
                            .cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default()
                    )),
                };
                (r, text)
            })
            .unwrap();
        let (r, text) = thread.join().unwrap();
        let ms = start.elapsed().as_millis();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        if std::env::var("DUMP").is_ok() {
            std::fs::write(&file, &text).unwrap();
        }
        let line = match r {
            Ok(s) => format!("OK\t{hash:016x}\t{s}\t{ms}"),
            Err(e) => format!(
                "ERR\t{hash:016x}\t{}\t{ms}",
                e.replace(['\n', '\t'], " ")
                    .chars()
                    .take(3000)
                    .collect::<String>()
            ),
        };
        std::fs::write(&done, line).unwrap();
    }
}

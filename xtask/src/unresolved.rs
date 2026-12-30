//! `cargo xtask unresolved`: what ploke could not link in a crate, and why.

use std::collections::BTreeMap;
use std::path::Path;

use itertools::Itertools;
use syn_parser::GraphAccess;
use syn_parser::parser::nodes::{CallOutcome, CallPlace, UnreadCause};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::resolve::unresolved::Cause;

use crate::XtaskError;
use crate::compare_rustc::{failed, package_dir, pinned_packages};

/// One thing without a link: a `use`, a type path or a macro call.
struct Gap {
    kind: &'static str,
    cause: &'static str,
    text: String,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let (list, packages): (Vec<_>, Vec<_>) = args.into_iter().partition(|arg| arg == "--list");
    let packages = match packages.is_empty() {
        true => pinned_packages()?,
        false => packages,
    };
    for package in packages {
        // A folder, or a package in Cargo's registry folder.
        let dir = match Path::new(&package) {
            dir if dir.is_dir() => dir.to_path_buf(),
            _ => package_dir(&package)?,
        };
        let (gaps, linked) = gaps(&dir)?;
        if !list.is_empty() {
            for (gap, count) in gaps.iter().map(line).counts().into_iter().sorted() {
                println!("{count:>5} {gap}");
            }
            continue;
        }
        println!("{package}");
        let mut counts: BTreeMap<_, Vec<String>> = BTreeMap::new();
        let causes = gaps.iter().map(|gap| (gap.kind, gap.cause)).counts();
        for ((kind, cause), count) in causes.into_iter().sorted_by_key(|(_, n)| usize::MAX - n) {
            counts
                .entry(kind)
                .or_default()
                .push(format!("{cause} {count}"));
        }
        for (kind, linked) in linked {
            let causes = counts.remove(kind).unwrap_or_default().join(", ");
            println!("  {kind:<7} linked {linked}; not linked: {causes}");
        }
    }
    Ok(())
}

fn line(gap: &Gap) -> String {
    format!("{:<7} {:<14} {}", gap.kind, gap.cause, gap.text)
}

fn gaps(dir: &Path) -> Result<(Vec<Gap>, [(&'static str, usize); 6]), XtaskError> {
    let package = dir.display();
    let mut output = syn_parser::try_run_phases_and_merge(dir).map_err(|e| failed(&package, e))?;
    let graph = output
        .extract_merged_graph()
        .ok_or_else(|| failed(&package, "no graph"))?;

    let skipped = graph.skipped_targets.iter().map(|target| Gap {
        kind: "target",
        cause: "left out",
        text: format!("{}: {}", target.root.display(), target.error),
    });
    let mut gaps: Vec<_> = skipped.collect();
    let (mut imports, mut types) = (0, 0);
    let trees = output.extract_module_trees();
    let targets = trees.len();
    let reports = resolve_types_of_trees(&graph, &trees).map_err(|e| failed(&package, e))?;
    for (tree, report) in trees.iter().zip(reports) {
        let used = tree.pending_imports().len() + tree.pending_exports().len();
        imports += used - tree.unresolved_imports().len();
        for unresolved in tree.unresolved_imports() {
            let import = graph
                .use_statements()
                .iter()
                .find(|import| import.id == unresolved.import)
                .ok_or_else(|| failed(&package, "an import is not in the graph"))?;
            gaps.push(gap("import", &unresolved.cause, &import.source_path));
        }
        types += report.relations.len();
        for unresolved in &report.unresolved {
            gaps.push(gap("type", &unresolved.cause, &unresolved.path));
        }
    }
    let calls = graph.macro_calls().iter();
    let unclear: Vec<_> = calls
        .filter_map(|call| {
            let cause = match call.outcome {
                CallOutcome::Expanded => return None,
                CallOutcome::ExpandedUnsure => "expanded, not sure",
                CallOutcome::ExpandedVersionGuess => "expanded, version is a guess",
                CallOutcome::ExpandedForFirstMount => "expanded, differs between targets",
                CallOutcome::Gap(_) => "not expanded",
            };
            let path = call.path.join("::");
            let text = match call.place {
                CallPlace::Derive { .. } => format!("#[derive({path})]"),
                CallPlace::Attribute { .. } => format!("#[{path}]"),
                CallPlace::Items(_) | CallPlace::Type { .. } => format!("{path}!"),
            };
            let kind = "macro";
            Some(Gap { kind, cause, text })
        })
        .collect();
    let expanded = graph.macro_calls().len() - unclear.len();
    gaps.extend(unclear);
    gaps.extend(graph.foreign_types().iter().map(|node| Gap {
        kind: "extern",
        cause: "type not stored",
        text: node.name.clone(),
    }));
    gaps.extend(graph.unread_items().iter().map(|item| Gap {
        kind: "item",
        cause: match item.cause {
            UnreadCause::Syntax => "syntax not known",
            UnreadCause::NoFile => "module without a file",
        },
        text: item.text.clone(),
    }));
    let linked = [
        ("target", targets),
        ("import", imports),
        ("type", types),
        ("macro", expanded),
        ("extern", 0),
        ("item", 0),
    ];
    Ok((gaps, linked))
}

fn gap(kind: &'static str, cause: &Cause, path: &[String]) -> Gap {
    Gap {
        kind,
        cause: cause.label(),
        text: path.join("::"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_calls_that_are_not_expanded_are_gaps() {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text);
        std::fs::create_dir(folder.path().join("src")).expect("a folder");
        let manifest = "[package]\nname = \"calls\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        write("Cargo.toml", manifest).expect("a file");
        let lib = "macro_rules! m { () => { fn made() {} } }\nm! {}\nabsent! {}\n";
        write("src/lib.rs", lib).expect("a file");
        let (gaps, linked) = gaps(folder.path()).expect("parses");
        let gaps: Vec<_> = gaps.iter().map(|gap| (gap.cause, &*gap.text)).collect();
        assert_eq!(gaps, [("not expanded", "absent!")]);
        assert!(linked.contains(&("macro", 1)));
    }
}

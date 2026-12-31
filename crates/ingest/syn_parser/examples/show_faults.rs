use syn_parser::GraphAccess;
use syn_parser::parse_workspace;
use syn_parser::parser::nodes::GraphNode;
fn record() -> syn_parser::resolve::impls::StdRecord {
    use syn_parser::parser::std_source::{Compiler, StdSource, StdVersion};
    let rustc = std::path::Path::new("rustc");
    let version = StdVersion::ask(rustc, None).unwrap();
    let root = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    let root = std::path::PathBuf::from(String::from_utf8_lossy(&root.stdout).trim());
    let source = StdSource {
        folder: root.join("lib/rustlib/src/rust/library"),
        libraries: root.join("lib/rustlib").join(&version.target).join("lib"),
        compiler: Compiler::ask(rustc, &version).unwrap(),
    };
    syn_parser::resolve::impls::StdRecord::make(
        std::path::Path::new("target/count-calls"),
        &version,
        &source,
    )
    .unwrap()
}
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let root = std::path::Path::new(&dir).canonicalize().unwrap();
    let parsed = parse_workspace(&root, None).unwrap();
    let packages = syn_parser::parser::KnownPackages::default();
    let mut known = Vec::new();
    if std::env::var("REC").is_ok() {
        use syn_parser::resolve::impls::PackageRecords;
        let std = record();
        let mut records =
            PackageRecords::new(&packages, &parsed.crates[0].crate_context, Some(std));
        for package in &parsed.crates {
            known.push(records.known_to(&package.crate_context).unwrap());
        }
    }
    if let Ok(ids) = std::env::var("NAMES") {
        for package in &parsed.crates {
            let graph = package.parser_output.merged_graph.as_ref().unwrap();
            let own = graph
                .functions()
                .iter()
                .map(|n| (format!("{:?}", n.id), n.name().to_string(), n.span));
            let methods = graph
                .impls()
                .iter()
                .flat_map(|n| &n.methods)
                .map(|n| (format!("{:?}", n.id), n.name.clone(), n.span));
            for (id, name, span) in own.chain(methods) {
                if ids.split(",").any(|own| id.contains(own)) {
                    println!("{} {name} {span:?} {id}", graph.file_path.display());
                }
            }
        }
        return;
    }
    for (at, package) in parsed.crates.iter().enumerate() {
        let output = &package.parser_output;
        let graph = output.merged_graph.as_ref().unwrap();
        let start = std::time::Instant::now();
        let (_, code) = syn_parser::resolve::type_resolution_v2::bodies::resolve_with(
            graph,
            &output.module_trees,
            known.get(at),
        )
        .unwrap();
        eprintln!("{:?} {:.1}", graph.file_path, start.elapsed().as_secs_f64());
        for body in &code.bodies {
            if let Some(wanted) = std::env::args().nth(2) {
                let spans = graph
                    .functions()
                    .iter()
                    .map(|n| {
                        (
                            syn_parser::parser::bodies::BodyOwnerId::from(n.id),
                            n.span,
                            n.name().to_string(),
                        )
                    })
                    .chain(graph.impls().iter().flat_map(|n| {
                        n.methods.iter().map(|n| {
                            (
                                syn_parser::parser::bodies::BodyOwnerId::from(n.id),
                                n.span,
                                n.name().to_string(),
                            )
                        })
                    }));
                let span = spans
                    .into_iter()
                    .find(|n| n.0 == body.owner)
                    .map(|n| (n.1.written().map_or(0, |s| s.start), n.2));
                let file = graph
                    .modules()
                    .iter()
                    .filter_map(|m| m.file_path())
                    .collect::<Vec<_>>();
                let _ = &file;
                if let Ok(name) = std::env::var("DUMP") {
                    if span.as_ref().is_some_and(|s| s.1 == name) {
                        for (id, own) in body.code.exprs.iter() {
                            let own: String = format!("{own:?}").chars().take(150).collect();
                            println!(
                                "{id:?} {:?} {own} :: {:?}",
                                body.code.whole(id),
                                body.types.expr(body.code, id)
                            );
                        }
                        for (id, call) in body.code.macro_calls.iter() {
                            println!("CALL {id:?} {call:?}");
                        }
                    }
                    continue;
                }
                for (id, own) in body.code.exprs.iter() {
                    if let ploke_core::Answer::AtLeast(more) = body.types.expr(body.code, id)
                        && more.gaps()[0].label() == wanted
                    {
                        let own: String = format!("{own:?}").chars().take(60).collect();
                        println!(
                            "{}\t{:?}\t{:?}\t{own}\t{:?}",
                            graph.file_path.display(),
                            body.owner,
                            body.code.whole(id),
                            span.as_ref().map(|s| format!(
                                "{} {}",
                                s.1,
                                s.0 + body.code.whole(id).start as usize
                            ))
                        );
                    }
                }
                continue;
            }
            let Some(fault) = body.types.fault() else {
                continue;
            };
            let functions = graph.functions().iter().map(|n| {
                (
                    syn_parser::parser::nodes::AnyNodeId::from(n.id),
                    n.name().to_string(),
                )
            });
            let methods = graph
                .impls()
                .iter()
                .flat_map(|n| &n.methods)
                .map(|n| (n.id.into(), n.name.clone()));
            let id = format!("{:?}", body.owner);
            let hash = id
                .rsplit("Synthetic(")
                .next()
                .unwrap()
                .trim_end_matches(')')
                .to_string();
            let name = functions
                .chain(methods)
                .find(|(id, _)| format!("{id:?}").contains(&hash));
            println!(
                "{}\t{}\t{}\t{fault}",
                graph.file_path.display(),
                name.map(|n| n.1).unwrap_or(id),
                body.code.exprs.iter().count()
            );
        }
    }
}

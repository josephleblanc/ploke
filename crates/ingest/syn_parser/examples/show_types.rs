use ploke_core::Answer;
use std::process::Command;
use syn_parser::GraphAccess;
use syn_parser::parser::nodes::GraphNode;
use syn_parser::resolve::impls::impls_of_trees;
use syn_parser::resolve::type_resolution_v2::bodies::resolve_types_and_bodies;
fn record() -> syn_parser::resolve::impls::StdRecord {
    use syn_parser::parser::std_source::{Compiler, StdSource, StdVersion};
    let rustc = std::path::Path::new("rustc");
    let version = StdVersion::ask(rustc, None).unwrap();
    let root = Command::new("rustc")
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
        std::path::Path::new("target/compare-rustc/std"),
        &version,
        &source,
    )
    .unwrap()
}
// show_types <file.rs> [function]: each program is separated by a line `---`
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if std::path::Path::new(&args[1]).is_dir() {
        let output = syn_parser::try_run_phases_and_merge(std::path::Path::new(&args[1])).unwrap();
        let graph = output.merged_graph.as_ref().unwrap();
        let impls = impls_of_trees(graph, &output.module_trees).unwrap();
        let (_, code) = resolve_types_and_bodies(graph, &output.module_trees).unwrap();
        for body in &code.bodies {
            let all: Vec<_> = body
                .code
                .exprs
                .iter()
                .map(|(id, own)| (id, own, body.types.expr(body.code, id)))
                .collect();
            if !all.iter().any(|(_, _, ty)| matches!(ty, Answer::AtLeast(more) if more.gaps()[0].label() == args[2])) { continue }
            println!("==== {:?}", body.owner);
            for (id, own, ty) in all {
                let place = body.code.whole(id);
                let own: String = format!("{own:?}").chars().take(110).collect();
                match ty {
                    Answer::All(ty) => println!("{place:?} {own} :: {}", impls[0].text(&ty)),
                    Answer::AtLeast(more) => println!(
                        "{place:?} {own} :: {} ??? {:?}",
                        impls[0].text(&more.found),
                        more.gaps()
                    ),
                }
            }
        }
        return;
    }
    let text = std::fs::read_to_string(&args[1]).unwrap();
    for text in text.split("\n---\n") {
        let dir = std::env::temp_dir().join(format!("show-types-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), text).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let said = Command::new("rustc").arg("-vV").output().unwrap();
        let said = String::from_utf8_lossy(&said.stdout).replace('\n', "\\n");
        let info = format!("{{\"outputs\":{{\"1\":{{\"stdout\":\"{said}\"}}}}}}");
        std::fs::write(dir.join("target/.rustc_info.json"), info).unwrap();
        let judged = Command::new("rustc")
            .args([
                "--edition=2021",
                "--crate-type=lib",
                "--emit=metadata",
                "-Awarnings",
            ])
            .arg("--out-dir")
            .args([dir.clone(), dir.join("src/lib.rs")])
            .output()
            .unwrap();
        if !judged.status.success() {
            println!("{}", String::from_utf8_lossy(&judged.stderr));
        }
        let output = syn_parser::try_run_phases_and_merge(&dir).unwrap();
        let graph = output.merged_graph.as_ref().unwrap();
        let known = std::env::var("REC").ok().map(|_| record());
        let impls = match &known {
            Some(known) => syn_parser::resolve::impls::Member::read(
                graph,
                &output.module_trees,
                Default::default(),
            )
            .unwrap()
            .impls_with(&[], known)
            .unwrap(),
            None => impls_of_trees(graph, &output.module_trees).unwrap(),
        };
        let (_, code) = syn_parser::resolve::type_resolution_v2::bodies::resolve_with(
            graph,
            &output.module_trees,
            known.as_ref(),
        )
        .unwrap();
        for body in &code.bodies {
            println!("==== {:?} fault {:?}", body.owner, body.types.fault());
            let functions = graph.functions().iter().map(|n| {
                (
                    syn_parser::parser::bodies::BodyOwnerId::from(n.id),
                    n.name(),
                    n.span,
                )
            });
            let methods = graph.impls().iter().flat_map(|n| {
                n.methods.iter().map(|n| {
                    (
                        syn_parser::parser::bodies::BodyOwnerId::from(n.id),
                        n.name(),
                        n.span,
                    )
                })
            });
            let Some((_, name, span)) = functions.chain(methods).find(|n| body.owner == n.0) else {
                continue;
            };
            if args.len() > 2 && name != args[2] {
                continue;
            }
            let span = span.written().unwrap();
            let own = &text[span.start..span.end];
            for (id, _) in body.code.exprs.iter() {
                let place = body.code.whole(id);
                let what = own
                    .get(place.start as usize..place.end as usize)
                    .unwrap_or("?");
                let what: String = what.split_whitespace().collect::<Vec<_>>().join(" ");
                let what: String = what.chars().take(60).collect();
                let rules: Vec<_> = body
                    .types
                    .rules(body.code, id)
                    .list()
                    .map(|r| r.label())
                    .collect();
                match body.types.expr(body.code, id) {
                    Answer::All(ty) => println!("{what:<60} {} {rules:?}", impls[0].text(&ty)),
                    Answer::AtLeast(more) => println!(
                        "{what:<60} {} ??? {:?}",
                        impls[0].text(&more.found),
                        more.gaps()
                    ),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

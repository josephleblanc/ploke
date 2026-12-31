# puts a list of the bodies with a fault into count_calls.rs, for the throwaway binary only
undef $/; my $t = <STDIN>;
$t =~ s/( *)code\.bodies\.iter\(\)\.for_each\(\|body\| types\.add\(body\)\);\n/$&        if let Ok(file) = std::env::var("FAULTS") {
            use std::io::Write;
            use syn_parser::GraphAccess;
            use syn_parser::parser::nodes::GraphNode;
            let mut out = std::fs::OpenOptions::new().create(true).append(true).open(file).unwrap();
            let mut names: std::collections::HashMap<syn_parser::parser::bodies::BodyOwnerId, String> = std::collections::HashMap::new();
            for n in graph.functions() { names.insert(n.id.into(), n.name().to_string()); }
            for i in graph.impls() { for n in &i.methods { names.insert(n.id.into(), format!("method {}", n.name())); } }
            for i in graph.traits() { for n in &i.methods { names.insert(n.id.into(), format!("trait method {}", n.name())); } }
            for body in &code.bodies {
                if let Some(fault) = body.types.fault() {
                    let id = format!("{:?}", body.owner);
                    writeln!(out, "{}\\t{}\\t{}\\t{fault}", package.crate_context.name, names.get(&body.owner).cloned().unwrap_or(id), body.code.exprs.iter().count()).unwrap();
                }
            }
        }\n/ or die "no place";
print $t;

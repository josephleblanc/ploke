// Throwaway: where closures stand, and what they take from around them.
use std::collections::{BTreeMap, HashMap, HashSet};
use syn_parser::parser::code::{Expr, Origin};
use syn_parser::resolve::type_resolution_v2::bodies::resolve_types_and_bodies;
fn main() {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let mut names: HashMap<String, usize> = HashMap::new();
    for dir in std::env::args().skip(1) {
        let Ok(output) = syn_parser::try_run_phases_and_merge(std::path::Path::new(&dir)) else {
            println!("no {dir}");
            continue;
        };
        let Some(graph) = output.merged_graph.as_ref() else {
            continue;
        };
        let Ok((_, code)) = resolve_types_and_bodies(graph, &output.module_trees) else {
            println!("not {dir}");
            continue;
        };
        for body in &code.bodies {
            let c = body.code;
            let mut home = HashMap::new();
            for (id, own) in c.pats.iter() {
                if let syn_parser::parser::code::Pat::Bind { local, .. } = own {
                    home.insert(*local, c.place_of(id));
                }
            }
            let mut add = |what: &str| *count.entry(what.to_string()).or_default() += 1;
            let mut at: HashMap<_, String> = HashMap::new();
            for (id, own) in c.exprs.iter() {
                let _ = id;
                match own {
                    Expr::Call(call) => {
                        let call = &c[*call];
                        for a in call.args.iter() {
                            let to = match &c[call.callee] {
                                Expr::Path(p) => c[*p]
                                    .names
                                    .last()
                                    .map(|s| c.text(*s).to_string())
                                    .unwrap_or_default(),
                                _ => "value".into(),
                            };
                            at.insert(*a, format!("argument of f(..) {to}"));
                        }
                    }
                    Expr::MethodCall(call) => {
                        let call = &c[*call];
                        for a in call.args.iter() {
                            at.insert(*a, format!("argument of x.f(..) {}", c.text(call.name)));
                        }
                    }
                    Expr::Struct { fields, .. } => {
                        for (_, a) in fields.iter() {
                            at.insert(*a, "field".into());
                        }
                    }
                    Expr::Return(Some(a)) => {
                        at.insert(*a, "return".into());
                    }
                    Expr::Assign { value, .. } => {
                        at.insert(*value, "assigned".into());
                    }
                    Expr::Ref { of, .. } => {
                        at.insert(*of, "behind &".into());
                    }
                    Expr::Match { arms, .. } => {
                        for arm in arms.iter() {
                            at.insert(arm.body, "arm".into());
                        }
                    }
                    _ => {}
                }
            }
            for (_, own) in c.locals.iter() {
                if let Origin::Value(v) = own.from {
                    at.entry(v).or_insert("let".into());
                }
            }
            for (id, own) in c.exprs.iter() {
                let Expr::Closure(own) = own else {
                    if let Expr::Block(syn_parser::parser::code::BlockKind::Async { is_move }, _) =
                        own
                    {
                        add("async blocks");
                        if *is_move {
                            add("async move blocks");
                        }
                    }
                    continue;
                };
                add("closures");
                if own.is_async {
                    add("async closures");
                }
                if own.is_move {
                    add("move");
                }
                if own.params.is_empty() {
                    add("without parameters");
                }
                let written = own.params.iter().filter(|p| p.ty.is_some()).count();
                if written > 0 {
                    add("a parameter has a written type");
                }
                if !own.params.is_empty() && written == own.params.len() {
                    add("all parameters have a written type");
                }
                if own.output.is_some() {
                    add("written result");
                }
                let place = at
                    .get(&id)
                    .cloned()
                    .unwrap_or("elsewhere (end of a block and so on)".into());
                match place.rsplit_once(") ") {
                    Some((what, name)) => {
                        add(&format!("at: {what})"));
                        *names.entry(name.to_string()).or_default() += 1;
                    }
                    None => add(&format!("at: {place}")),
                }
                let whole = c.whole(id);
                let inside = |p: syn_parser::parser::bodies::BodyPlace| {
                    p.start >= whole.start && p.end <= whole.end
                };
                let mut taken = HashSet::new();
                for (path, local) in &body.locals {
                    if inside(c.place_of(*path)) && !inside(home[local]) {
                        taken.insert(*local);
                    }
                }
                add(&format!("takes {} names from around", taken.len().min(4)));
            }
        }
    }
    for (what, n) in count {
        println!("{n:7} {what}");
    }
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_by_key(|x| (std::cmp::Reverse(x.1), x.0.clone()));
    let all: usize = names.iter().map(|x| x.1).sum();
    println!("callees {all}: {:?}", &names[..names.len().min(60)]);
}

//! `cargo xtask with-std count-calls --std`: what is known of the calls in the code of the standard library itself.

mod compared;
mod reached;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ploke_core::Answer;
use syn_parser::parser::bodies::{BodyOwnerId, UseKind};
use syn_parser::parser::code::Expanded;
use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::std_source::{StdSource, StdVersion};
use syn_parser::resolve::impls::{StdRecord, Ty};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, CodeReport, How, resolve_types_and_bodies,
};

use self::compared::Written;
use self::reached::Reached;
use super::packages::{Calls, text};
use crate::XtaskError;
use crate::compare_rustc::bodies::{Library, Texts};
use crate::compare_rustc::failed;

/// With `judge` the steps are compared with those of rustc.
pub fn run(judge: bool) -> Result<(), XtaskError> {
    let rustc = Path::new("rustc");
    let error = |e: &dyn std::fmt::Display| failed("the standard library", e);
    let version = StdVersion::ask(rustc, None).map_err(|e| error(&e))?;
    let folder = std::env::var_os("PLOKE_RUST_LIBRARY").map(PathBuf::from);
    let source = StdSource::of_toolchain(rustc, &version, folder).map_err(|e| error(&e))?;
    let names = source.packages().map_err(|e| error(&e))?;
    let packages = names.iter().map(|name| source.read(name));
    let packages: Result<Vec<_>, _> = packages.map(|of| of.map(|of| of.output)).collect();
    let mut packages = packages.map_err(|e| error(&e))?;

    StdRecord::add_to_itself(&version, &mut packages).map_err(|e| error(&e))?;
    let mut reached = Reached::default();
    let mut record = None;
    let (mut written, mut texts) = (Vec::new(), Texts::default());
    for (name, output) in names.iter().zip(&packages) {
        let graph = output.merged_graph.as_ref();
        let graph = graph.ok_or_else(|| failed(name, "no graph"))?;
        let found = resolve_types_and_bodies(graph, &output.module_trees);
        let (_, code) = found.map_err(|e| failed(name, e))?;
        let mut calls = Calls::default();
        calls.add(&code, graph, name, None);
        calls.print(&format!("in `{name}`"));

        let mut macros: BTreeMap<String, usize> = BTreeMap::new();
        for code in &graph.graph.codes {
            for (_, call) in code.macro_calls.iter() {
                if let Expanded::Not(why) = call.made {
                    let last = code[call.path].names.last();
                    let last = last.map_or("", |name| code.text(*name));
                    *macros.entry(format!("{last}! {why:?}")).or_default() += 1;
                }
            }
        }
        let used = graph.crate_context.as_ref().map(|context| &context.used);
        let used = used.and_then(|used| used.std.as_ref());
        let own = used.ok_or_else(|| failed(name, "no record"))?;
        let own = record.get_or_insert_with(|| own.record.clone());
        reached.add(&code, own);
        let library = Library::read(Path::new("/"), graph, &output.module_trees)?;
        let items = code.bodies.iter().map(|body| body.owner);
        written.extend(items.filter_map(|owner| {
            let (file, lines) = library.lines_of(owner.into(), &mut texts)?;
            let item = own.item_of(owner)?;
            Some(Written { item, file, lines })
        }));
        Steps::of(&code, graph).print(name);
        println!("macro calls that are not expanded:");
        super::packages::print(&macros);
    }
    let Some(record) = &record else {
        return Err(failed("the standard library", "no packages"));
    };
    reached.print(record);
    match judge {
        true => {
            let rustc = compared::mir_of(&names)?;
            compared::compare(&written, &reached.steps, record, &rustc)
        }
        false => Ok(()),
    }
}

/// What is known of one step of a function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Known,
    /// Only the caller knows, by its types or by what it hands over.
    Asks,
    /// A `T` or a `dyn` is dropped.
    Dropped,
    /// A `dyn` or a pointer to a function.
    Erased,
    Open,
}

/// The steps in the code of one package: what is called, also where nobody has written a call.
#[derive(Default)]
struct Steps {
    steps: BTreeMap<(&'static str, Step), usize>,
    /// Each function counts once, by the worst of its steps.
    functions: BTreeMap<Step, usize>,
    causes: BTreeMap<String, usize>,
    examples: BTreeMap<String, Vec<String>>,
}

/// The cause of a drop of which only the type is known, and not what has become that type.
const DROPPED: &str = "what is dropped is not in the type";

impl Steps {
    fn of(code: &CodeReport<'_>, graph: &ParsedCodeGraph) -> Self {
        let mut all = Self::default();
        for body in &code.bodies {
            let mut worst = Step::Known;
            let mut add = |kind: &'static str, step: Step| {
                worst = worst.max(step);
                *all.steps.entry((kind, step)).or_default() += 1;
            };
            for one in &body.uses {
                let kind = match one.kind {
                    UseKind::Call => "f()",
                    UseKind::MethodCall => "x.name()",
                    UseKind::Operator => "operator",
                    UseKind::Deref => "deref",
                    UseKind::Drop => "drop",
                    UseKind::MacroCall => "macro call",
                    UseKind::Value
                    | UseKind::Literal
                    | UseKind::Pattern
                    | UseKind::Type
                    | UseKind::Impl => continue,
                };
                let step = match &one.leads {
                    Answer::All(leads) if leads.iter().any(|own| own.how == How::AnyImpl) => {
                        Step::Asks
                    }
                    Answer::All(_) => Step::Known,
                    // The calls of values are counted below.
                    Answer::AtLeast(some) if some.gaps() == [BodyCause::OfValue] => continue,
                    // `Result<T, E>` has two of them.
                    Answer::AtLeast(some)
                        if some.gaps().iter().all(
                            |gap| matches!(gap, BodyCause::Doubt(text) if text == DROPPED),
                        ) =>
                    {
                        Step::Dropped
                    }
                    Answer::AtLeast(some) => {
                        let cause = &some.gaps()[0];
                        let text = text(cause).unwrap_or_else(|| cause.label().to_string());
                        let text = format!("{kind}: {text}");
                        let examples = all.examples.entry(text.clone()).or_default();
                        if examples.len() < 400 {
                            let node = graph.find_node_unique(body.owner.into());
                            let name = node.map_or("?", |node| node.name());
                            let path = one.path.join("::");
                            examples.push(format!("{name}\t{path}\t{:?}", one.place));
                        }
                        *all.causes.entry(text).or_default() += 1;
                        Step::Open
                    }
                };
                add(kind, step);
            }
            for (_, call) in body.types.value_calls() {
                let step = match call.map(|call| call.by) {
                    Ok(Ty::Code(_)) => Step::Known,
                    Ok(Ty::Object(_) | Ty::Function { .. }) => Step::Erased,
                    Ok(_) => Step::Asks,
                    Err(_) => Step::Open,
                };
                add("call of a value", step);
            }
            let is_function = matches!(
                body.owner,
                BodyOwnerId::Function(_) | BodyOwnerId::Method(_)
            );
            if is_function {
                *all.functions.entry(worst).or_default() += 1;
            }
        }
        all
    }

    fn print(&self, name: &str) {
        println!("steps in `{name}`:");
        for ((kind, step), count) in &self.steps {
            println!("step\t{kind}\t{step:?}\t{count}");
        }
        let all: usize = self.functions.values().sum();
        for (step, count) in &self.functions {
            let share = *count as f64 * 100.0 / all as f64;
            println!("functions\t{step:?}\t{count} of {all} ({share:.1}%)");
        }
        super::packages::print(&self.causes);
        for (cause, examples) in &self.examples {
            let step = examples.len().div_ceil(5);
            for example in examples.iter().step_by(step) {
                println!("example\t{name}\t{cause}\t{example}");
            }
        }
    }
}

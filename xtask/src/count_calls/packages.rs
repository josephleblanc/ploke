//! `cargo xtask count-calls <dir> --packages <library>`: what the records of other packages settle. `library` is the source of
//! the standard library.
//!
//! First how many names in the signatures of the packages lead into another one, then the method calls of the code itself,
//! without the records and with them.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use itertools::Itertools;
use ploke_core::Answer;
use syn_parser::parse_workspace;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::{KnownPackages, Unrecorded};
use syn_parser::resolve::impls::{NoRecord, PackageRecords, StdRecord};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, CodeReport, TypeGap, resolve_with,
};

use super::Types;
use crate::XtaskError;
use crate::compare_rustc::{failed, source_in};

/// The causes that are listed.
const MOST_CAUSES: usize = 40;

#[derive(Default)]
struct Calls {
    all: usize,
    complete: usize,
    types: Types,
    /// The doubts, with the names that they are about.
    causes: BTreeMap<String, usize>,
    /// Code with types that contradict each other. Code that compiles has none of these, so each is a fault of ours.
    faults: Vec<String>,
}

impl Calls {
    fn add(&mut self, code: &CodeReport<'_>, graph: &ParsedCodeGraph, package: &str) {
        code.bodies.iter().for_each(|body| self.types.add(body));
        for body in &code.bodies {
            if let Some(fault) = body.types.fault() {
                let node = graph.find_node_unique(body.owner.into());
                let name = node.map_or("in an impl or trait", |node| node.name());
                let count = body.code.exprs.iter().count();
                self.faults
                    .push(format!("{package}\t{name}\t{count}\t{fault}"));
            }
        }
        let uses = code.bodies.iter().flat_map(|body| &body.uses);
        for one in uses.filter(|one| one.kind == UseKind::MethodCall) {
            self.all += 1;
            let because = match &one.leads {
                Answer::All(_) => {
                    self.complete += 1;
                    continue;
                }
                Answer::AtLeast(partial) => partial.gaps(),
            };
            // The first one: all of them would count a call more than once.
            let text = match &because[0] {
                // Code that compiles has none of these, so each is a fault of ours.
                BodyCause::NoSuchItem => Some(format!(
                    "NOTHING FITS: {} at {:?}",
                    one.path.join("."),
                    one.place
                )),
                cause => text(cause),
            };
            if let Some(text) = text {
                *self.causes.entry(text).or_default() += 1;
            }
        }
    }

    fn print(&self, name: &str) {
        let Self {
            all,
            complete,
            types,
            causes,
            faults,
        } = self;
        let share = *complete as f64 * 100.0 / (*all).max(1) as f64;
        println!("\nmethod calls {name}: {all}, complete {complete} ({share:.1}%)");
        types.print();
        // What its macros make has the same names everywhere, so it shows whether names are followed.
        let of_tracing = causes.iter().filter(|(text, _)| text.contains("tracing"));
        let of_tracing: usize = of_tracing.map(|(_, count)| count).sum();
        println!("open because of something in `tracing`: {of_tracing}");
        println!("the doubts by name:");
        print(causes);
        let nothing = causes
            .iter()
            .filter(|(text, _)| text.starts_with("NOTHING"));
        nothing.for_each(|(text, count)| println!("{count:>9}  {text}"));
        println!(
            "code with types that contradict each other: {}",
            faults.len()
        );
        faults.iter().for_each(|fault| println!("fault\t{fault}"));
    }
}

fn text(cause: &BodyCause) -> Option<String> {
    match cause {
        BodyCause::NoType(gap) => match &**gap {
            TypeGap::Doubt(text) => Some(format!("no type: {text}")),
            _ => None,
        },
        BodyCause::Doubt(text) => Some(text.clone()),
        _ => None,
    }
}

fn print(counts: &BTreeMap<String, usize>) {
    let sorted = counts
        .iter()
        .sorted_by_key(|(name, count)| (usize::MAX - **count, *name));
    for (name, count) in sorted.take(MOST_CAUSES) {
        println!("{count:>9}  {}", name.chars().take(150).collect::<String>());
    }
}

pub fn run(dir: &str, library: &str) -> Result<(), XtaskError> {
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let parsed = parse_workspace(&root, None).map_err(|e| failed(dir, e))?;
    let (version, source) = source_in(Path::new(library))?;
    let folder = Path::new("target/count-calls");
    // Made anew each time: one that is there can come from another state of the reader.
    let std = StdRecord::make(folder, &version, &source);
    let std = std.map_err(|e| failed(library, e))?;

    let start = Instant::now();
    let packages = KnownPackages::default();
    let context = &parsed
        .crates
        .first()
        .ok_or_else(|| failed(dir, "no package"))?;
    let mut records = PackageRecords::new(&packages, &context.crate_context, Some(std));
    let mut known = Vec::new();
    for package in &parsed.crates {
        let context = &package.crate_context;
        let graph = package.parser_output.merged_graph.as_ref();
        let of = records.known_to(graph.ok_or_else(|| failed(&context.name, "no graph"))?);
        known.push(of.map_err(|e| failed(&context.name, e))?);
    }
    println!("records made in {:.1} s", start.elapsed().as_secs_f64());

    let (mut made, mut found) = (0, 0);
    let mut open: BTreeMap<String, usize> = BTreeMap::new();
    let mut places: BTreeMap<&String, Vec<&str>> = BTreeMap::new();
    for (package, count, missed) in records.counts() {
        made += 1;
        found += count;
        for (name, count) in missed {
            *open.entry(name.clone()).or_default() += count;
            places.entry(name).or_default().push(package);
        }
    }
    let missed: usize = open.values().sum();
    println!("{made} records: {found} names of others found, {missed} places not known");
    let open = open.into_iter().map(|(name, count)| {
        let packages = places[&name].iter().unique().take(3).join(" ");
        (format!("{name} in {packages}"), count)
    });
    print(&open.collect());
    let names = records.counts().map(|(package, ..)| package).counts();
    let twice = names.iter().filter(|(_, count)| **count > 1);
    let twice: Vec<_> = twice
        .sorted()
        .map(|(name, count)| format!("{name} {count}"))
        .collect();
    println!(
        "{} packages have several records: {}",
        twice.len(),
        twice.join(", ")
    );
    // Many are optional, or for another system, and nobody can use those.
    let own: Vec<_> = parsed
        .crates
        .iter()
        .map(|own| &own.crate_context.name)
        .collect();
    let missing = records.missing().map(|NoRecord { from, name, why }| {
        let is_own = own.contains(&from);
        match why {
            Unrecorded::Refused(why) => ((is_own, why.replace('\n', " ")), name),
            why => ((is_own, format!("{why:?}")), name),
        }
    });
    for ((is_own, why), names) in &missing.into_group_map() {
        let names = names.iter().unique().take(MOST_CAUSES).join(" ");
        let from = if *is_own { "own code" } else { "others" };
        println!("without a record, named by {from}, {why}: {names}");
    }

    let (mut before, mut after) = (Calls::default(), Calls::default());
    for (package, known) in parsed.crates.iter().zip(&known) {
        let output = &package.parser_output;
        let name = &package.crate_context.name;
        let graph = output.merged_graph.as_ref();
        let graph = graph.ok_or_else(|| failed(name, "no graph"))?;
        for (known, calls) in [(None, &mut before), (Some(known), &mut after)] {
            let found = resolve_with(graph, &output.module_trees, known);
            let (_, code) = found.map_err(|e| failed(name, e))?;
            calls.add(&code, graph, name);
        }
    }
    before.print("without the records");
    after.print("with them");
    Ok(())
}

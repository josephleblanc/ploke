//! `cargo xtask with-std count-calls <dir> --packages`: what the records of other packages settle.
//!
//! First how many names in the signatures of the packages lead into another one, then the method calls of the code itself,
//! without the records and with them.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use itertools::Itertools;
use ploke_core::Answer;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::std_source::StdRecords;
use syn_parser::parser::{KnownPackages, Unrecorded};
use syn_parser::resolve::impls::{NoRecord, PackageRecords, RecordFolders, Ty};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, CodeReport, TypeGap, resolve_types_and_bodies,
};
use syn_parser::{ParseWorkspaceConfig, ParsedCrate, parse_workspace_with_packages};

use super::{Causes, Told, Types};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::scripts::Scripts;
use crate::std_record::known_packages;

/// The causes that are listed.
const MOST_CAUSES: usize = 40;

/// The folder that keeps the records of downloads. Without it, all are made each time.
const FOLDER: &str = "PLOKE_XTASK_PACKAGES";

#[derive(Default)]
pub(super) struct Calls {
    all: usize,
    complete: usize,
    types: Types,
    /// How many conversions forget a type and say which, by what is left.
    erased: BTreeMap<&'static str, usize>,
    /// Why it is not known of others whether they do.
    unclear: BTreeMap<String, usize>,
    /// The calls whose code a value holds, by what the value is.
    by_value: BTreeMap<String, usize>,
    /// The doubts, with the names that they are about.
    causes: BTreeMap<String, usize>,
    /// Code with types that contradict each other. Code that compiles has none of these, so each is a fault of ours.
    faults: Vec<String>,
}

impl Calls {
    fn of(
        packages: &[ParsedCrate],
        root: &Path,
        mut told: Option<(&mut Causes, &mut Causes)>,
    ) -> Result<Self, XtaskError> {
        let mut calls = Self::default();
        for package in packages {
            let output = &package.parser_output;
            let name = &package.crate_context.name;
            let graph = output.merged_graph.as_ref();
            let graph = graph.ok_or_else(|| failed(name, "no graph"))?;
            let found = resolve_types_and_bodies(graph, &output.module_trees);
            let (_, code) = found.map_err(|e| failed(name, e))?;
            let mut told = told
                .as_mut()
                .map(|(calls, erased)| Told::new(root, graph, &output.module_trees, calls, erased));
            calls.add(&code, graph, name, told.as_mut());
        }
        Ok(calls)
    }

    pub(super) fn add(
        &mut self,
        code: &CodeReport<'_>,
        graph: &ParsedCodeGraph,
        package: &str,
        told: Option<&mut Told<'_>>,
    ) {
        code.bodies.iter().for_each(|body| self.types.add(body));
        if let Some(told) = told {
            code.bodies.iter().for_each(|body| told.add(package, body));
        }
        for body in &code.bodies {
            for (_, types) in body.types.erased() {
                match types.map(|types| types.to) {
                    Ok(Ty::Object(_)) => *self.erased.entry("dyn").or_default() += 1,
                    Ok(_) => *self.erased.entry("fn").or_default() += 1,
                    Err(TypeGap::Doubt(text)) => {
                        *self.unclear.entry(text.clone()).or_default() += 1;
                    }
                    Err(gap) => *self.unclear.entry(gap.label().to_string()).or_default() += 1,
                }
            }
            for (_, call) in body.types.value_calls() {
                let by = match call {
                    Ok(call) => {
                        let by = match call.by {
                            Ty::Code(_) => "a closure or function of the same code",
                            Ty::Object(_) => "a dyn",
                            Ty::Function { .. } => "a fn pointer",
                            _ => "what the caller says",
                        };
                        let what = call.method.map_or("f()", |_| "x.name()");
                        format!("{what}: {by}")
                    }
                    Err(TypeGap::Doubt(text)) => format!("f(): not known: {text}"),
                    Err(gap) => format!("f(): not known: {}", gap.label()),
                };
                *self.by_value.entry(by).or_default() += 1;
            }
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

    pub(super) fn print(&self, name: &str) {
        let Self {
            all,
            complete,
            types,
            erased,
            unclear,
            by_value,
            causes,
            faults,
        } = self;
        let share = *complete as f64 * 100.0 / (*all).max(1) as f64;
        println!("\nmethod calls {name}: {all}, complete {complete} ({share:.1}%)");
        types.print();
        let known = erased
            .iter()
            .map(|(to, count)| format!("{count} to a {to}"));
        println!(
            "conversions that forget a type: {}, not known whether: {}",
            known.format(", "),
            unclear.values().sum::<usize>()
        );
        print(unclear);
        println!("calls whose code a value holds:");
        print(by_value);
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

pub(super) fn text(cause: &BodyCause) -> Option<String> {
    match cause {
        BodyCause::NoType(gap) => match &**gap {
            TypeGap::Doubt(text) => Some(format!("no type: {text}")),
            _ => None,
        },
        BodyCause::Doubt(text) => Some(text.clone()),
        _ => None,
    }
}

pub(super) fn print(counts: &BTreeMap<String, usize>) {
    let sorted = counts
        .iter()
        .sorted_by_key(|(name, count)| (usize::MAX - **count, *name));
    for (name, count) in sorted.take(MOST_CAUSES) {
        println!("{count:>9}  {}", name.chars().take(150).collect::<String>());
    }
}

pub fn run(dir: &str, causes: bool) -> Result<(), XtaskError> {
    let root = Path::new(dir).canonicalize().map_err(|e| failed(dir, e))?;
    let config = ParseWorkspaceConfig::default();
    let parsed = parse_workspace_with_packages(&root, &config, known_packages()?);
    let mut parsed = parsed.map_err(|e| failed(dir, e))?;
    let before = Calls::of(&parsed.crates, &root, None)?;

    let start = Instant::now();
    let packages = KnownPackages::default();
    let context = &parsed
        .crates
        .first()
        .ok_or_else(|| failed(dir, "no package"))?;
    let mut records = PackageRecords::new(&packages, &context.crate_context);
    if let Some(folder) = std::env::var_os(FOLDER) {
        let std = StdRecords::of_user().ok_or_else(|| failed("HOME", "not set"))?;
        let folders = RecordFolders {
            std: std.folder().to_path_buf(),
            packages: folder.into(),
            unbuilt: None,
        };
        let this = std::env::current_exe().map_err(|e| failed("xtask", e))?;
        folders
            .make_by(&this, std::slice::from_ref(&root))
            .map_err(|e| failed(dir, e))?;
        println!("process done in {:.1} s", start.elapsed().as_secs_f64());
        records = records.with_files(folders.packages, &context.crate_context);
    }
    if std::env::var_os("PLOKE_XTASK_TOGETHER").is_some() {
        let graphs = parsed.crates.iter_mut();
        let graphs = graphs.filter_map(|of| of.parser_output.merged_graph.as_mut());
        let added = records.add_to_members(&mut graphs.collect::<Vec<_>>());
        added.map_err(|e| failed(dir, e))?;
        println!(
            "for members together in {:.1} s",
            start.elapsed().as_secs_f64()
        );
        println!("{} records", records.counts().count());
        records.missing().for_each(|one| println!("{one:?}"));
        return Ok(());
    }
    for package in &mut parsed.crates {
        let name = &package.crate_context.name;
        let graph = package.parser_output.merged_graph.as_mut();
        let added = records.add_to(graph.ok_or_else(|| failed(name, "no graph"))?);
        added.map_err(|e| failed(name, e))?;
    }
    print!(
        "{}",
        Scripts::of(&parsed, records.script_problems()).text(&root)
    );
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

    before.print("without the records");
    // Where each type that is not known was born, if that is asked for.
    let (mut open, mut erased) = (Causes::default(), Causes::default());
    let told = causes.then_some((&mut open, &mut erased));
    let after = Calls::of(&parsed.crates, &root, told)?;
    after.print("with them");
    if causes {
        open.print("open `x.name()` by root cause, with the records");
        erased.print("conversions and calls of a value whose type is not known, by root cause, with the records");
    }
    Ok(())
}

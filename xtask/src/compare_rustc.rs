//! `cargo xtask compare-rustc`: which items of a crate ploke has, compared with rustc.
//!
//! What rustc sees was saved once for each pinned crate, after macro expansion and `cfg`, with the
//! package's default features. `--record` makes the saved lists. Comparing compiles nothing, but a package with a
//! build script is checked once by Cargo, in `target/compare-rustc`: ploke reads what the script told Cargo.
//!
//! `--members` compares the packages of this workspace instead, each with the features of its build, and `--between` their
//! code.
//!
//! Imports are not compared. Neither are items inside function bodies, which ploke does not store. Those in the
//! block of a const or static are.

mod asked;
#[cfg(feature = "body_uses")]
mod between;
pub(crate) mod bodies;
mod calls;
mod derived;
mod impls;
mod inside;
mod links;
#[cfg(feature = "body_uses")]
mod made;
mod members;
mod methods;
pub mod reach;
mod recorded;
mod rules;
mod shape;
mod shapes;
mod signatures;
mod standard;
mod typed;
mod types;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::BufReader;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Instant;

use itertools::Itertools;
use quote::ToTokens;
use syn_parser::discovery::TargetKind;
use syn_parser::error::SynParserError;
use syn_parser::parse_crate_with_packages;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, AnyTypeId, AsAnyNodeId, AssocConstNode, AssocTypeNode, FunctionNode, GraphNode,
    ImportKind, ItemSpan, MethodNode, ModuleNode, ModuleNodeId, OrdinaryTypeUseId, TypeDefNode,
};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::parser::type_nodes::Bound;
use syn_parser::parser::types::TypeNode;
use syn_parser::parser::{KnownPackages, ParsedCodeGraph};
use syn_parser::resolve::impls::{Impls, Member, OutsideLinks, PackageRecords};
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::resolve::type_resolution_v2::bodies::TypeGap;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

use crate::error::XtaskError;
use crate::std_record::known_packages;
use links::{Links, Name};
use signatures::{Printer, signature};

const SAVED: &str = "tests/rustc_items";
/// Ends the line of an item that a built-in derive wrote. ploke leaves out the traits `StructuralPartialEq` and
/// `TrivialClone` and the hidden method of `Eq`, which only the compiler uses.
const DERIVED: &str = " (derived)";

/// How often each item occurs. An item is its kind and path, such as `fn crate::a::b`, and then its signature.
type Items = BTreeMap<String, usize>;

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let mut args = args.iter().map(String::as_str).collect_vec();
    // `--bodies --records ..`: ploke also reads the packages that these use.
    let records = matches!(
        args[..],
        [
            "--bodies" | "--types" | "--methods" | "--made",
            "--records",
            ..
        ]
    );
    if records {
        args.remove(1);
    }
    match args[..] {
        [] => compare_all(),
        ["--record", ref packages @ ..] if !packages.is_empty() => {
            packages.iter().try_for_each(|package| record(package))
        }
        ["--list", package] => list_differences(package),
        ["--signatures", ref packages @ ..] => list_signatures(packages),
        ["--links", ref packages @ ..] => list_links(packages),
        ["--bodies", ref packages @ ..] => list_bodies(packages, records),
        ["--calls"] => calls::compare(false),
        ["--calls", "--tests"] => calls::compare(true),
        #[cfg(feature = "body_uses")]
        ["--made", ref packages @ ..] => list_made(packages, records),
        #[cfg(not(feature = "body_uses"))]
        ["--made" | "--between", ..] => Err(without_code()),
        ["--derived", ref packages @ ..] => derived::compare(&chosen(packages)?),
        ["--record-bodies", ref packages @ ..] => {
            let packages = chosen(packages)?;
            packages
                .iter()
                .try_for_each(|package| record_bodies(package))
        }
        ["--types", ref packages @ ..] => list_types(packages, records),
        ["--record-types", ref packages @ ..] => {
            let packages = chosen(packages)?;
            packages
                .iter()
                .try_for_each(|package| record_types(package))
        }
        ["--members"] => members::compare(),
        ["--recorded", ref members @ ..] => recorded::compare(members),
        ["--rules"] => rules::compare(),
        #[cfg(feature = "body_uses")]
        ["--between", ref packages @ ..] => between::compare(packages),
        ["--record-reach"] => reach::record(),
        ["--std", library] => standard::run(library),
        ["--impls", ref packages @ ..] => list_impls(packages),
        ["--methods", ref packages @ ..] => list_methods(packages, records),
        ["--inside", "--newer", ..] => {
            impls::IS_NEWER.store(true, Ordering::Relaxed);
            let rest = args.iter().filter(|arg| **arg != "--newer");
            run(rest.map(ToString::to_string).collect())
        }

        ["--inside", "--seeds", seeds, ref packages @ ..] => list_inside(seeds, packages),
        ["--inside", ref packages @ ..] => list_inside(SEEDS, packages),
        ["--shapes", "--newer", ref seeds @ ..] => {
            impls::IS_NEWER.store(true, Ordering::Relaxed);
            list_shapes(seeds)
        }
        ["--shapes", ref seeds @ ..] => list_shapes(seeds),
        _ => Err(XtaskError::new(
            "Usage: cargo xtask [with-std] compare-rustc [--list <name-version> | --signatures [<name-version>...] | --links [<name-version>...] | --bodies [--records] [<name-version>...] | --made [--records] [<name-version>...] | --derived [<name-version>...] | --impls [<name-version>...] | --methods [--records] [<name-version>...] | --inside [--newer] [--seeds 1,2,3] [<name-version>...] | --shapes [--newer] [<seed>...] | --calls [--tests] | --members | --recorded [<member>...] | --rules | --between [<member>...] | --std <library> | --types [--records] [<name-version>...] | --record-types [<name-version>...] | --record-reach | --record <name-version>... | --record-bodies [<name-version>...]]",
        )),
    }
}

/// The packages with a saved list.
pub fn pinned_packages() -> Result<Vec<String>, XtaskError> {
    let mut packages: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(SAVED).map_err(|e| failed(SAVED, e))? {
        let path = entry.map_err(|e| failed(SAVED, e))?.path();
        packages.extend(
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned()),
        );
    }
    packages.sort();
    Ok(packages)
}

fn compare_all() -> Result<(), XtaskError> {
    println!(
        "{:<20} {:>6} {:>6} {:>8} {:>8} {:>6} {:>8}",
        "crate", "rustc", "ploke", "derived", "missing", "extra", "differs"
    );
    for package in pinned_packages()? {
        let (rustc, ploke) = (
            saved_items(&package)?,
            ploke_items(&built_package(&package)?)?,
        );
        let differs = differing(&rustc, &ploke).len();
        let (rustc, ploke) = (by_name(&rustc), by_name(&ploke));
        let (derived, missing): (Vec<_>, Vec<_>) = minus(&rustc, &ploke)
            .into_iter()
            .partition(|(item, _)| item.ends_with(DERIVED));
        let count = |items: &mut dyn Iterator<Item = &usize>| items.sum::<usize>();
        println!(
            "{package:<20} {:>6} {:>6} {:>8} {:>8} {:>6} {differs:>8}",
            count(&mut rustc.values()),
            count(&mut ploke.values()),
            count(&mut derived.iter().map(|(_, n)| n)),
            count(&mut missing.iter().map(|(_, n)| n)),
            count(&mut minus(&ploke, &rustc).values()),
        );
    }
    Ok(())
}

fn list_differences(package: &str) -> Result<(), XtaskError> {
    let (rustc, ploke) = (
        saved_items(package)?,
        ploke_items(&built_package(package)?)?,
    );
    let (rustc, ploke) = (by_name(&rustc), by_name(&ploke));
    for (sign, items) in [
        ("missing", minus(&rustc, &ploke)),
        ("extra", minus(&ploke, &rustc)),
    ] {
        for (item, count) in items {
            println!("{sign} {count} {item}");
        }
    }
    Ok(())
}

fn chosen(packages: &[&str]) -> Result<Vec<String>, XtaskError> {
    match packages {
        [] => pinned_packages(),
        some => Ok(some.iter().map(|package| package.to_string()).collect()),
    }
}

/// Prints each import and path whose definition is not the one that rustc finds, and at the end the counts.
fn list_links(packages: &[&str]) -> Result<(), XtaskError> {
    let mut counts = Vec::new();
    for package in chosen(packages)? {
        let (_, ploke) = ploke_package(&built_package(&package)?)?;
        let found = links::compare(&links::saved(&package)?, &ploke);
        let show = |name: &Name| match name {
            Name::Import { module, name } => format!("use\t{module}\t{name}"),
            Name::Path { item, path } => format!("path\t{item}\t{path}"),
        };
        let all = |targets: &std::collections::BTreeSet<String>| targets.iter().join(" | ");
        for (name, rustc, ploke) in &found.wrong {
            println!(
                "{package}\twrong\t{}\t{}\t{}",
                show(name),
                all(rustc),
                all(ploke)
            );
        }
        for (sign, names) in [("missing", &found.missing), ("unseen", &found.unseen)] {
            for (name, rustc) in names {
                println!("{package}\t{sign}\t{}\t{}\t-", show(name), all(rustc));
            }
        }
        counts.push(format!(
            "{package:<20} {:>6} {:>8} {:>8} {:>8} {:>6}",
            found.same,
            found.outside,
            found.unseen.len(),
            found.missing.len(),
            found.wrong.len()
        ));
    }
    eprintln!(
        "{:<20} {:>6} {:>8} {:>8} {:>8} {:>6}",
        "crate", "same", "outside", "unseen", "missing", "wrong"
    );
    counts.iter().for_each(|line| eprintln!("{line}"));
    Ok(())
}

fn without_code() -> XtaskError {
    XtaskError::new("code is only read with the feature `body_uses`, which is on by default")
}

/// Prints each path in code that ploke links wrongly or not at all, and at the end the counts.
fn list_bodies(packages: &[&str], records: bool) -> Result<(), XtaskError> {
    if !cfg!(feature = "body_uses") {
        return Err(without_code());
    }
    let mut counts = Vec::new();
    for package in chosen(packages)? {
        // Without packages that only tests use: they can turn on features, and rustc was not asked with those.
        let work = tempfile::tempdir().map_err(|e| failed(&package, e))?;
        let copy = copy_package(&package, work.path())?;
        name_compiler(&copy)?;
        let ploke = with_records(&copy, records)?;
        let found = bodies::compare(&bodies::saved(&package)?, &ploke.said, &ploke.calls);
        for ((file, place), ploke) in &found.unknown {
            println!("{package}\tunknown\t{file}:{place}\t-\t{ploke}");
        }
        for ((file, place), rustc) in &found.unseen {
            println!("{package}\tunseen\t{file}:{place}\t{rustc}\t-");
        }
        counts.push(count_bodies(&package, &ploke, &found));
    }
    counts.iter().for_each(|line| eprintln!("{line}"));
    Ok(())
}

/// Prints what is wrong or missing in a package. What is given back has the counts.
fn count_bodies(package: &str, ploke: &bodies::Code, found: &bodies::Difference) -> String {
    for name in &ploke.misplaced {
        println!("{package}\tmisplaced\t{name}");
    }
    for ((file, place), rustc, ploke) in &found.wrong {
        println!("{package}\twrong\t{file}:{place}\t{rustc}\t{ploke}");
    }
    for (cause, all) in &found.missing {
        for ((file, place), rustc) in all {
            println!("{package}\tmissing\t{file}:{place}\t{rustc}\t{cause}");
        }
    }
    let missing = found.missing.iter().map(|(cause, all)| (*cause, all.len()));
    let outside = found.outside.iter().map(|(cause, count)| (*cause, *count));
    let show = |all: Vec<(&str, usize)>| {
        all.iter()
            .map(|(cause, count)| format!("{cause} {count}"))
            .join(", ")
    };
    format!(
        "{package:<20} same {}, in a list {}, wrong {}, unseen {}, unknown {}, in macro calls {}, not compared {}, made by macros {}, misplaced {} of {}\n    no link: {}\n    outside: {}",
        found.same,
        found.listed,
        found.wrong.len(),
        found.unseen.len(),
        found.unknown.len(),
        found.in_macros,
        found.not_compared,
        ploke.made,
        ploke.misplaced.len(),
        ploke.places,
        show(missing.collect()),
        show(outside.collect()),
    )
}

/// What ploke says of a package without a lock file, with `records` also of the packages that it uses.
fn with_records(copy: &Path, records: bool) -> Result<bodies::Code, XtaskError> {
    if records {
        // The lock file of ploke says which versions of other packages are on disk, and this package is in it too.
        std::fs::copy("Cargo.lock", copy.join("Cargo.lock"))
            .map_err(|e| failed(copy.display(), e))?;
    }
    bodies::of_ploke(copy, |graph| match records {
        true => add_packages(graph),
        false => Ok(()),
    })
}

/// The impls that each target can use.
fn impls_of<'a>(
    graph: &'a ParsedCodeGraph,
    trees: &'a [ModuleTree],
) -> Result<Vec<Impls<'a>>, SynParserError> {
    // rustc is asked about the library as it is without tests.
    let package = Member::read(graph, trees, OutsideLinks::default())?;
    package.without_tests().impls(&[])
}

/// Reads the packages that the one in `graph` uses.
fn add_packages(graph: &mut ParsedCodeGraph) -> Result<(), XtaskError> {
    let context = graph.crate_context.as_ref();
    let context = context.ok_or_else(|| failed("a package", "no manifest"))?;
    let name = context.name.clone();
    let mut records = PackageRecords::new(&KnownPackages::default(), context);
    records.add_to(graph).map_err(|e| failed(&name, e))
}

/// Prints each expression whose type is another one for rustc, and at the end the counts. Then what the holes start with.
fn list_types(packages: &[&str], records: bool) -> Result<(), XtaskError> {
    let mut all = TypeCounts::default();
    for package in chosen(packages)? {
        let work = tempfile::tempdir().map_err(|e| failed(&package, e))?;
        // Packages that only tests use are not on disk, so nothing would be known for sure of the others.
        let copy = match records {
            true => copy_package(&package, work.path())?,
            false => copy_source(&package, work.path())?,
        };
        name_compiler(&copy)?;
        let bodies::Code {
            types: ploke,
            packages: known,
            ..
        } = with_records(&copy, records)?;
        let mut rustc = types::saved(&package)?;
        // rustc names an item of a package below by the way that this package can take to it.
        if let Some(known) = known {
            let typed = rustc.exprs.values_mut().chain(rustc.names.values_mut());
            for own in typed.flat_map(|own| [Some(&mut own.ty), own.after.as_mut()]) {
                if let Some(own) = own {
                    own.rename(&|path| known.name_of_type(path));
                }
            }
        }
        all.add(&package, &rustc, &ploke);
    }
    all.finish()
}

/// How the types of some packages compare.
#[derive(Default)]
struct TypeCounts {
    lines: Vec<String>,
    wrong: usize,
    /// Bodies with types that contradict each other.
    faults: usize,
    /// Those in files that no build has.
    faults_off: usize,
    holes: BTreeMap<(&'static str, &'static str), [usize; 3]>,
    kinds: BTreeMap<&'static str, (usize, usize)>,
    steps: BTreeMap<types::Step, (usize, usize)>,
    runs: BTreeMap<(&'static str, typed::Judged), usize>,
}

impl TypeCounts {
    /// Prints each difference of a package.
    fn add(&mut self, package: &str, rustc: &types::Types, ploke: &typed::AllSaid) {
        for fault in &ploke.faults {
            println!("{package}\tfault\t{fault}");
        }
        self.faults += ploke.faults.len();
        for fault in &ploke.faults_off {
            println!("{package}\tfault in a file of no build\t{fault}");
        }
        self.faults_off += ploke.faults_off.len();
        let mut of_package: HashMap<typed::HoleId, typed::Hole> = HashMap::new();
        for (what, own, said) in [
            ("expression", &rustc.exprs, &ploke.exprs),
            ("name", &rustc.names, &ploke.names),
        ] {
            let found = typed::compare(own, rustc, said);
            for (sign, all) in [("wrong", &found.wrong), ("other name", &found.other_name)] {
                for ((file, place), rustc, ploke) in all {
                    println!("{package}\t{sign}\t{what}\t{file}:{place}\t{rustc}\t{ploke}");
                }
            }
            for ((file, place), rustc) in &found.missed {
                println!("{package}\tmissed\t{what}\t{file}:{place}\t{rustc}\t-");
            }
            for ((file, place), kind) in &found.unseen {
                println!("{package}\tunseen\t{what}\t{file}:{place}\t-\t{kind}");
            }
            for ((file, place), rustc, ploke) in &found.wrong_runs {
                println!("{package}\twrong call\t{what}\t{file}:{place}\t{rustc}\t{ploke}");
            }
            self.wrong += found.wrong.len() + found.wrong_runs.len();
            for (kind, count) in &found.runs {
                *self.runs.entry(*kind).or_default() += count;
            }
            self.lines.push(format!(
                "{package:<20} {what:<10} {:>6} {:>6} {:>7} {:>7} {:>10} {:>5} {:>6} {:>6}",
                found.same,
                found.partly,
                found.unknown,
                found.callees,
                found.other_name.len(),
                found.wrong.len(),
                found.missed.len(),
                found.unseen.len(),
            ));
            for (number, hole) in found.holes {
                match of_package.get_mut(&number) {
                    Some(own) => own.join(hole),
                    None => {
                        of_package.insert(number, hole);
                    }
                }
            }
            for (kind, count) in found.known {
                self.kinds.entry(kind).or_default().0 += count;
            }
            for (kind, count) in found.open {
                self.kinds.entry(kind).or_default().1 += count;
            }
            for (step, (count, known)) in found.steps {
                let own = self.steps.entry(step).or_default();
                (own.0, own.1) = (own.0 + count, own.1 + known);
            }
        }
        // The number of a hole is a place in memory, so it is another one in each run.
        let mut holes: Vec<_> = of_package.into_values().collect();
        holes.sort_by(|a, b| {
            let key = |hole: &typed::Hole| (hole.order.clone(), hole.kind, hole.cause, hole.count);
            key(a).cmp(&key(b))
        });
        for hole in holes {
            let own = self.holes.entry((hole.cause, hole.kind)).or_default();
            own[0] += 1;
            own[1] += usize::from(hole.is_first);
            own[2] += hole.count;
            let (_, file, numbers) = &hole.order;
            let sign = match hole.is_first {
                _ if hole.cause == typed::FAULT => "fault",
                true => "first hole",
                false => "hole",
            };
            let doubt = hole.doubt.as_deref().unwrap_or("-");
            let line = numbers.first().copied().unwrap_or_default();
            println!(
                "{package}\t{sign}\t{}\t{file}:{line}\t{}\t{doubt}\t{}",
                hole.kind, hole.cause, hole.count
            );
        }
    }

    fn finish(self) -> Result<(), XtaskError> {
        let Self {
            lines,
            wrong,
            faults,
            faults_off,
            holes,
            kinds,
            steps,
            runs,
        } = self;
        eprintln!(
            "{:<20} {:<10} {:>6} {:>6} {:>7} {:>7} {:>10} {:>5} {:>6} {:>6}",
            "crate",
            "",
            "same",
            "partly",
            "unknown",
            "callee",
            "other name",
            "wrong",
            "missed",
            "unseen"
        );
        lines.iter().for_each(|line| eprintln!("{line}"));
        eprintln!("\n{:<20} {:>7} {:>7}", "what is written", "known", "open");
        for (kind, (known, open)) in kinds
            .iter()
            .sorted_by_key(|(_, count)| std::cmp::Reverse(count.1))
        {
            eprintln!("{kind:<20} {known:>7} {open:>7}");
        }
        eprintln!(
            "\n{:<26} {:<20} {:>6} {:>6} {:>7}",
            "cause", "starts at", "holes", "first", "have it"
        );
        for ((cause, kind), [count, first, all]) in holes
            .iter()
            .sorted_by_key(|(_, count)| std::cmp::Reverse(count[1]))
        {
            eprintln!("{cause:<26} {kind:<20} {count:>6} {first:>6} {all:>7}");
        }
        eprintln!(
            "\nWhat the compiler does with values, and how often ploke knows the type before:"
        );
        for (step, _, name) in types::Step::ALL {
            let (count, known) = steps.get(&step).copied().unwrap_or_default();
            eprintln!("{name:<26} {count:>7} {known:>7}");
        }
        eprintln!("\nWhat runs without being written:");
        for ((what, judged), count) in &runs {
            eprintln!("{what:<12} {:<12} {count:>7}", format!("{judged:?}"));
        }
        let later = holes
            .iter()
            .filter(|((cause, _), _)| *cause == TypeGap::Later.label());
        let later: usize = later.map(|(_, [count, ..])| count).sum();
        eprintln!(
            "\n{faults} bodies with types that contradict each other ({faults_off} more in files that no build has), {later} types that no code says"
        );
        match wrong + faults {
            0 => Ok(()),
            _ => Err(XtaskError::new(format!(
                "{wrong} types or calls are not those of rustc, and {faults} bodies have a fault"
            ))),
        }
    }
}

/// Prints each call in a macro call that rustc does not have, each call of rustc that ploke has no name for, and at the end
/// the counts. Builds the packages.
#[cfg(feature = "body_uses")]
fn list_made(packages: &[&str], records: bool) -> Result<(), XtaskError> {
    let mut counts = Vec::new();
    let (mut missing_drops, mut unsaid) = (0, 0);
    for package in chosen(packages)? {
        let place = workplace(&package)?;
        let flags =
            "-Zunpretty=mir -Zmir-opt-level=0 -Zmir-include-spans=on -Ztrim-diagnostic-paths=no";
        let rustc = place.read(flags, |mut printed| {
            let mut text = String::new();
            let read = std::io::Read::read_to_string(&mut printed, &mut text);
            read.map_err(|e| failed("rustc", e))?;
            Ok(crate::reach::mir::read(&text))
        })?;
        // ploke reads there which compiler built it, and what build scripts have said
        let built = place.work.path().join("target");
        std::os::unix::fs::symlink(&built, place.copy.join("target"))
            .map_err(|e| failed(built.display(), e))?;
        let ploke = with_records(&place.copy, records)?;
        let drops = ploke.drops.values().map(String::as_str).collect();
        let found = made::compare(&ploke.functions, &drops, &rustc);
        for (sign, all) in [
            ("extra", &found.extra),
            ("missing", &found.missing),
            ("unsaid", &found.unsaid),
            ("missing drop", &found.drops.missing),
        ] {
            for (name, places) in all {
                println!("{package}\t{sign}\t{}\t{name}\t{}", places.len(), places[0]);
            }
        }
        let count = |all: &BTreeMap<String, Vec<String>>| all.values().map(Vec::len).sum::<usize>();
        let drops = &found.drops;
        let lost = count(&drops.missing);
        missing_drops += lost;
        unsaid += count(&found.unsaid);
        counts.push(format!(
            "{package:<20} {:>9} {:>6} {:>7} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6} {:>6} {lost:>7} {:>6}",
            found.functions,
            found.known,
            found.unknown,
            found.same,
            count(&found.extra),
            found.calls,
            count(&found.missing),
            count(&found.unsaid),
            drops.same,
            drops.open,
            drops.more,
        ));
    }
    eprintln!(
        "{:<20} {:>9} {:>6} {:>7} {:>6} {:>6} {:>7} {:>7} {:>6} {:>6} {:>6} {:>7} {:>6}",
        "crate",
        "functions",
        "known",
        "unknown",
        "same",
        "extra",
        "calls",
        "missing",
        "unsaid",
        "drops",
        "open",
        "missing",
        "more"
    );
    counts.iter().for_each(|line| eprintln!("{line}"));
    match missing_drops + unsaid {
        0 => Ok(()),
        _ => Err(XtaskError::new(format!(
            "{missing_drops} times ploke does not say that a type is dropped in a function, and {unsaid} times it leaves out a \
             call in one where it claims to know all"
        ))),
    }
}

/// Prints each answer about a type and a trait that rustc does not give, and how many ploke cannot give, by cause.
fn list_impls(packages: &[&str]) -> Result<(), XtaskError> {
    let mut lines = Vec::new();
    let mut causes: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut chosen = chosen(packages)?;
    if packages.is_empty() {
        chosen.insert(0, impls::STANDARD.to_string());
    }
    for package in chosen {
        let found = impls::compare(&package)?;
        for (sign, wrong) in [("yes", &found.wrong_yes), ("no", &found.wrong_no)] {
            for asked in wrong {
                println!("{package}\twrong {sign}\t{asked}");
            }
        }
        let undecided: usize = found.undecided.values().map(Vec::len).sum();
        for (cause, asked) in found.undecided {
            let known = causes.entry(cause).or_insert((0, asked[0].clone()));
            known.0 += asked.len();
        }
        let line = format!(
            "{package:<20} {:>7} {:>7} {undecided:>9} {:>9} {:>8} {:>8}",
            found.yes,
            found.no,
            found.wrong_yes.len(),
            found.wrong_no.len(),
            found.refused
        );
        eprintln!("{line}");
        lines.push(line);
    }
    let causes = causes.into_iter();
    for (cause, (count, asked)) in causes.sorted_by_key(|(_, (count, _))| std::cmp::Reverse(*count))
    {
        println!("{count}\t{cause}\t{asked}");
    }
    println!(
        "{:<20} {:>7} {:>7} {:>9} {:>9} {:>8} {:>8}",
        "crate", "yes", "no", "undecided", "wrong yes", "wrong no", "refused"
    );
    lines.iter().for_each(|line| println!("{line}"));
    Ok(())
}

/// Prints each `x.name()` for which ploke names another method than rustc, and how many ploke cannot tell, by cause.
fn list_methods(packages: &[&str], records: bool) -> Result<(), XtaskError> {
    let mut lines = Vec::new();
    let mut causes: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for package in chosen(packages)? {
        let found = methods::compare(&package, records)?;
        for wrong in &found.wrong {
            println!("{package}\twrong\t{wrong}");
        }
        for (cause, asked) in found.unknown {
            let known = causes.entry(cause).or_insert((0, asked[0].clone()));
            known.0 += asked.len();
        }
        let line = format!(
            "{package:<20} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8} {:>9} {:>6}",
            found.one,
            found.outside,
            found.none,
            found.first,
            found.other,
            found.wrong.len(),
            found.refused,
            found.asked,
            found.micros
        );
        eprintln!("{line}");
        lines.push(line);
    }
    let causes = causes.into_iter();
    for (cause, (count, asked)) in causes.sorted_by_key(|(_, (count, _))| std::cmp::Reverse(*count))
    {
        println!("{count}\t{cause}\t{asked}");
    }
    println!(
        "{:<20} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>8} {:>9} {:>6}",
        "crate", "one", "outside", "none", "first", "other", "wrong", "refused", "lookups", "us"
    );
    lines.iter().for_each(|line| println!("{line}"));
    Ok(())
}

/// Compares questions in generic code: whether a type has a trait and by which impl, associated types and methods.
/// A wrong answer, or one that depends on the order or the limits, fails.
fn list_inside(seeds: &str, packages: &[&str]) -> Result<(), XtaskError> {
    let numbers = seeds.split(',').map(str::parse);
    let numbers: Vec<u64> = numbers.try_collect().map_err(|e| failed(seeds, e))?;
    let start = Instant::now();
    let mut all = asked::Counts::default();
    let (mut wrong, mut about_methods) = (0, 0);
    let packages = chosen(packages)?;
    let found = packages.iter().flat_map(|package| {
        eprintln!("{package}");
        let found = match inside::compare(package, &numbers) {
            Ok(found) => found.into_iter().map(Ok).collect_vec(),
            Err(error) => vec![Err(error)],
        };
        let names = numbers
            .iter()
            .map(move |seed| format!("{package} seed {seed}"));
        names.zip(found)
    });
    for (package, found) in found {
        let (found, methods) = found?;
        for line in &methods.wrong {
            println!("{package}\twrong method\t{line}");
        }
        wrong += methods.wrong.len();
        about_methods += methods.judged();
        println!(
            "{package}\tmethods in generic code\tone {}\toutside {}\tnone {}\topen, rustc's among them {}\topen, not among them {}\twrong {}\trefused {}\tus {}",
            methods.one,
            methods.outside,
            methods.none,
            methods.first,
            methods.other,
            methods.wrong.len(),
            methods.refused,
            methods.micros
        );
        print_asked(&package, &found);
        all.add(found);
    }
    println!("all packages");
    print_kinds(&all);
    print_open(&all);
    let tallies = all.kinds.values();
    let asked: usize = tallies
        .map(|of| of.right + of.open + of.wrong + of.refused)
        .sum();
    println!(
        "seeds {seeds}: {asked} questions and {about_methods} about methods in {} packages, {} s",
        packages.len(),
        start.elapsed().as_secs()
    );
    end_of(&all, wrong)
}

/// Which questions are drawn, if the command does not say so.
const SEEDS: &str = "1,2,3";

/// The same about made-up modules, 150 for each seed.
fn list_shapes(seeds: &[&str]) -> Result<(), XtaskError> {
    let seeds = if seeds.is_empty() {
        &["1", "2", "3", "4"]
    } else {
        seeds
    };
    let mut all = asked::Counts::default();
    for seed in seeds {
        let number = seed.parse().map_err(|e| failed(seed, e))?;
        let found = shapes::compare(number, 150)?;
        eprintln!("shapes {seed}");
        print_asked(&format!("shapes {seed}"), &found);
        all.add(found);
    }
    println!("all shapes");
    print_kinds(&all);
    print_open(&all);
    end_of(&all, 0)
}

fn print_kinds(counts: &asked::Counts) {
    println!(
        "{:<24} {:>7} {:>7} {:>7} {:>8}",
        "kind", "right", "open", "wrong", "refused"
    );
    for (kind, tally) in &counts.kinds {
        let asked::Tally {
            right,
            open,
            wrong,
            refused,
        } = tally;
        println!("{kind:<24} {right:>7} {open:>7} {wrong:>7} {refused:>8}");
    }
}

fn print_open(counts: &asked::Counts) {
    let causes = counts.open.iter();
    for (cause, asked) in causes.sorted_by_key(|(_, asked)| std::cmp::Reverse(asked.len())) {
        println!("open\t{}\t{cause}\t{}", asked.len(), asked[0]);
    }
}

fn print_asked(name: &str, counts: &asked::Counts) {
    print_kinds(counts);
    for (sign, lines) in [
        ("wrong", &counts.wrong),
        ("unsteady", &counts.unsteady),
        ("deep", &counts.deep),
        ("cost", &counts.costs),
    ] {
        lines
            .iter()
            .for_each(|line| println!("{name}\t{sign}\t{line}"));
    }
}

fn end_of(counts: &asked::Counts, wrong: usize) -> Result<(), XtaskError> {
    let wrong = wrong + counts.wrong.len();
    match (wrong, counts.unsteady.len()) {
        (0, 0) => Ok(()),
        (wrong, unsteady) => Err(XtaskError::new(format!(
            "{wrong} wrong answers, {unsteady} that depend on the order or the limits"
        ))),
    }
}

/// Prints each part of a signature that is not the same: package, part, item, then what rustc and what ploke has.
fn list_signatures(packages: &[&str]) -> Result<(), XtaskError> {
    for package in chosen(packages)? {
        let (rustc, ploke) = (
            saved_items(&package)?,
            ploke_items(&built_package(&package)?)?,
        );
        for (item, left, right) in differing(&rustc, &ploke) {
            let (left, right) = (parts_of(&left), parts_of(&right));
            for part in left.keys().chain(right.keys()).unique() {
                let of =
                    |side: &BTreeMap<_, &str>| side.get(part).copied().unwrap_or("-").to_string();
                if of(&left) != of(&right) {
                    println!("{package}\t{part}\t{item}\t{}\t{}", of(&left), of(&right));
                }
            }
        }
    }
    Ok(())
}

fn split(item: &str) -> (&str, &str) {
    let end = item.find('\t').unwrap_or(item.len());
    item.split_at(end)
}

/// The same items without their signatures.
fn by_name(items: &Items) -> Items {
    let mut named = Items::new();
    for (item, count) in items {
        *named.entry(split(item).0.to_string()).or_default() += count;
    }
    named
}

fn parts_of(signature: &str) -> BTreeMap<&str, &str> {
    signature
        .split('\t')
        .filter_map(|part| part.split_once('='))
        .collect()
}

/// Items that both have by name and not by signature: the name, and the signatures of rustc and of ploke. Several with one
/// name are paired so that the most parts are equal.
fn differing(rustc: &Items, ploke: &Items) -> Vec<(String, String, String)> {
    let by_item = |items: Items| {
        let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (item, count) in items {
            let (name, signature) = split(&item);
            let signatures = all.entry(name.to_string()).or_default();
            signatures.extend(std::iter::repeat_n(signature.to_string(), count));
        }
        all
    };
    let mut others = by_item(minus(ploke, rustc));
    let mut pairs = Vec::new();
    for (name, signatures) in by_item(minus(rustc, ploke)) {
        let others = others.entry(name.clone()).or_default();
        for left in signatures {
            let parts = parts_of(&left);
            let equal = |right: &String| {
                let right = parts_of(right);
                parts
                    .iter()
                    .filter(|(part, text)| right.get(*part) == Some(text))
                    .count()
            };
            let best = others
                .iter()
                .enumerate()
                .max_by_key(|(_, right)| equal(right));
            if let Some((place, _)) = best {
                let right = others.swap_remove(place);
                pairs.push((name.clone(), left, right));
            }
        }
    }
    pairs
}

fn minus(left: &Items, right: &Items) -> Items {
    left.iter()
        .map(|(item, count)| {
            (
                item.clone(),
                count.saturating_sub(*right.get(item).unwrap_or(&0)),
            )
        })
        .filter(|(_, count)| *count > 0)
        .collect()
}

pub fn failed(what: impl std::fmt::Display, error: impl std::fmt::Display) -> XtaskError {
    XtaskError::new(format!("{what}: {error}"))
}

/// The source of a published package, where Cargo unpacked it.
pub fn package_dir(package: &str) -> Result<PathBuf, XtaskError> {
    let dirs = registries()?.into_iter();
    dirs.map(|registry| registry.join(package))
        .find(|dir| dir.is_dir())
        .ok_or_else(|| {
            failed(
                package,
                "no source found. `cargo fetch` in this repository downloads it",
            )
        })
}

/// The folders where Cargo unpacks packages, one for each registry.
pub fn registries() -> Result<Vec<PathBuf>, XtaskError> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let sources = home.unwrap_or_default().join("registry/src");
    let registries = std::fs::read_dir(&sources).map_err(|e| failed(sources.display(), e))?;
    let dirs = registries.map(|registry| registry.map(|registry| registry.path()));
    dirs.collect::<Result<_, _>>()
        .map_err(|e| failed(sources.display(), e))
}

// ---- rustc -------------------------------------------------------------------------------------

fn saved_items(package: &str) -> Result<Items, XtaskError> {
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut items = Items::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (count, item) = line
            .split_once(' ')
            .and_then(|(count, item)| Some((count.parse().ok()?, item)))
            .ok_or_else(|| failed(path.display(), format!("cannot read line `{line}`")))?;
        items.insert(item.to_string(), count);
    }
    Ok(items)
}

/// `cargo` with the release of Rust that this repository is for, also in a folder outside of it. There `rust-toolchain.toml` does not
/// count, and `rustup` takes the default one unless `cargo` started this program.
pub fn pinned_cargo() -> Command {
    let text = include_str!("../../rust-toolchain.toml");
    let pinned: toml::Table = toml::from_str(text).expect("a list of values");
    let channel = pinned["toolchain"]["channel"].as_str();
    let mut command = Command::new("cargo");
    command.env("RUSTUP_TOOLCHAIN", channel.expect("the name of a release"));
    command
}

/// A copy of a package that rustc can compile.
struct Workplace {
    work: tempfile::TempDir,
    copy: PathBuf,
    wrapper: PathBuf,
}

impl Workplace {
    fn rustc(&self, print: &str) -> Command {
        let mut command = pinned_cargo();
        command
            .args(["rustc", "--lib", "--"])
            .args(print.split(' '))
            .current_dir(&self.copy)
            .env("RUSTC_WORKSPACE_WRAPPER", &self.wrapper)
            .env_remove("RUSTC_BOOTSTRAP")
            .env("CARGO_TARGET_DIR", self.work.path().join("target"));
        command
    }

    /// Hands over what rustc prints as it comes, since it can be a gigabyte of text.
    fn read<T>(
        &self,
        print: &str,
        read: impl FnOnce(BufReader<std::process::ChildStdout>) -> Result<T, XtaskError>,
    ) -> Result<T, XtaskError> {
        let mut printing = self.rustc(print);
        let printing = printing.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut printing = printing.spawn().map_err(|e| failed("cargo", e))?;
        let printed = printing.stdout.take().expect("stdout is a pipe");
        let found = read(BufReader::new(printed))?;
        let status = printing.wait().map_err(|e| failed("cargo", e))?;
        match status.success() {
            true => Ok(found),
            false => Err(failed(
                self.copy.display(),
                format!("rustc did not print {print}"),
            )),
        }
    }
}

fn workplace(package: &str) -> Result<Workplace, XtaskError> {
    let work = tempfile::tempdir().map_err(|e| failed("temporary folder", e))?;
    let copy = copy_package(package, work.path())?;

    // `-Zunpretty` needs a nightly compiler, or a variable that makes this one act as one. Build
    // scripts look for that and set other `cfg`s, so only the call that prints may have it.
    let wrapper = work.path().join("rustc");
    let script =
        "#!/bin/sh\ncase \"$*\" in *-Zunpretty*) export RUSTC_BOOTSTRAP=1;; esac\nexec \"$@\"\n";
    std::fs::write(&wrapper, script).map_err(|e| failed(wrapper.display(), e))?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| failed(wrapper.display(), e))?;
    Ok(Workplace {
        work,
        copy,
        wrapper,
    })
}

/// Asks rustc for the expanded source of a package and saves its items.
fn record(package: &str) -> Result<(), XtaskError> {
    let place = workplace(package)?;
    let rustc = |print: &str| place.rustc(print);
    let output = rustc("-Zunpretty=expanded").output();
    let output = output.map_err(|e| failed("cargo", e))?;
    if !output.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&output.stderr)));
    }
    let expanded = String::from_utf8(output.stdout).map_err(|e| failed(package, e))?;
    let file = syn::parse_file(&expanded).map_err(|e| failed(package, e))?;
    let mut items = Items::new();
    add_items(&file.items, "crate", &mut items)?;

    let version = Command::new("rustc").arg("--version").output();
    let version = version.map_err(|e| failed("rustc", e))?.stdout;
    let mut text = format!(
        "# Library of {package}, default features, expanded by {}",
        String::from_utf8_lossy(&version)
    );
    for (item, count) in &items {
        writeln!(text, "{count} {item}").expect("write to a string");
    }
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
    println!(
        "{}: {} items",
        path.display(),
        items.values().sum::<usize>()
    );

    place.read("-Zunpretty=hir-tree", |printed| {
        links::record(package, printed)
    })
}

fn record_bodies(package: &str) -> Result<(), XtaskError> {
    let place = workplace(package)?;
    let members = HashSet::new();
    let hir = place.read("-Zunpretty=hir-tree", |printed| {
        bodies::read_hir(printed, &members)
    })?;
    let all = place.read("-Zunpretty=thir-tree", |printed| {
        bodies::read_thir(printed, hir.0, &members)
    })?;
    bodies::save(package, &all, &hir.1)
}

fn record_types(package: &str) -> Result<(), XtaskError> {
    let place = workplace(package)?;
    types::save(package, &place.read("-Zunpretty=thir-tree", types::read)?)
}

/// Where the copy of a package is made. Its callers delete what is there, and `join` with a full path is that path: without
/// this check they would delete the folder that they were told to read.
fn copy_place(folder: &Path, package: &str) -> Result<PathBuf, XtaskError> {
    let mut parts = Path::new(package).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(folder.join(package)),
        _ => Err(failed(
            package,
            "a package is asked for as `<name>-<version>`, not by its folder",
        )),
    }
}

fn copy_source(package: &str, folder: &Path) -> Result<PathBuf, XtaskError> {
    let copy = copy_place(folder, package)?;
    let source = package_dir(package)?;
    let copied = Command::new("cp").arg("-r").args([&source, &copy]).status();
    if !copied.map_err(|e| failed("cp", e))?.success() {
        return Err(failed(source.display(), "could not be copied"));
    }
    Ok(copy)
}

/// Writes what Cargo keeps of the compiler after a build. Without it, ploke does not know which release of Rust a package is
/// for, and no answer is whole.
fn name_compiler(copy: &Path) -> Result<(), XtaskError> {
    let asked = Command::new("rustc").arg("-vV").output();
    let asked = asked.map_err(|e| failed("rustc", e))?;
    let said = String::from_utf8_lossy(&asked.stdout);
    let info = serde_json::json!({ "outputs": { "1": { "stdout": said } } });
    let target = copy.join("target");
    let written = std::fs::create_dir_all(&target)
        .and_then(|()| std::fs::write(target.join(".rustc_info.json"), info.to_string()));
    written.map_err(|e| failed(target.display(), e))
}

/// A copy of a package in this folder that Cargo can build by itself.
fn copy_package(package: &str, folder: &Path) -> Result<PathBuf, XtaskError> {
    let copy = copy_source(package, folder)?;
    let manifest = copy.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| failed(manifest.display(), e))?;
    let text = without_test_packages(&text).map_err(|e| failed(manifest.display(), e))?;
    std::fs::write(&manifest, text).map_err(|e| failed(manifest.display(), e))?;
    let _ = std::fs::remove_file(copy.join("Cargo.lock"));
    Ok(copy)
}

/// A copy like the one that rustc read for the saved lists. Packages that only tests use can turn on features, and rustc
/// was not asked with those. It is made once.
fn copied_package(package: &str) -> Result<PathBuf, XtaskError> {
    let folder = std::path::absolute("target/compare-rustc/copies");
    let folder = folder.map_err(|e| failed("target/compare-rustc", e))?;
    let copy = copy_place(&folder, package)?;
    if copy.is_dir() {
        return Ok(copy);
    }
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    // Made elsewhere and then moved, so that no half of a copy is taken for one
    let work = tempfile::tempdir_in(&folder).map_err(|e| failed(folder.display(), e))?;
    let made = copy_package(package, work.path())?;
    match std::fs::rename(&made, &copy) {
        Err(error) if !copy.is_dir() => Err(failed(copy.display(), error)),
        _ => Ok(copy),
    }
}

/// The copy of a package. If it has a build script, one that Cargo has checked, so that the result of the script is
/// saved. It is made once.
fn built_package(package: &str) -> Result<PathBuf, XtaskError> {
    let source = package_dir(package)?;
    if !source.join("build.rs").is_file() {
        return copied_package(package);
    }
    let folder = Path::new("target/compare-rustc");
    let folder = std::path::absolute(folder).map_err(|e| failed(folder.display(), e))?;
    let copy = copy_place(&folder, package)?;
    if copy.join("target").is_dir() {
        return Ok(copy);
    }
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let _ = std::fs::remove_dir_all(&copy);
    copy_package(package, &folder)?;
    let checked = Command::new("cargo")
        .args(["check", "--lib"])
        .current_dir(&copy)
        .env_remove("RUSTC_BOOTSTRAP")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !checked.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&checked.stderr)));
    }
    Ok(copy)
}

/// The manifest without the packages that only tests use, which would have to be downloaded.
fn without_test_packages(manifest: &str) -> Result<String, toml::de::Error> {
    let mut manifest: toml::Table = toml::from_str(manifest)?;
    let mut removed: Vec<toml::Value> = manifest.remove("dev-dependencies").into_iter().collect();
    let targets = manifest
        .get_mut("target")
        .and_then(|value| value.as_table_mut());
    for (_, target) in targets.into_iter().flatten() {
        let target = target.as_table_mut();
        removed.extend(target.and_then(|target| target.remove("dev-dependencies")));
    }
    // A feature may turn on a feature of such a package, as `package/feature`.
    let removed: Vec<_> = removed
        .iter()
        .filter_map(|value| value.as_table())
        .collect();
    let features = manifest
        .get_mut("features")
        .and_then(|value| value.as_table_mut());
    for (_, enabled) in features.into_iter().flatten() {
        if let Some(enabled) = enabled.as_array_mut() {
            enabled.retain(|feature| {
                let package = feature.as_str().and_then(|feature| feature.split_once('/'));
                !package.is_some_and(|(package, _)| {
                    removed.iter().any(|removed| removed.contains_key(package))
                })
            });
        }
    }
    // Otherwise Cargo looks for a workspace in the folders above.
    manifest.insert("workspace".to_string(), toml::Table::new().into());
    Ok(manifest.to_string())
}

fn add_items<'a>(
    items: impl IntoIterator<Item = &'a syn::Item>,
    module: &str,
    out: &mut Items,
) -> Result<(), XtaskError> {
    let mut add = |kind: &str, name: &dyn std::fmt::Display, signature: String| {
        *out.entry(format!("{kind} {module}::{name}{signature}"))
            .or_default() += 1;
    };
    let (mut modules, mut blocks) = (Vec::new(), Vec::new());
    for item in items {
        let signature = signatures::of_item(item);
        match item {
            syn::Item::Const(item) => {
                // The block around the impl of a `serde` derive. ploke makes only the impl.
                let is_wrapper = item.ident == "_"
                    && item
                        .expr
                        .to_token_stream()
                        .to_string()
                        .contains(" as _serde ;");
                let derived = if is_wrapper { DERIVED } else { "" };
                add("const", &format_args!("{}{derived}", item.ident), signature);
                blocks.push(&*item.expr);
            }
            syn::Item::Enum(item) => add("enum", &item.ident, signature),
            syn::Item::Fn(item) => add("fn", &item.sig.ident, signature),
            syn::Item::Static(item) => {
                add("static", &item.ident, signature);
                blocks.push(&*item.expr);
            }
            syn::Item::Struct(item) => add("struct", &item.ident, signature),
            syn::Item::Type(item) => add("type", &item.ident, signature),
            syn::Item::Union(item) => add("union", &item.ident, signature),
            syn::Item::Macro(item) => match &item.ident {
                Some(name) => add("macro", name, String::new()),
                None => {
                    let text = item.to_token_stream().to_string();
                    return Err(failed(
                        module,
                        format!("macro call left after expansion: {text}"),
                    ));
                }
            },
            syn::Item::Mod(item) => {
                add("mod", &item.ident, signature);
                let (_, items) = item.content.as_ref().ok_or_else(|| {
                    failed(
                        module,
                        format!("`mod {}` has no body after expansion", item.ident),
                    )
                })?;
                modules.push((format!("{module}::{}", item.ident), items));
            }
            syn::Item::Trait(item) => {
                add("trait", &item.ident, signature);
                for part in &item.items {
                    let (kind, name, signature) = match part {
                        syn::TraitItem::Const(part) => (
                            "assoc const",
                            &part.ident,
                            signatures::of_assoc_const(Some(&item.vis), &part.ty),
                        ),
                        syn::TraitItem::Fn(part) => (
                            "method",
                            &part.sig.ident,
                            signatures::of_fn(Some(&item.vis), &part.sig),
                        ),
                        syn::TraitItem::Type(part) => {
                            let ty = part.default.as_ref().map(|(_, ty)| ty);
                            let signature = signatures::of_assoc_type(
                                Some(&item.vis),
                                &part.generics,
                                &part.bounds,
                                ty,
                            );
                            ("assoc type", &part.ident, signature)
                        }
                        other => return Err(not_known(module, other)),
                    };
                    add(kind, &format!("{}::{name}", item.ident), signature);
                }
            }
            syn::Item::Impl(item) => {
                let derived = item
                    .attrs
                    .iter()
                    .any(|a| a.path().is_ident("automatically_derived"));
                let derived = if derived { DERIVED } else { "" };
                let label = impl_label(item);
                add("impl", &format!("{label}{derived}"), signature);
                for part in &item.items {
                    // Items of the impl of a trait have no `pub`, and are as visible as the trait
                    let vis = |vis| Some(vis).filter(|_| item.trait_.is_none());
                    let (kind, name, signature) = match part {
                        syn::ImplItem::Const(part) => {
                            let signature = signatures::of_assoc_const(vis(&part.vis), &part.ty);
                            ("assoc const", &part.ident, signature)
                        }
                        syn::ImplItem::Fn(part) => (
                            "method",
                            &part.sig.ident,
                            signatures::of_fn(vis(&part.vis), &part.sig),
                        ),
                        syn::ImplItem::Type(part) => {
                            let (bounds, ty) = (Default::default(), Some(&part.ty));
                            let vis = vis(&part.vis);
                            let signature =
                                signatures::of_assoc_type(vis, &part.generics, &bounds, ty);
                            ("assoc type", &part.ident, signature)
                        }
                        other => return Err(not_known(module, other)),
                    };
                    add(kind, &format!("{label}::{name}{derived}"), signature);
                }
            }
            syn::Item::ForeignMod(item) => {
                for part in &item.items {
                    match part {
                        syn::ForeignItem::Fn(part) => add(
                            "fn",
                            &part.sig.ident,
                            signatures::of_fn(Some(&part.vis), &part.sig),
                        ),
                        syn::ForeignItem::Static(part) => add(
                            "static",
                            &part.ident,
                            signatures::of_assoc_const(Some(&part.vis), &part.ty),
                        ),
                        syn::ForeignItem::Type(part) => {
                            add("extern type", &part.ident, String::new())
                        }
                        other => return Err(not_known(module, other)),
                    }
                }
            }
            syn::Item::Use(_) | syn::Item::ExternCrate(_) => {}
            other => return Err(not_known(module, other)),
        }
    }
    for (path, items) in modules {
        add_items(items, &path, out)?;
    }
    // `const _: () = { impl .. }`, as derives and macros write it. ploke counts these to the module too.
    for block in blocks {
        if let syn::Expr::Block(block) = block {
            let items = block
                .block
                .stmts
                .iter()
                .filter_map(|statement| match statement {
                    syn::Stmt::Item(item) => Some(item),
                    _ => None,
                });
            add_items(items.collect::<Vec<_>>(), module, out)?;
        }
    }
    Ok(())
}

fn not_known(module: &str, item: &impl ToTokens) -> XtaskError {
    failed(
        module,
        format!("`syn` cannot read this item: {}", item.to_token_stream()),
    )
}

/// `<Trait for Type>` or `<Type>`, by the last names only: rustc may print a path in another way
/// than the source has it. Impls with equal labels are counted together.
fn impl_label(item: &syn::ItemImpl) -> String {
    let last = |path: &syn::Path| path.segments.last().map(|s| s.ident.to_string());
    let trait_name = item.trait_.as_ref().map(|(not, path, _)| {
        format!(
            "{}{} for ",
            if not.is_some() { "!" } else { "" },
            last(path).unwrap_or_default()
        )
    });
    format!(
        "<{}{}>",
        trait_name.unwrap_or_default(),
        type_label(&item.self_ty)
    )
}

fn type_label(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        syn::Type::Reference(inner) => format!("&{}", type_label(&inner.elem)),
        syn::Type::Ptr(inner) => format!("*{}", type_label(&inner.elem)),
        syn::Type::Slice(inner) => format!("[{}]", type_label(&inner.elem)),
        syn::Type::Array(inner) => format!("[{}; _]", type_label(&inner.elem)),
        syn::Type::Paren(inner) => type_label(&inner.elem),
        syn::Type::Group(inner) => type_label(&inner.elem),
        syn::Type::Tuple(inner) => format!("({})", inner.elems.iter().map(type_label).join(", ")),
        other => other.to_token_stream().to_string(),
    }
}

// ---- ploke -------------------------------------------------------------------------------------

/// As [`type_label`], from the types that ploke has. An item that a macro made has no text in a file.
fn stored_label(id: AnyTypeId, types: &HashMap<AnyTypeId, &TypeNode>) -> String {
    let label = |id: OrdinaryTypeUseId| stored_label(id.into(), types);
    let last = |path: &[String]| path.last().cloned().unwrap_or_default();
    match types[&id] {
        TypeNode::Named(node) => last(&node.path),
        TypeNode::TraitRef(node) => last(&node.path),
        TypeNode::Reference(node) => format!("&{}", label(node.referenced)),
        TypeNode::RawPointer(node) => format!("*{}", label(node.pointee)),
        TypeNode::Slice(node) => format!("[{}]", label(node.element)),
        TypeNode::Array(node) => format!("[{}; _]", label(node.element)),
        TypeNode::Paren(node) => label(node.inner),
        TypeNode::Tuple(node) => {
            format!("({})", node.elements.iter().copied().map(label).join(", "))
        }
        TypeNode::TraitObject(node) => {
            let bounds = node
                .bounds
                .iter()
                .map(|bound| stored_label(bound.trait_ref.into(), types));
            let bounds = bounds
                .chain(node.lifetimes.iter().map(|name| format!("'{name}")))
                .join(" + ");
            format!("dyn {bounds}")
        }
        TypeNode::Never(_) => "!".to_string(),
        TypeNode::Macro(node) => format!("{}!", node.name),
        // None of the saved lists has an impl for one of these. It would be listed as extra.
        TypeNode::Function(_) => "fn".to_string(),
        TypeNode::ImplTrait(_) => "impl".to_string(),
        TypeNode::Inferred(_) => "_".to_string(),
    }
}

/// Kind, name and signature of the items of an impl or a trait. `is_shown` says whether they can have a `pub`.
fn associated(
    printer: &Printer,
    (methods, consts, types): (&[MethodNode], &[AssocConstNode], &[AssocTypeNode]),
    is_shown: bool,
    bounds_of: &dyn Fn(&str) -> Vec<Bound>,
    is_left_out: &dyn Fn(&[String]) -> bool,
) -> Vec<(
    &'static str,
    String,
    String,
    ItemSpan,
    Vec<(String, AnyTypeId)>,
)> {
    let mut all = Vec::new();
    for node in methods.iter().filter(|node| !is_left_out(&node.cfgs)) {
        let visibility = Some(&node.visibility).filter(|_| is_shown);
        let signature =
            printer.function(
                &node.header,
                (&node.parameters, &node.variadic),
                node.return_type,
            ) + &*printer.item(visibility, &node.generic_params, &node.where_predicates);
        all.push((
            "method",
            node.name.clone(),
            signature,
            node.span,
            printer.take_paths(),
        ));
    }
    for node in consts.iter().filter(|node| !is_left_out(&node.cfgs)) {
        let visibility = Some(&node.visibility).filter(|_| is_shown);
        let signature =
            signature([("type", printer.ty(node.type_id))]) + &*printer.item(visibility, &[], &[]);
        all.push((
            "assoc const",
            node.name.clone(),
            signature,
            node.span,
            printer.take_paths(),
        ));
    }
    for node in types.iter().filter(|node| !is_left_out(&node.cfgs)) {
        let visibility = Some(&node.visibility).filter(|_| is_shown);
        let bounds = printer.with_lifetimes(&bounds_of(&node.name), &node.lifetimes);
        let ty = node.type_id.map(|id| printer.ty(id)).unwrap_or_default();
        let signature = signature([("bounds", bounds), ("type", ty)])
            + &*printer.item(visibility, &node.generic_params, &node.where_predicates);
        all.push((
            "assoc type",
            node.name.clone(),
            signature,
            node.span,
            printer.take_paths(),
        ));
    }
    all
}

/// The items ploke has, without those that exist only in a test build.
fn ploke_items(dir: &Path) -> Result<Items, XtaskError> {
    Ok(ploke_package(dir)?.0)
}

/// The items, and what the names in their signatures and in imports lead to.
fn ploke_package(dir: &Path) -> Result<(Items, Links), XtaskError> {
    let package = dir.display();
    let output = parse_crate_with_packages(dir, known_packages()?);
    let mut output = output.map_err(|e| failed(&package, e))?;
    let graph = output
        .extract_merged_graph()
        .ok_or_else(|| failed(&package, "no graph"))?;
    let context = graph
        .crate_context
        .as_ref()
        .ok_or_else(|| failed(&package, "no crate context"))?;
    let cfg = &context.cfg;
    // An item that no build has is kept here, so that it is counted as extra.
    let only_in_tests = |cfgs: &[String]| cfg.includes(cfgs) && !cfg.includes_without_tests(cfgs);

    let mut parents: HashMap<AnyNodeId, ModuleNodeId> = HashMap::new();
    let mut declarations: HashMap<ModuleNodeId, ModuleNodeId> = HashMap::new();
    // rustc's list is of the library. Programs of the same package are trees of their own.
    let library = context.targets.iter().find(|t| t.kind == TargetKind::Lib);
    let library = library.ok_or_else(|| failed(&package, "no library"))?;
    let trees = output.extract_module_trees();
    let is_library = |tree: &&ModuleTree| {
        let root = tree.modules().get(&tree.root());
        root.and_then(|module| module.file_path()) == Some(&library.root)
    };
    let tree = trees.iter().find(is_library);
    let tree = tree.ok_or_else(|| failed(&package, "no tree for the library"))?;
    let links = tree.tree_relations().iter().map(|link| link.rel());
    for relation in graph.relations().iter().chain(links) {
        match relation {
            SyntacticRelation::Contains { source, target } => {
                parents.insert(target.as_any(), *source);
            }
            SyntacticRelation::ModuleImports { source, target } => {
                parents.insert(target.as_any(), *source);
            }
            // A file's module is contained by whatever contains its `mod` line.
            SyntacticRelation::ResolvesToDefinition { source, target }
            | SyntacticRelation::CustomPath { source, target } => {
                declarations.insert(*target, *source);
            }
            _ => {}
        }
    }
    let modules: HashMap<ModuleNodeId, &ModuleNode> = graph
        .modules()
        .iter()
        .filter(|module| tree.modules().contains_key(&module.id))
        .map(|module| (module.id, module))
        .collect();
    let module_of = |id: AnyNodeId| parents.get(&id).and_then(|id| modules.get(id)).copied();

    // Whether a module exists outside tests.
    let is_active = |id: ModuleNodeId| {
        let mut active = true;
        let mut next = modules.get(&id).copied();
        while let Some(module) = next {
            active &= !only_in_tests(&module.cfgs);
            next = match declarations.get(&module.id) {
                Some(declaration) => modules.get(declaration).copied(),
                None => module_of(module.id.as_any()),
            };
        }
        active
    };
    let place = |id: AnyNodeId, cfgs: &[String]| {
        let module = module_of(id)?;
        (is_active(module.id) && !only_in_tests(cfgs)).then(|| module.path.join("::"))
    };
    let mut items = Items::new();
    let mut add = |item: String| *items.entry(item).or_default() += 1;

    let types = graph.type_graph().iter();
    let types: HashMap<AnyTypeId, &TypeNode> = types.map(|node| (node.id(), node)).collect();
    let printer = Printer::new(types);
    // An item with the paths in its signature. `path` is where rustc has it, if that is a path of names only
    let mut named: Vec<(
        Option<String>,
        ItemSpan,
        AnyNodeId,
        Vec<(String, AnyTypeId)>,
    )> = Vec::new();
    let types = &printer.types;

    // `#[test]` functions exist only in a test build.
    let is_test = |node: &&FunctionNode| node.attributes.iter().any(|a| a.name == "test");
    for node in graph.functions().iter().filter(|node| !is_test(node)) {
        let signature = printer.function(
            &node.header,
            (&node.parameters, &node.variadic),
            node.return_type,
        ) + &*printer.item(
            Some(&node.visibility),
            &node.generic_params,
            &node.where_predicates,
        );
        place(node.id.as_any(), &node.cfgs).map(|path| {
            add(format!("fn {path}::{}{signature}", node.name));
            let path = format!("{path}::{}", node.name);
            named.push((
                Some(path),
                node.span,
                node.id.as_any(),
                printer.take_paths(),
            ));
        });
        printer.take_paths();
    }
    for node in graph.consts() {
        let signature = signature([("type", printer.ty(node.type_id))])
            + &*printer.item(Some(&node.visibility), &[], &[]);
        place(node.id.as_any(), &node.cfgs).map(|path| {
            add(format!("const {path}::{}{signature}", node.name));
            let path = format!("{path}::{}", node.name);
            named.push((
                Some(path),
                node.span,
                node.id.as_any(),
                printer.take_paths(),
            ));
        });
        printer.take_paths();
    }
    for node in graph.statics() {
        let word = if node.is_mutable { "mut" } else { "" };
        let signature = signature([("words", word.into()), ("type", printer.ty(node.type_id))])
            + &*printer.item(Some(&node.visibility), &[], &[]);
        place(node.id.as_any(), &node.cfgs).map(|path| {
            add(format!("static {path}::{}{signature}", node.name));
            let path = format!("{path}::{}", node.name);
            named.push((
                Some(path),
                node.span,
                node.id.as_any(),
                printer.take_paths(),
            ));
        });
        printer.take_paths();
    }
    for node in graph.macros() {
        place(node.id.as_any(), &node.cfgs).map(|path| add(format!("macro {path}::{}", node.name)));
    }
    for node in graph.defined_types() {
        let (kind, cfgs, own) = match node {
            TypeDefNode::Struct(node) => (
                "struct",
                &node.cfgs,
                signature([("fields", printer.fields(&node.fields))]),
            ),
            TypeDefNode::Enum(node) => (
                "enum",
                &node.cfgs,
                signature([("variants", printer.variants(&node.variants))]),
            ),
            TypeDefNode::TypeAlias(node) => (
                "type",
                &node.cfgs,
                signature([("type", printer.ty(node.type_id))]),
            ),
            TypeDefNode::Union(node) => (
                "union",
                &node.cfgs,
                signature([("fields", printer.fields(&node.fields))]),
            ),
        };
        let (visibility, generics, clause, span) = match node {
            TypeDefNode::Struct(node) => (
                &node.visibility,
                &node.generic_params,
                &node.where_predicates,
                node.span,
            ),
            TypeDefNode::Enum(node) => (
                &node.visibility,
                &node.generic_params,
                &node.where_predicates,
                node.span,
            ),
            TypeDefNode::TypeAlias(node) => (
                &node.visibility,
                &node.generic_params,
                &node.where_predicates,
                node.span,
            ),
            TypeDefNode::Union(node) => (
                &node.visibility,
                &node.generic_params,
                &node.where_predicates,
                node.span,
            ),
        };
        let signature = own + &*printer.item(Some(visibility), generics, clause);
        place(node.any_id(), cfgs).map(|path| {
            add(format!("{kind} {path}::{}{signature}", node.name()));
            let path = format!("{path}::{}", node.name());
            named.push((Some(path), span, node.any_id(), printer.take_paths()));
        });
        printer.take_paths();
    }
    for node in graph.modules().iter().filter(|module| !module.is_decl()) {
        if node.path.len() > 1 && modules.contains_key(&node.id) && is_active(node.id) {
            // The word before `mod` stands on the line that mounts the file
            let line = declarations
                .get(&node.id)
                .and_then(|line| modules.get(line));
            let visibility = &line.unwrap_or(&node).visibility;
            let signature = printer.item(Some(visibility), &[], &[]);
            add(format!("mod {}{signature}", node.path.join("::")));
        }
    }
    for node in graph.traits() {
        let Some(path) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        let supers = printer.with_lifetimes(&node.super_traits, &node.super_lifetimes);
        let own = signature([
            (
                "words",
                printer.words(&[(node.is_unsafe, "unsafe"), (node.is_auto, "auto")]),
            ),
            ("supers", supers),
        ]);
        let rest = printer.item(
            Some(&node.visibility),
            &node.generic_params,
            &node.where_predicates,
        );
        add(format!("trait {path}::{}{own}{rest}", node.name));
        let own_path = format!("{path}::{}", node.name);
        named.push((
            Some(own_path.clone()),
            node.span,
            node.id.as_any(),
            printer.take_paths(),
        ));
        let bounds_of = |name: &str| {
            let bounds = node.associated_type_bounds.iter();
            let bounds = bounds.filter(|bound| bound.associated_type_name == name);
            bounds.map(|bound| bound.bound.clone()).collect_vec()
        };
        for (kind, name, signature, span, paths) in associated(
            &printer,
            (&node.methods, &node.assoc_consts, &node.assoc_types),
            true,
            &bounds_of,
            &only_in_tests,
        ) {
            add(format!("{kind} {path}::{}::{name}{signature}", node.name));
            named.push((
                Some(format!("{own_path}::{name}")),
                span,
                node.id.as_any(),
                paths,
            ));
        }
    }
    let derives = graph.macro_calls().iter();
    let derives = derives.filter(|call| call.place.derives_on().is_some());
    let derives: HashSet<_> = derives.map(|call| call.id).collect();
    for node in graph.impls() {
        let Some(path) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        let is_derived = node.span.call().is_some_and(|call| derives.contains(&call));
        let derived = if is_derived { DERIVED } else { "" };
        let trait_name = node.trait_type.map(|id| {
            let sign = if node.is_negative { "!" } else { "" };
            format!("{sign}{} for ", stored_label(id.into(), types))
        });
        let trait_name = trait_name.unwrap_or_default();
        let label = format!(
            "<{trait_name}{}>",
            stored_label(node.self_type.into(), types)
        );
        let of_trait = node.trait_type.map(|id| printer.any(id.into()));
        let own = signature([
            ("words", printer.words(&[(node.is_unsafe, "unsafe")])),
            ("trait", of_trait.unwrap_or_default()),
            ("type", printer.ty(node.self_type)),
        ]);
        let rest = printer.item(None, &node.generic_params, &node.where_predicates);
        add(format!("impl {path}::{label}{derived}{own}{rest}"));
        named.push((None, node.span, node.id.as_any(), printer.take_paths()));
        let own = node.trait_type.is_none();
        for (kind, name, signature, span, paths) in associated(
            &printer,
            (&node.methods, &node.assoc_consts, &node.assoc_types),
            own,
            &|_| Vec::new(),
            &only_in_tests,
        ) {
            add(format!(
                "{kind} {path}::{label}::{name}{derived}{signature}"
            ));
            named.push((None, span, node.id.as_any(), paths));
        }
    }

    // What each ID is called by rustc
    let mut names: HashMap<AnyNodeId, String> = printer.take_params();
    for node in graph.modules() {
        names.insert(node.id.as_any(), node.path.join("::"));
        for item in node.items().into_iter().flatten() {
            let item = item.as_any();
            if let Some(found) = graph.find_any_node(item) {
                names
                    .entry(item)
                    .or_insert(format!("{}::{}", node.path.join("::"), found.name()));
            }
        }
    }
    for node in graph.defined_types() {
        if let TypeDefNode::Enum(node) = node {
            let of = names.get(&node.id.as_any()).cloned().unwrap_or_default();
            let variants = node.variants.iter();
            names.extend(variants.map(|v| (v.id.into(), format!("{of}::{}", v.name))));
        }
    }
    let mut sources: HashMap<AnyNodeId, Vec<AnyNodeId>> = HashMap::new();
    let of_tree = tree.tree_relations().iter().map(|link| link.rel());
    for relation in graph.relations().iter().chain(of_tree) {
        let (source, target) = match relation {
            SyntacticRelation::ImportedBy { source, target } => (source.as_any(), target),
            SyntacticRelation::VariantImportedBy { source, target } => ((*source).into(), target),
            _ => continue,
        };
        sources.entry(target.as_any()).or_default().push(source);
    }
    // A link can lead to an import. rustc names what is behind it, which can be in another package
    let imports: HashSet<_> = graph
        .use_statements()
        .iter()
        .map(|node| node.id.as_any())
        .collect();
    let ends = |start: AnyNodeId| {
        let (mut open, mut seen, mut found) = (vec![start], HashSet::new(), Vec::new());
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            match imports.contains(&id) {
                true => open.extend(sources.get(&id).into_iter().flatten()),
                false => found.push(id),
            }
        }
        found
    };
    let name_of = |id: AnyNodeId| names.get(&id).cloned().unwrap_or(format!("{id}"));
    let reports = resolve_types_of_trees(&graph, &trees).map_err(|e| failed(&package, e))?;
    let report = trees
        .iter()
        .zip(reports)
        .find(|(of, _)| of.root() == tree.root());
    let mut targets: HashMap<AnyTypeId, Vec<String>> = HashMap::new();
    for relation in report.into_iter().flat_map(|(_, report)| report.relations) {
        let (source, target) = match relation {
            TypeRelation::Ordinary { source, target } => (source.into(), target.into()),
            TypeRelation::Trait { source, target } => (AnyTypeId::from(source), target.into()),
        };
        targets
            .entry(source)
            .or_default()
            .extend(ends(target).into_iter().map(name_of));
    }

    let mut links = Links::new();
    let mut texts = HashMap::new();
    for (path, span, id, paths) in named {
        let file = || {
            let mut module = module_of(id)?;
            while module.file_path().is_none() {
                module = module_of(module.id.as_any())?;
            }
            module.file_path().cloned()
        };
        // A macro made it: rustc gives the place in the macro
        let place = || links::end_place(dir, &file()?, span.written()?.end, &mut texts);
        let Some(item) = path.or_else(place) else {
            continue;
        };
        for (path, ty) in paths {
            // rustc prints `::core::fmt` and `core::fmt` alike
            let path = path.trim_start_matches("::").to_string();
            let name = Name::Path {
                item: item.clone(),
                path,
            };
            links
                .entry(name)
                .or_default()
                .extend(targets.get(&ty).into_iter().flatten().cloned());
        }
    }
    for node in graph.use_statements().iter().filter(|node| !node.is_glob) {
        let id = node.id.as_any();
        if let (Some(module), true) = (
            place(id, &node.cfgs),
            matches!(node.kind, ImportKind::UseStatement(_)),
        ) {
            let name = Name::Import {
                module,
                name: node.visible_name.clone(),
            };
            links
                .entry(name)
                .or_default()
                .extend(ends(id).into_iter().map(name_of));
        }
    }
    Ok((items, links))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_no_package() {
        let folder = Path::new("copies");
        let place = copy_place(folder, "semver-1.0.27").expect("a package");
        assert_eq!(place, folder.join("semver-1.0.27"));
        for wrong in ["/home/dev/std", "../std", "std/src", "..", "."] {
            assert!(copy_place(folder, wrong).is_err(), "{wrong}");
        }
    }

    /// Source without macros or `cfg`, where both sides must agree.
    const PLAIN: &str = r#"
        pub struct Lamp<T>(T);
        pub union Bits { a: u8 }
        enum Colour { Red }
        type Short = Lamp<u8>;
        const _: () = { struct Hidden; const DEEP: u8 = { impl Hidden { fn glow(&self) {} } 1 }; };
        static COUNT: u8 = 0;
        macro_rules! local { () => {}; }
        trait Shape { const SIDES: u8; type Unit = u8; fn area(&self); }
        impl<T> Lamp<T> { const WATTS: u8 = 1; fn glow(&self) {} }
        impl<T> Shape for Lamp<Vec<T>> { const SIDES: u8 = 1; type Unit = u8; fn area(&self) {} }
        impl Shape for &'static [(u8, Colour)] { const SIDES: u8 = 2; fn area(&self) {} }
        mod inner { pub fn deep() {} pub mod more { impl super::super::Colour { fn red() {} } } }
    "#;

    fn package(source: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir(dir.path().join("src")).expect("src");
        let manifest = "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::write(dir.path().join("src/lib.rs"), source).expect("source");
        dir
    }

    fn expected(source: &str) -> Items {
        let mut items = Items::new();
        let file = syn::parse_file(source).expect("source parses");
        add_items(&file.items, "crate", &mut items).expect("items");
        items
    }

    #[test]
    fn plain_source_has_no_differences() {
        let expected = by_name(&expected(PLAIN));
        assert_eq!(expected["assoc type crate::<Shape for Lamp>::Unit"], 1);
        assert_eq!(
            expected["method crate::<Shape for &[(u8, Colour)]>::area"],
            1
        );
        assert_eq!(expected["method crate::inner::more::<Colour>::red"], 1);
        assert_eq!(
            by_name(&ploke_items(package(PLAIN).path()).expect("items")),
            expected
        );
    }

    /// Each kind of signature, in a source where both sides must agree.
    #[test]
    fn plain_signatures_have_no_differences() {
        let source = r#"
            pub(crate) struct Lamp<'a, T: Clone + Send = u8, const N: usize = 2>(pub &'a mut T, pub(crate) [T; N]);
            pub struct Named { pub a: *const u8, b: Option<Box<dyn Fn(u8, &str) -> bool + Send + 'static>> }
            enum Mode { Off = 3, On { level: u8 }, Dim(i8, i16) }
            union Bits { a: u8, pub(self) b: [u16; 2] }
            pub type Call<'a> = for<'b> fn(&'b u8, (u8, u16)) -> &'b u8;
            static mut TOTAL: u8 = 0;
            pub trait Shape<T>: Clone + 'static where T: Sized {
                const SIDES: u8; type Unit: Iterator<Item = T> + Send;
                fn area(self: Box<Self>, mut a: T, _: Self::Unit) -> <Self::Unit as Iterator>::Item;
            }
            impl<'a, T: Clone + Send + ?Sized> Lamp<'a, T> where for<'b> &'b T: Shape<u8>, 'a: 'static {
                pub fn glow<F>(&mut self, mut f: F) -> impl Iterator<Item = &'a T> + 'a where F: FnMut(T) -> ! { loop {} }
            }
            impl Iterator for Mode { type Item = u8; fn next(&mut self) -> Option<Self::Item> { None } }
            pub(in crate::inner) mod inner { pub(super) fn deep(x: impl Into<String>, y: ::std::string::String) {} }
            pub async unsafe fn run() {}
            pub const extern "C" fn flat(_: u8) {}
            pub unsafe trait Risky {}
            unsafe impl Risky for Mode {}
        "#;
        let ploke = ploke_items(package(source).path()).expect("items");
        assert_eq!(differing(&expected(source), &ploke), []);
        let changed = source.replace("a: u8, pub(self)", "a: i8, pub(self)");
        let [(item, left, right)] = &differing(&expected(&changed), &ploke)[..] else {
            panic!("one difference");
        };
        assert_eq!(item, "union crate::Bits");
        assert_ne!(parts_of(left)["fields"], parts_of(right)["fields"]);
    }

    #[test]
    fn items_of_test_builds_are_left_out() {
        let dir = package(&format!(
            "{PLAIN}\n#[cfg(test)] mod tests;\n#[cfg(all(test, unix))] fn helper() {{}}\n#[test] fn alone() {{}}\n\
             impl Colour {{ #[cfg(test)] fn only_tests() {{}} #[cfg(test)] const TESTS: u8 = 1; #[cfg(windows)] fn nowhere() {{}} }}\n"
        ));
        let tests = "mod nested { fn a() {} }\n#[test] fn b() {}\n";
        std::fs::write(dir.path().join("src/tests.rs"), tests).expect("tests");
        let program = "fn main() {}\nmod part { pub struct Program; }\n";
        std::fs::write(dir.path().join("src/main.rs"), program).expect("program");
        let mut expected = expected(PLAIN);
        expected.insert("impl crate::<Colour>".to_string(), 1);
        let ploke = ploke_items(dir.path()).expect("items");
        assert_eq!(by_name(&ploke), by_name(&expected));
    }

    #[test]
    fn a_missing_item_is_reported() {
        let mut fewer = expected(PLAIN);
        fewer.retain(|item, _| split(item).0 != "fn crate::inner::deep");
        let missing = by_name(&minus(&expected(PLAIN), &fewer));
        assert_eq!(
            missing,
            Items::from([("fn crate::inner::deep".to_string(), 1)])
        );
        assert!(minus(&fewer, &expected(PLAIN)).is_empty());
    }

    #[test]
    fn test_packages_are_removed_from_the_manifest() {
        let manifest = "[features]\ntest = [\"suite/all\", \"real/all\"]\n[dependencies]\nreal = \"1\"\n\
                        [dev-dependencies]\nsuite = \"1\"\n[target.'cfg(unix)'.dev-dependencies]\nother = \"1\"\n";
        let left: toml::Table = without_test_packages(manifest).unwrap().parse().unwrap();
        assert_eq!(left["features"]["test"].as_array().unwrap().len(), 1);
        assert!(!left.contains_key("dev-dependencies"));
        assert!(left["target"]["cfg(unix)"].as_table().unwrap().is_empty());
    }
}

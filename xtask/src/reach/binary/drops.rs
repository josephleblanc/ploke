//! `--binary --drops`: what the `Drop` impls of outside packages reach by themselves. What they do for a type of somebody else that
//! they hold (`Shared<T>`) is left out: that depends on `T`, and counts where the types are known.
//!
//! Only impls that the programs use are here.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use cargo_metadata::{MetadataCommand, PackageId};
use itertools::Itertools;

use super::program::{Entry, Program};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// For each package, by its name in code, itself and all packages that it can use.
pub struct Below(HashMap<String, HashSet<String>>);

impl Below {
    pub fn read(root: &Path) -> Result<Self, XtaskError> {
        let target = "x86_64-unknown-linux-gnu";
        let options = ["--locked", "--offline", "--filter-platform", target];
        let metadata = MetadataCommand::new()
            .current_dir(root)
            .other_options(options.map(String::from))
            .exec()
            .map_err(|e| failed("cargo metadata", e))?;
        let resolve = metadata.resolve.as_ref();
        let resolve = resolve.ok_or_else(|| failed("cargo metadata", "no packages"))?;
        let name = |id: &PackageId| {
            let package = &metadata[id];
            let library = package.targets.iter().find(|target| target.is_lib());
            let name = library.map_or(package.name.to_string(), |target| target.name.to_string());
            name.replace('-', "_")
        };
        let mut uses: HashMap<String, HashSet<String>> = HashMap::new();
        for node in &resolve.nodes {
            let own = uses.entry(name(&node.id)).or_default();
            own.extend(node.dependencies.iter().map(name));
        }
        let below = |package: &String| {
            let mut found = HashSet::from([package.clone()]);
            let mut next = vec![package];
            while let Some(package) = next.pop() {
                for used in uses.get(package).into_iter().flatten() {
                    if found.insert(used.clone()) {
                        next.push(used);
                    }
                }
            }
            found
        };
        let all = uses.keys().map(|package| (package.clone(), below(package)));
        Ok(Self(all.collect()))
    }

    /// Whether code of `package` can know `other`. Yes for a name that is no package here.
    pub fn has(&self, package: &str, other: &str) -> bool {
        let below = self.0.get(package);
        !self.0.contains_key(other) || below.is_none_or(|below| below.contains(other))
    }
}

/// What an impl or a package reaches, the worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Nothing,
    Unknown,
    /// Only code that is not written in Rust, or the end of the process.
    Foreign,
    OnList,
}

impl Class {
    const ALL: [Self; 4] = [Self::OnList, Self::Foreign, Self::Unknown, Self::Nothing];

    fn of(reached: &BTreeSet<Entry>) -> Self {
        let class = |entry: &Entry| match entry {
            Entry::Unknown => Self::Unknown,
            Entry::Foreign(_) | Entry::Assembler => Self::Foreign,
            Entry::Door(door) => match &door.kind[..] {
                "foreign code" | "ends the process" => Self::Foreign,
                _ => Self::OnList,
            },
        };
        reached.iter().map(class).max().unwrap_or(Self::Nothing)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Nothing => "nothing on the list",
            Self::Unknown => "nothing found, something is unknown",
            Self::Foreign => "only foreign code or the end of the process",
            Self::OnList => "something else on the list",
        }
    }
}

pub fn print(programs: &[Program], below: &Below, ours: &HashSet<String>) {
    let mut impls: BTreeMap<(String, String), BTreeSet<Entry>> = BTreeMap::new();
    for program in programs {
        for (package, of, reached) in program.drops(below, ours) {
            impls.entry((package, of)).or_default().extend(reached);
        }
    }
    let mut packages: HashMap<&str, Class> = HashMap::new();
    let mut counts: BTreeMap<Class, usize> = BTreeMap::new();
    for ((package, of), reached) in &impls {
        let class = Class::of(reached);
        *counts.entry(class).or_default() += 1;
        let worst = packages.entry(package).or_insert(class);
        *worst = class.max(*worst);
        if class != Class::Nothing {
            println!("{of}: {}\n    {}", class.label(), reached.iter().join(", "));
        }
    }
    let mut own: BTreeMap<Class, usize> = BTreeMap::new();
    let mut with_below: BTreeMap<Class, usize> = BTreeMap::new();
    for (package, used) in below
        .0
        .iter()
        .filter(|(package, _)| !ours.contains(*package))
    {
        let class = packages.get(&package[..]).copied();
        *own.entry(class.unwrap_or(Class::Nothing)).or_default() += 1;
        let used = used.iter().filter_map(|used| packages.get(&used[..]));
        let class = used.copied().max().unwrap_or(Class::Nothing);
        *with_below.entry(class).or_default() += 1;
    }
    println!(
        "\n{:<46}{:>8}{:>10}{:>20}",
        "", "impls", "packages", "with all they use"
    );
    for class in Class::ALL {
        let of = |counts: &BTreeMap<_, _>| counts.get(&class).copied().unwrap_or(0);
        let (impls, own, with_below) = (of(&counts), of(&own), of(&with_below));
        println!("{:<46}{impls:>8}{own:>10}{with_below:>20}", class.label());
    }
    println!(
        "An impl that these programs do not use is not here. So \"nothing\" of a package is about those that they use."
    );
}

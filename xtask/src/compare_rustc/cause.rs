//! Why ploke lacks an item that rustc has.

use std::collections::BTreeMap;
use std::fmt;

use super::Ploke;
use super::origin::{Home, Maker, Origin};
use super::record::Recorded;

/// What ploke would have to do to have an item.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// Run the macro, or know what the compiler or the build script writes.
    Maker(Maker),
    /// Know the names that the build script sets. This is the condition that needs them.
    Condition(String),
}

/// The causes without the names, for the summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    OwnRules,
    PackageRules,
    StandardRules,
    BuiltIn,
    Derive,
    Internal,
    Procedural,
    Generated,
    Condition,
}

impl Kind {
    pub const ALL: [Self; 9] = [
        Self::OwnRules,
        Self::PackageRules,
        Self::StandardRules,
        Self::BuiltIn,
        Self::Derive,
        Self::Internal,
        Self::Procedural,
        Self::Generated,
        Self::Condition,
    ];

    /// The head of its column.
    pub fn short(self) -> &'static str {
        match self {
            Self::OwnRules => "own",
            Self::PackageRules => "package",
            Self::StandardRules => "std",
            Self::BuiltIn => "built-in",
            Self::Derive => "derive",
            Self::Internal => "internal",
            Self::Procedural => "proc",
            Self::Generated => "file",
            Self::Condition => "cfg",
        }
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Self::OwnRules => "`macro_rules!` of the package itself",
            Self::PackageRules => "`macro_rules!` of another package",
            Self::StandardRules => "`macro_rules!` of the standard library",
            Self::BuiltIn => "macro built into the compiler",
            Self::Derive => "derive built into the compiler",
            Self::Internal => "internal to the compiler, by what adds it",
            Self::Procedural => "procedural macro",
            Self::Generated => "file that the build script writes",
            Self::Condition => "`cfg` that the build script sets",
        }
    }
}

impl Cause {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Maker(Maker::Rules { home, .. }) => match home {
                Home::Own => Kind::OwnRules,
                Home::Package(_) => Kind::PackageRules,
                Home::Standard => Kind::StandardRules,
            },
            Self::Maker(Maker::BuiltIn { .. }) => Kind::BuiltIn,
            Self::Maker(Maker::Derive { .. }) => Kind::Derive,
            Self::Maker(Maker::Internal { .. }) => Kind::Internal,
            Self::Maker(Maker::Procedural { .. }) => Kind::Procedural,
            Self::Maker(Maker::Generated { .. }) => Kind::Generated,
            Self::Condition(_) => Kind::Condition,
        }
    }

    /// What is responsible, such as the name of the macro.
    pub fn name(&self) -> String {
        match self {
            Self::Maker(Maker::Rules { home, name }) => match home {
                Home::Package(package) => format!("{package}::{name}!"),
                Home::Own | Home::Standard => format!("{name}!"),
            },
            Self::Maker(Maker::BuiltIn { name }) => format!("{name}!"),
            Self::Maker(Maker::Derive { name }) => name.clone(),
            Self::Maker(Maker::Internal { writer }) => writer.clone(),
            Self::Maker(Maker::Procedural { package, name }) => format!("{package}::{name}"),
            Self::Maker(Maker::Generated { file }) => file.clone(),
            Self::Condition(condition) => condition.clone(),
        }
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind().meaning(), self.name())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Missing {
    pub item: String,
    pub count: usize,
    pub cause: Cause,
}

/// A missing item for which rustc's list gives no cause. That is a fault in ploke or in the list.
#[derive(Debug, PartialEq, Eq)]
pub enum Unexplained {
    /// The item is written in a file, under no `cfg` that ploke does not know.
    Written { item: String, count: usize },
    /// ploke has some of the items with this name, and those it lacks may be from either cause.
    Undecided {
        item: String,
        found: usize,
        causes: Vec<Cause>,
    },
}

impl fmt::Display for Unexplained {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Written { item, count } => write!(
                f,
                "{count} {item}: no cause, since it is written in a file under no `cfg` of a build script"
            ),
            Self::Undecided {
                item,
                found,
                causes,
            } => {
                write!(f, "{item}: ploke has {found} of those with these causes:")?;
                causes.iter().try_for_each(|cause| write!(f, " {cause};"))
            }
        }
    }
}

/// The items of rustc that ploke lacks, each with its cause where there is one.
pub fn missing(rustc: &Recorded, ploke: &Ploke) -> (Vec<Missing>, Vec<Unexplained>) {
    let (mut missing, mut unexplained) = (Vec::new(), Vec::new());
    for (item, origins) in rustc.iter() {
        let mut written = 0;
        let mut causes: BTreeMap<Cause, usize> = BTreeMap::new();
        for (origin, count) in origins {
            match cause(origin, ploke) {
                Some(cause) => *causes.entry(cause).or_default() += count,
                None => written += count,
            }
        }
        let item = item.to_string();
        let found = *ploke.items.get(&item).unwrap_or(&0);
        if found < written {
            unexplained.push(Unexplained::Written {
                item: item.clone(),
                count: written - found,
            });
        }
        // ploke has those that are written, and then some of the others, such as a function that
        // an attribute macro only decorates.
        let found = found.saturating_sub(written);
        if found >= causes.values().sum() {
            continue;
        }
        if found > 0 && causes.len() > 1 {
            unexplained.push(Unexplained::Undecided {
                item,
                found,
                causes: causes.into_keys().collect(),
            });
            continue;
        }
        missing.extend(causes.into_iter().map(|(cause, count)| Missing {
            item: item.clone(),
            count: count - found,
            cause,
        }));
    }
    (missing, unexplained)
}

/// Why ploke cannot have an item of this origin. Conditions come first: as long as one does not
/// hold for ploke, running the macro would not help.
fn cause(origin: &Origin, ploke: &Ploke) -> Option<Cause> {
    let unknown = |condition: &&String| !ploke.cfg.includes_without_tests(&[condition]);
    let condition = origin.conditions.iter().find(unknown).cloned();
    let maker = || origin.maker.clone().map(Cause::Maker);
    condition.map(Cause::Condition).or_else(maker)
}

//! What tools say of links between packages: what an item uses of others, who uses it, and what a package depends on.
//!
//! The lists are cut short, since a model reads them. The counts never are.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_core::Answer;
use ploke_db::package_links::{
    Dependency, ModulePlace, PackageLinks, PackageUsers, UseKind, UserGap, Users, Uses,
    addresses_of, package_links, users_of, uses_of,
};
use ploke_db::{Database, DbError};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::get_code_edges::{NeighborGroup, group};
use crate::rag::utils::NodeKind;

/// How many names one list has in all.
const NAMES: usize = 40;
/// How many users of one package have their names, and how many places of `use` lines.
const FIRST: usize = 5;

/// What there is to say about an item and other packages, and about its users.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkInfo {
    /// Items of other loaded packages that its signature, fields and impls name, or the `use` lines of a module.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<PackageItems>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without_link: Vec<NoLink>,
    /// `None` for what is recorded for no item of its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_by: Option<UsersInfo>,
    /// For the root module of a package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<PackageInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageItems {
    /// `ploke-core 0.1.0`
    pub package: String,
    pub items: Vec<NeighborGroup>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_shown: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoLink {
    pub cause: String,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_shown: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsersInfo {
    /// Whether these are all users, or at least these.
    pub note: String,
    /// Items that name it in an impl, field or signature.
    pub users: usize,
    /// Modules with a `use` line for it.
    pub imports: usize,
    /// Those with the most users first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<UsersInPackage>,
    /// Those that name something that is called like it, where it is not known what that is. They are in no count above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub possible: Vec<PossibleUsers>,
    /// What else can hide users. Empty only if these are all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PossibleUsers {
    /// Why it is not known.
    pub cause: String,
    pub users: usize,
    pub imports: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub first: Vec<NeighborGroup>,
    /// How many users are not in `first`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_shown: usize,
    /// `src/lib.rs crate::inner`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported_in: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsersInPackage {
    pub package: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub impls: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fields: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub signatures: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub first: Vec<NeighborGroup>,
    /// How many users are not in `first`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub not_shown: usize,
    /// `src/lib.rs crate::inner`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imported_in: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub imports_not_shown: usize,
    /// How many modules have a `use` of all of a module that has the item.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub glob_imports: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageInfo {
    pub package: String,
    /// Loaded packages, so that their items can be looked up.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_loaded: Vec<String>,
    /// The loaded packages that depend on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

const ALL_NOTE: &str = "These are all users.";
const CALLS_NOTE: &str = "At least these: for a function, constant or static, only `use` lines are in this answer. Search the text for its name to find calls and paths.";
const AT_LEAST_NOTE: &str = "At least these: there can be more, see `possible` and `missing`. Search the text for its name to find those.";

impl LinkInfo {
    pub(super) fn find(
        db: &Database,
        kind: NodeKind,
        item: Uuid,
        crate_root: Option<Uuid>,
        root: &Path,
    ) -> Result<Self, DbError> {
        let Uses { items, gaps } = uses_of(db, item)?;
        let mut names_left = NAMES;
        let uses = items.into_iter().map(|(package, mut items)| {
            let count = items.len();
            items.truncate(names_left);
            names_left -= items.len();
            PackageItems {
                package: package.to_string(),
                not_shown: count - items.len(),
                items: group(items, root),
            }
        });
        let without_link = gaps.into_iter().map(|(cause, paths)| NoLink {
            cause: cause.to_string(),
            not_shown: paths.len().saturating_sub(FIRST),
            paths: paths.into_iter().take(FIRST).collect(),
        });
        let note = match kind {
            NodeKind::Function | NodeKind::Const | NodeKind::Static => CALLS_NOTE,
            _ => AT_LEAST_NOTE,
        };
        let used_by = match kind.is_assoc() {
            true => None,
            false => Some(users_info(db, users_of(db, item)?, note, root)?),
        };
        let package = crate_root.map(|id| package_links(db, id)).transpose()?;
        Ok(Self {
            uses: uses.collect(),
            without_link: without_link.collect(),
            used_by,
            package: package.flatten().map(package_info),
        })
    }
}

/// `open_note` is for users that are not all.
fn users_info(
    db: &Database,
    users: Answer<Users, UserGap>,
    open_note: &str,
    root: &Path,
) -> Result<UsersInfo, DbError> {
    let (known, gaps, note) = match &users {
        Answer::All(found) => (found, &[][..], ALL_NOTE),
        Answer::AtLeast(at_least) => (&at_least.found, at_least.gaps(), open_note),
    };
    let count = |users: &PackageUsers| users.items.len() + users.imports.len();
    let mut users: Vec<_> = known.iter().collect();
    users.sort_by_key(|(_, users)| std::cmp::Reverse(count(users)));
    let mut names_left = NAMES;
    let mut packages = Vec::new();
    for (package, users) in &users {
        let of_kind = |kind| {
            let all = users.items.values();
            all.filter(|kinds| kinds.contains(&kind)).count()
        };
        // Impls and fields come first, since an edit breaks those most often
        let mut first: Vec<_> = users.items.iter().map(|(id, kinds)| (kinds, id)).collect();
        first.sort();
        let first = first.into_iter().take(FIRST.min(names_left));
        let first: BTreeSet<_> = first.map(|(_, id)| *id).collect();
        names_left -= first.len();
        let imports = users.imports.iter();
        packages.push(UsersInPackage {
            package: package.to_string(),
            impls: of_kind(UseKind::Impl),
            fields: of_kind(UseKind::Field),
            signatures: of_kind(UseKind::Signature),
            not_shown: users.items.len() - first.len(),
            first: group(addresses_of(db, &first)?, root),
            imported_in: imports
                .take(FIRST)
                .map(|place| shown(place, root))
                .collect(),
            imports_not_shown: users.imports.len().saturating_sub(FIRST),
            glob_imports: users.globs.len(),
        });
    }
    let mut possible = Vec::new();
    let mut missing = Vec::new();
    for gap in gaps {
        let UserGap::Names { cause, users } = gap else {
            missing.push(gap.to_string());
            continue;
        };
        let items = users.values().flat_map(|users| users.items.keys());
        let imports = users.values().flat_map(|users| &users.imports);
        let count = items.clone().count();
        let first: BTreeSet<_> = items.take(FIRST).copied().collect();
        possible.push(PossibleUsers {
            cause: cause.to_string(),
            users: count,
            imports: imports.clone().count(),
            not_shown: count - first.len(),
            first: group(addresses_of(db, &first)?, root),
            imported_in: imports
                .take(FIRST)
                .map(|place| shown(place, root))
                .collect(),
        });
    }
    Ok(UsersInfo {
        note: note.to_string(),
        users: users.iter().map(|(_, users)| users.items.len()).sum(),
        imports: users.iter().map(|(_, users)| users.imports.len()).sum(),
        packages,
        possible,
        missing,
    })
}

fn shown(place: &ModulePlace, root: &Path) -> String {
    let file = place.file_path.strip_prefix(root);
    let file = file.unwrap_or(&place.file_path).display();
    format!("{file} {}", place.module_path.join("::"))
}

/// The same package can have a line for the code and one for tests.
fn package_info(links: PackageLinks) -> PackageInfo {
    let mut lines = BTreeMap::<String, (bool, bool, bool)>::new();
    for Dependency {
        package,
        version,
        name,
        is_dev,
        is_optional,
        is_loaded,
    } in links.depends_on
    {
        let version = version.map_or(String::new(), |version| format!(" {version}"));
        let mut line = format!("{package}{version}");
        if name != package.replace('-', "_") {
            line += &format!(" as {name}");
        }
        let known = lines.entry(line).or_insert((is_loaded, true, true));
        known.1 &= is_dev;
        known.2 &= is_optional;
    }
    let (mut depends_on, mut not_loaded) = (Vec::new(), Vec::new());
    for (mut line, (is_loaded, is_dev, is_optional)) in lines {
        if is_dev {
            line += " (tests only)";
        }
        if is_optional {
            line += " (optional)";
        }
        let list = if is_loaded {
            &mut depends_on
        } else {
            &mut not_loaded
        };
        list.push(line);
    }
    let used_by = links
        .used_by
        .into_iter()
        .map(|(package, is_dev)| match is_dev {
            true => format!("{package} (tests only)"),
            false => package.to_string(),
        });
    PackageInfo {
        package: links.package.to_string(),
        depends_on,
        not_loaded,
        used_by: used_by.collect(),
    }
}

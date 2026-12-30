//! What each import and each path in a signature leads to.
//!
//! rustc prints its tree of items after names are resolved, with `-Zunpretty=hir-tree`. That is the only output with
//! private imports in it: rustdoc drops them. It is text for people, as indented lines, so [`Reader`] knows only
//! the few lines it needs, and saves what they say. Items inside bodies are passed over.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::BufRead;
use std::path::Path;

use itertools::Itertools;

use super::failed;
use crate::error::XtaskError;

const SAVED: &str = "tests/rustc_links";
/// The definition of a type that the language has.
const PRIMITIVE: &str = "primitive";
const SELF: &str = "Self";

/// An import by its module and name, or a path in the signature of an item. The item is given by its path, or, for impls and
/// what is in them, by the place where it ends: `src/lib.rs:12:2`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    Import { module: String, name: String },
    Path { item: String, path: String },
}

/// The definitions of each name, by their paths. Those of this package start with `crate`. An import can have one of each kind.
pub type Links = BTreeMap<Name, BTreeSet<String>>;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Difference {
    pub same: usize,
    /// Leads out of the package, and ploke has no link, as is right today.
    pub outside: usize,
    /// `T` in `T::Out`, which is one path in ploke, and in `<T: Clone>`, which is no path there.
    pub projections: usize,
    /// ploke has no such name: the item was not found, or the path is written otherwise.
    pub unseen: Vec<(Name, BTreeSet<String>)>,
    pub missing: Vec<(Name, BTreeSet<String>)>,
    /// What rustc says, then what ploke says.
    pub wrong: Vec<(Name, BTreeSet<String>, BTreeSet<String>)>,
}

/// `ploke` has a name with an empty set if it knows it and has no link.
pub fn compare(rustc: &Links, ploke: &Links) -> Difference {
    let mut found = Difference::default();
    for (name, wanted) in rustc {
        if wanted.iter().all(|target| target == SELF) {
            continue; // ploke says which type that is
        }
        let Some(have) = ploke.get(name) else {
            let is_param = |path: &String| wanted.contains(&format!("param {path}"));
            if is_projection(name, ploke)
                || matches!(name, Name::Path { path, .. } if is_param(path))
            {
                found.projections += 1;
                continue;
            }
            found.unseen.push((name.clone(), wanted.clone()));
            continue;
        };
        let is_here =
            |target: &&String| target.starts_with("crate") || target.starts_with("param ");
        let here: BTreeSet<_> = wanted.iter().filter(is_here).cloned().collect();
        if *have == here {
            match here.is_empty() {
                true => found.outside += 1,
                false => found.same += 1,
            }
        } else if have.is_subset(&here) {
            found.missing.push((name.clone(), &here - have));
        } else {
            found
                .wrong
                .push((name.clone(), wanted.clone(), have.clone()));
        }
    }
    found
}

fn is_projection(name: &Name, ploke: &Links) -> bool {
    let Name::Path { item, path } = name else {
        return false;
    };
    let start = format!("{path}::");
    let mut later = ploke.range(name..).map_while(|(name, _)| match name {
        Name::Path { item: of, path } if of == item => Some(path),
        _ => None,
    });
    later.any(|path| path.starts_with(&start))
}

// ---- rustc ---------------------------------------------------------------------------------------

/// `DefId(0:36 ~ semver[c05e]::display::pad)` as `crate::display::pad`, and an item of another package under its name.
pub(super) fn definition(line: &str) -> Option<String> {
    let (_, id) = line.split_once("DefId(")?;
    let (number, rest) = id.split_once(" ~ ")?;
    let (package, rest) = rest.split_once('[')?;
    let (_, path) = rest.split_once(']')?;
    let end = path.find(')').unwrap_or(path.len());
    let package = if number.starts_with("0:") {
        "crate"
    } else {
        package
    };
    // `const _: () = { .. }` is no part of a path for ploke
    let mut names = path[..end]
        .split("::")
        .filter(|name| *name != "_" && !name.starts_with("_#"));
    Some(format!("{package}{}", names.join("::")))
}

/// `src/display.rs:121:1: 124:17 (#0)` as `src/display.rs:124:17`.
pub(super) fn end_of(span: &str) -> Option<String> {
    let (place, _) = span.rsplit_once(" (#")?;
    let (start, end) = place.rsplit_once(": ")?;
    let (file, _column) = start.rsplit_once(':')?;
    let (file, _line) = file.rsplit_once(':')?;
    Some(format!("{file}:{end}"))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines that are deeper than line `start`, or continue it.
fn block<'a>(lines: &'a [String], start: usize) -> &'a [String] {
    let depth = indent(&lines[start]);
    let inside = lines[start + 1..]
        .iter()
        .take_while(|line| indent(line) > depth);
    &lines[start + 1..start + 1 + inside.count()]
}

/// What `res:` in the lines of a path says: the definitions, of every kind for an import.
fn resolved(path: &[String]) -> BTreeSet<String> {
    let depth = path.first().map_or(0, |line| indent(line));
    let Some(at) = path
        .iter()
        .position(|line| indent(line) == depth && line.trim_start().starts_with("res: "))
    else {
        return BTreeSet::new();
    };
    let said = path[at].trim();
    if said.starts_with("res: SelfTy") {
        return BTreeSet::from([SELF.to_string()]);
    }
    if said.starts_with("res: PrimTy") {
        return BTreeSet::from([PRIMITIVE.to_string()]);
    }
    let lines = block(path, at);
    let mut all = BTreeSet::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(target) = definition(line).filter(|_| line.trim_start().starts_with("DefId("))
        else {
            continue;
        };
        // The kind stands in the line before, or has lines of its own, as `Ctor(..)` and `Macro(..)` do
        let of = lines[..index]
            .iter()
            .rev()
            .find(|before| indent(before) == indent(line));
        let kind = of.map_or("", |line| line.trim().trim_end_matches(','));
        match kind {
            "TyParam" => all.insert(format!(
                "param {}",
                target.rsplit("::").next().unwrap_or_default()
            )),
            // Constructors go with their struct or variant. The others are values
            "ConstParam" => false,
            // Constructors go with their struct or variant
            _ if target.contains("{constructor") => false,
            // `<I as Iterator>::Item`: ploke has the trait as a path of its own
            "AssocTy" => all.insert(
                target
                    .rsplit_once("::")
                    .map_or("", |(of, _)| of)
                    .to_string(),
            ),
            _ => all.insert(target),
        };
    }
    all
}

fn is_inside(path: &str, functions: &BTreeSet<String>) -> bool {
    let ends = path
        .match_indices("::")
        .map(|(end, _)| end)
        .chain([path.len()]);
    ends.into_iter().any(|end| functions.contains(&path[..end]))
}

/// Collects links from the lines that rustc prints, one item at a time.
#[derive(Default)]
struct Reader {
    links: Links,
    /// Where rustc wrote impls for `#[derive]`, and the functions. Names in either are not compared.
    derived: BTreeSet<String>,
    functions: BTreeSet<String>,
    /// The path of each item that is known by its place.
    origins: BTreeMap<String, String>,
}

impl Reader {
    fn read(lines: impl Iterator<Item = std::io::Result<String>>) -> std::io::Result<Links> {
        let mut reader = Self::default();
        let mut item: Vec<String> = Vec::new();
        let mut in_bodies = false;
        for line in lines {
            let line = line?;
            if line.starts_with("DefId(") {
                reader.item(&std::mem::take(&mut item));
                in_bodies = false;
            }
            in_bodies |= line.starts_with("    bodies: ");
            if !in_bodies {
                item.push(line);
            }
        }
        reader.item(&item);
        let Self {
            mut links,
            derived,
            functions,
            origins,
        } = reader;
        links.retain(|name, _| match name {
            Name::Import { module, .. } => !is_inside(module, &functions),
            Name::Path { item, .. } => {
                let item_path = origins.get(item).unwrap_or(item);
                let around = item_path.rsplit_once("::").map_or("", |(around, _)| around);
                !derived.contains(item) && !is_inside(around, &functions)
            }
        });
        Ok(links)
    }

    fn item(&mut self, lines: &[String]) {
        let Some(item) = lines.first().and_then(|line| definition(line)) else {
            return;
        };
        // The fields of the item itself
        let own = |start: &str| {
            let found = lines
                .iter()
                .find(|line| indent(line) == 16 && line.trim_start().starts_with(start));
            found.map(|line| {
                line.trim()
                    .trim_start_matches(start)
                    .trim_end_matches(',')
                    .to_string()
            })
        };
        if own("kind: ").is_some_and(|kind| kind == "Use(") {
            let module = item.split("::{use#").next().unwrap_or_default().to_string();
            return self.imports(lines, &module);
        }
        if own("kind: ").is_some_and(|kind| kind.starts_with("Fn")) {
            self.functions.insert(item.clone());
        }
        let item = match item.contains('{') {
            false => item,
            true => match own("span: ").and_then(|span| end_of(&span)) {
                // A macro of another package has it. ploke puts such items at the call
                Some(place) if !place.starts_with('/') => {
                    self.origins.insert(place.clone(), item);
                    place
                }
                _ => return,
            },
        };
        for (index, line) in lines.iter().enumerate() {
            if line.trim() != "Path {" && line.trim() != "path: Path {" {
                continue;
            }
            let path = block(lines, index);
            let depth = indent(line);
            let names = path.iter().filter(|line| indent(line) == depth + 12);
            let names = names.filter_map(|line| line.trim().strip_prefix("ident: "));
            let names = names.map(|name| name.split('#').next().unwrap_or_default());
            let text = names.filter(|name| !name.contains("{{root}}")).join("::");
            // An `impl Trait` parameter is a path of its own to rustc
            let targets = resolved(path);
            let is_type_of_trait = path
                .iter()
                .any(|line| indent(line) == depth + 8 && line.trim() == "AssocTy,");
            let text = match text.rsplit_once("::") {
                Some((of_trait, _)) if is_type_of_trait => of_trait.to_string(),
                _ => text,
            };
            if text.starts_with("impl ") || targets.is_empty() {
                continue;
            }
            // `$crate::marker::Copy` in the code of a derive that the language has
            if text
                .strip_prefix("$crate")
                .is_some_and(|rest| targets.contains(&format!("core{rest}")))
            {
                self.derived.insert(item.clone());
            }
            let name = Name::Path {
                item: item.clone(),
                path: text,
            };
            self.links.entry(name).or_default().extend(targets);
        }
    }

    fn imports(&mut self, lines: &[String], module: &str) {
        for (index, line) in lines.iter().enumerate() {
            if line.trim() != "prefix: Path {" {
                continue;
            }
            let path = block(lines, index);
            let after = &lines[index + 1 + path.len()..];
            let mut after = after
                .iter()
                .skip_while(|line| !line.trim().starts_with("kind: "));
            if after
                .next()
                .is_none_or(|kind| kind.trim() != "kind: Single(")
            {
                continue;
            }
            let name = after
                .next()
                .and_then(|line| line.trim().split(['#', ',']).next());
            let targets = resolved(path);
            let name = match name {
                // `use core::fmt::{self}` makes the name `fmt`
                Some("self") => targets
                    .first()
                    .and_then(|target| target.rsplit("::").next()),
                name => name,
            };
            let name = Name::Import {
                module: module.to_string(),
                name: name.unwrap_or_default().to_string(),
            };
            self.links.entry(name).or_default().extend(targets);
        }
    }
}

/// Saves the links in what rustc prints for a package.
pub fn record(package: &str, printed: impl BufRead) -> Result<(), XtaskError> {
    let links = Reader::read(printed.lines()).map_err(|e| failed(package, e))?;
    let mut text = String::from(
        "# Kind, module or item, name or path, definitions. See `xtask/src/compare_rustc/links.rs`\n",
    );
    for (name, targets) in &links {
        let (kind, place, name) = match name {
            Name::Import { module, name } => ("use", module, name),
            Name::Path { item, path } => ("path", item, path),
        };
        let targets = targets.iter().join(" | ");
        writeln!(text, "{kind}\t{place}\t{name}\t{targets}").expect("write to a string");
    }
    std::fs::create_dir_all(SAVED).map_err(|e| failed(SAVED, e))?;
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
    println!("{}: {} names", path.display(), links.len());
    Ok(())
}

pub fn saved(package: &str) -> Result<Links, XtaskError> {
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut links = Links::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let [kind, place, name, targets] = line.split('\t').collect_vec()[..] else {
            return Err(failed(path.display(), format!("cannot read line `{line}`")));
        };
        let (place, name) = (place.to_string(), name.to_string());
        let name = match kind {
            "use" => Name::Import {
                module: place,
                name,
            },
            _ => Name::Path {
                item: place,
                path: name,
            },
        };
        let targets = targets.split(" | ").filter(|target| !target.is_empty());
        links.insert(name, targets.map(str::to_string).collect());
    }
    Ok(links)
}

// ---- ploke ---------------------------------------------------------------------------------------

/// The place after the last character of an item, as rustc prints it.
pub fn end_place(
    root: &Path,
    file: &Path,
    end: usize,
    texts: &mut HashMap<std::path::PathBuf, String>,
) -> Option<String> {
    let text = match texts.entry(file.to_path_buf()) {
        std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
        std::collections::hash_map::Entry::Vacant(new) => {
            new.insert(std::fs::read_to_string(file).ok()?)
        }
    };
    let before = text.get(..end)?;
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next()?.chars().count() + 1;
    Some(format!(
        "{}:{line}:{column}",
        file.strip_prefix(root).ok()?.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_definitions_are_read() {
        let local = "DefId(0:36 ~ semver[c05e]::display::pad),";
        assert_eq!(definition(local).as_deref(), Some("crate::display::pad"));
        let other = "DefId(2:13822 ~ core[699f]::fmt::Formatter),";
        assert_eq!(definition(other).as_deref(), Some("core::fmt::Formatter"));
        let span = "src/display.rs:121:1: 124:17 (#0)";
        assert_eq!(end_of(span).as_deref(), Some("src/display.rs:124:17"));
    }
}

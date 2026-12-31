//! `cargo xtask compare-rustc --calls <library>`: each `x.name()` in the libraries of the workspace in this folder, and
//! whether ploke names the method that rustc calls. `library` is the source of `std`.
//!
//! Only what ploke gives as a complete answer is judged, once for all of them and once for those that are only complete with
//! the records of other packages. rustc names a method by its path in the package that has it. In an impl without a trait
//! that path says the module and not the type, so there the package, the name and the module are compared. The rest is
//! printed as `unclear`. For an impl of a trait rustc says the trait and the type.
//!
//! With `--tests`, the libraries are built with their unit tests. Tests in files of their own are not read.

use std::collections::BTreeMap;
use std::path::Path;

use itertools::Itertools;
use syn_parser::KnownPackages;
use syn_parser::resolve::impls::{PackageRecords, StdRecord};

use super::bodies::{Place, Target, is_in, of_ploke, place_of};
use super::links::definition;
use super::members::{check_workspace, expanded, members};
use super::shape::Shape;
use super::{XtaskError, failed};

/// Runs rustc, and once more for its typed code. Of that only the functions are kept, each behind its place.
const WRAPPER: &str = r#"#!/bin/sh
"$@" || exit
case " $* " in
    *" --test "*) kind=tests;;
    *" --crate-type lib "*) kind=library;;
    *) exit 0;;
esac
case "$(dirname "$0")" in
    *-tests) [ $kind = tests ] || exit 0;;
    *) [ $kind = library ] || exit 0;;
esac
for argument in "$@"; do
    case "$argument" in metadata=*) unit=${argument#metadata=};; esac
done
file="$(dirname "$0")/$CARGO_PKG_NAME-$unit.rs"
# rustc holds all of the text in memory, and a machine without room for it stands still.
{ echo "// $*"; { (ulimit -v 7000000; RUSTC_BOOTSTRAP=1 "$@" -Zunpretty=thir-tree) 2> "$file.err" || echo "failed: $?"; } | awk '
    /^failed: / { print }
    /^ *ty: / { function_type = /^ *ty: FnDef\(/ ? substr($0, 1, 2000) : "" }
    /^ *span: / { place = $0 }
    /^ *ZstLiteral\(/ && function_type { print place "\t" function_type; function_type = "" }
'; } > "$file.new" && mv "$file.new" "$file"
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Judged {
    Wrong,
    /// The names are the same, and the module of rustc says nothing about the type.
    Unclear,
    Same,
}

#[derive(Default)]
struct Counts {
    same: usize,
    /// The one of rustc is in the list of ploke.
    listed: usize,
    unclear: usize,
    wrong: usize,
}

impl Counts {
    fn add(&mut self, judged: Judged, is_list: bool) {
        *match judged {
            Judged::Same if is_list => &mut self.listed,
            Judged::Same => &mut self.same,
            Judged::Unclear => &mut self.unclear,
            Judged::Wrong => &mut self.wrong,
        } += 1;
    }

    fn text(&self) -> String {
        let Self {
            same,
            listed,
            unclear,
            wrong,
        } = self;
        format!("{same:>7} {listed:>7} {unclear:>7} {wrong:>6}")
    }
}

/// The method that rustc calls: its path as [`definition`] gives it, and the first of its types. In a trait that is `Self`.
struct Called {
    path: String,
    first: Option<Shape>,
}

fn judge(rustc: &Called, own: &Target, library: &str) -> Judged {
    let names = rustc.path.split("::").collect_vec();
    let [package, modules @ .., above, name] = &names[..] else {
        return Judged::Wrong;
    };
    let in_impl = above.starts_with("{impl");
    let is_right = |right: bool| match right {
        true => Judged::Same,
        false => Judged::Wrong,
    };
    match own {
        Target::Here {
            of_trait: Some(of_trait),
            name: own,
            of,
        } => {
            // `impl Clone for Lamp` is here, and the trait is in another package.
            let is_place = *package == "crate" || of.is_some();
            let is_type = match (of, &rustc.first) {
                (Some(of), Some(first)) => first.is_alike(of),
                (Some(_), None) => false,
                (None, _) => true,
            };
            is_right(is_place && own == name && of_trait == above && is_type)
        }
        Target::Here { name: own, .. } => is_right(*package == "crate" && own == name && in_impl),
        Target::Outside(path) => {
            let [own_package, own_modules @ .., own_above, own_name] = &path[..] else {
                return Judged::Wrong;
            };
            let package = match *package {
                "crate" => library,
                package => package,
            };
            if own_name != name || !is_in(package, Some(own_package)) {
                return Judged::Wrong;
            }
            if !in_impl {
                return is_right(own_above == above);
            }
            let is_module = |module: &&str| {
                let is_type = own_above.to_lowercase() == module.replace('_', "");
                is_type || own_modules.iter().any(|own| own == module)
            };
            let is_root = modules.is_empty() && own_modules.is_empty();
            match is_root || modules.iter().any(is_module) {
                true => Judged::Same,
                false => Judged::Unclear,
            }
        }
        Target::Other => Judged::Wrong,
    }
}

/// What rustc calls at each place of a file of the member in `folder`, which is below the workspace.
fn of_rustc(text: &str, folder: &Path) -> BTreeMap<Place, Called> {
    let lines = text.lines().skip(1).filter_map(|line| {
        let (span, function) = line.split_once('\t')?;
        let (file, place) = place_of(span.trim().strip_prefix("span: ")?)?;
        let file = Path::new(&file).strip_prefix(folder).ok()?.to_str()?;
        let types = function.split_once("Binder { value: [");
        let called = Called {
            path: definition(function)?,
            first: types.and_then(|(_, types)| Shape::first_of(types)),
        };
        Some(((file.to_string(), place), called))
    });
    lines.collect()
}

pub(super) fn compare(std: StdRecord, has_tests: bool) -> Result<(), XtaskError> {
    let folder = match has_tests {
        true => check_workspace("calls-tests", WRAPPER, &["--lib", "--profile", "test"])?,
        false => check_workspace("calls", WRAPPER, &[])?,
    };
    let root = std::env::current_dir().map_err(|e| failed("this folder", e))?;
    let packages = KnownPackages::default();
    let mut records = None;
    let mut lines = Vec::new();
    let mut unclear: BTreeMap<String, usize> = BTreeMap::new();
    // The types that ploke names for the methods of each `{impl#3}` of another package.
    let mut of_impls: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut sums = [Counts::default(), Counts::default()];
    for (member, name) in members(&root)? {
        let features = packages
            .features_of_builds([(&*member, &*name, "")])
            .remove(0);
        let features = features.ok_or_else(|| failed(&name, "not in the build"))?;
        let rustc = expanded(&folder, &name)?;
        let wanted = match has_tests {
            true => features.tests,
            false => features.normal,
        };
        let rustc = rustc.iter().find(|one| one.features == wanted);
        let Some(rustc) = rustc else {
            lines.push(format!("{name:<20} no library with these features"));
            continue;
        };
        if let Some(status) = rustc.text.lines().find(|line| line.starts_with("failed: ")) {
            lines.push(format!("{name:<20} rustc gave no typed code, {status}"));
            continue;
        }
        let below = member.strip_prefix(&root).unwrap_or(&member);
        let rustc = of_rustc(&rustc.text, below);
        let before = of_ploke(&member, |_| Ok(None))?.method_calls;
        let ploke = of_ploke(&member, |context| {
            let records = records
                .get_or_insert_with(|| PackageRecords::new(&packages, context, Some(std.clone())));
            let known = records.known_to(context);
            known.map(Some).map_err(|e| failed(&name, e))
        })?;
        let library = name.replace('-', "_");
        let (mut all, mut new) = (Counts::default(), Counts::default());
        let (mut open, mut unseen) = (0, 0);
        for (place, targets) in &ploke.method_calls {
            let Some(wanted) = rustc.get(place) else {
                unseen += 1;
                continue;
            };
            let Some(targets) = targets else {
                open += 1;
                continue;
            };
            let judged = targets.iter().map(|own| judge(wanted, own, &library));
            let judged = judged.max().unwrap_or(Judged::Wrong);
            if let [Target::Outside(path)] = &targets[..]
                && let [.., of, _] = &path[..]
                && let Some((home, _)) = wanted.path.rsplit_once("::")
                && home.ends_with('}')
            {
                let home = home.replacen("crate::", &format!("{library}::"), 1);
                let types = of_impls.entry(home).or_default();
                *types.entry(of.clone()).or_default() += 1;
            }
            let is_list = targets.len() != 1;
            let is_new = !matches!(before.get(place), Some(Some(_)));
            all.add(judged, is_list);
            sums[0].add(judged, is_list);
            if is_new {
                new.add(judged, is_list);
                sums[1].add(judged, is_list);
            }
            let (file, place) = place;
            let sign = if is_new { "new" } else { "old" };
            let Called {
                path: wanted,
                first,
            } = wanted;
            match judged {
                Judged::Wrong => {
                    let first = first.as_ref().map(Shape::to_string);
                    let first = first.unwrap_or_default();
                    println!(
                        "{name}\twrong\t{sign}\t{file}:{place}\t{wanted}\t{first}\t{targets:?}"
                    );
                }
                Judged::Unclear => {
                    *unclear.entry(format!("{wanted}\t{targets:?}")).or_default() += 1;
                }
                Judged::Same => {}
            }
        }
        lines.push(format!(
            "{name:<20} {} {} {open:>7} {unseen:>7}",
            all.text(),
            new.text()
        ));
    }
    for (text, count) in unclear
        .iter()
        .sorted_by_key(|(_, count)| std::cmp::Reverse(**count))
    {
        println!("unclear\t{count}\t{text}");
    }
    // An impl is for one type, so with two names at least one is wrong.
    let several = of_impls.iter().filter(|(_, types)| types.len() > 1);
    several.for_each(|(home, types)| println!("several\t{home}\t{types:?}"));
    println!("{} impls without a trait in other packages", of_impls.len());
    println!(
        "{:<20} {:^30} {:^30}\n{:<20} {}{} {:>7} {:>7}",
        "",
        "all complete ones",
        "only with the records",
        "member",
        "   same  listed unclear  wrong ",
        "   same  listed unclear  wrong",
        "open",
        "unseen"
    );
    lines.iter().for_each(|line| println!("{line}"));
    println!("{:<20} {} {}", "all", sums[0].text(), sums[1].text());
    match sums[0].wrong {
        0 => Ok(()),
        wrong => Err(XtaskError::new(format!(
            "{wrong} calls lead elsewhere for rustc"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_method_is_found() {
        let outside = |path: &str| Target::Outside(path.split("::").map(str::to_string).collect());
        let called = |path: &str, first: Option<&str>| Called {
            path: path.to_string(),
            first: first.and_then(Shape::first_of),
        };
        let judged = |rustc: &str, own: &str| judge(&called(rustc, None), &outside(own), "own");
        let iterator = "core::iter::traits::iterator::Iterator::map";
        assert_eq!(judged(iterator, "std::iter::Iterator::map"), Judged::Same);
        assert_eq!(judged(iterator, "std::iter::Iterator::zip"), Judged::Wrong);
        assert_eq!(judged(iterator, "std::option::Option::map"), Judged::Wrong);
        assert_eq!(
            judged(iterator, "rayon::iter::Iterator::map"),
            Judged::Wrong
        );
        let option = "core::option::{impl#0}::map";
        assert_eq!(judged(option, "std::option::Option::map"), Judged::Same);
        assert_eq!(judged(option, "std::result::Result::map"), Judged::Unclear);
        let here = |of_trait: Option<&str>, of: Option<&str>| Target::Here {
            of_trait: of_trait.map(str::to_string),
            name: "go".to_string(),
            of: of.and_then(Shape::first_of),
        };
        let judged = |rustc: &str, of| judge(&called(rustc, None), &here(of, None), "own");
        assert_eq!(judged("crate::a::Walk::go", Some("Walk")), Judged::Same);
        assert_eq!(judged("crate::a::Walk::go", Some("Run")), Judged::Wrong);
        assert_eq!(judged("crate::a::Walk::go", None), Judged::Wrong);
        assert_eq!(judged("crate::a::{impl#1}::go", None), Judged::Same);
        assert_eq!(judged("core::ops::Walk::go", Some("Walk")), Judged::Wrong);
        let judged = |first, of| {
            let own = here(Some("Walk"), Some(of));
            judge(&called("core::ops::Walk::go", Some(first)), &own, "own")
        };
        assert_eq!(judged("a::Lamp, u8]", "crate::a::Lamp"), Judged::Same);
        assert_eq!(judged("a::Cup]", "crate::a::Lamp"), Judged::Wrong);
        assert_eq!(
            judged("&'{erased} a::Lamp]", "crate::a::Lamp"),
            Judged::Wrong
        );
    }
}

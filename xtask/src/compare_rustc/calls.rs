//! `cargo xtask compare-rustc --calls <library>`: each `x.name()` in the libraries of the workspace in this folder, and
//! whether ploke names the method that rustc calls. `library` is the source of `std`.
//!
//! Only what ploke gives as a complete answer is judged, once for all of them and once for those that are only complete with
//! the records of other packages. rustc names a method by its path in the package that has it. In an impl without a trait
//! that path says the module and not the type, so there the package, the name and the module are compared. The rest is
//! printed as `unclear`.

use std::collections::BTreeMap;
use std::path::Path;

use itertools::Itertools;
use syn_parser::KnownPackages;
use syn_parser::resolve::impls::{PackageRecords, StdRecord};

use super::bodies::{Place, Target, is_in, of_ploke, place_of};
use super::links::definition;
use super::members::{check_workspace, expanded, members};
use super::{XtaskError, failed};

/// Runs rustc, and once more for its typed code. Of that only the functions are kept, each behind its place.
const WRAPPER: &str = r#"#!/bin/sh
"$@" || exit
case " $* " in
    *" --test "*) exit 0;;
    *" --crate-type lib "*) ;;
    *) exit 0;;
esac
for argument in "$@"; do
    case "$argument" in metadata=*) unit=${argument#metadata=};; esac
done
file="$(dirname "$0")/$CARGO_PKG_NAME-$unit.rs"
{ echo "// $*"; RUSTC_BOOTSTRAP=1 "$@" -Zunpretty=thir-tree | awk '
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

/// `rustc`: as [`definition`] gives it.
fn judge(rustc: &str, own: &Target, library: &str) -> Judged {
    let names = rustc.split("::").collect_vec();
    let [package, modules @ .., above, name] = &names[..] else {
        return Judged::Wrong;
    };
    let in_impl = above.starts_with("{impl");
    let is_right = |right: bool| match right {
        true => Judged::Same,
        false => Judged::Wrong,
    };
    match own {
        Target::Here(of_trait, own) => {
            let same_trait = match of_trait {
                Some(of_trait) => of_trait == above,
                None => in_impl,
            };
            is_right(*package == "crate" && own == name && same_trait)
        }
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
fn of_rustc(text: &str, folder: &Path) -> BTreeMap<Place, String> {
    let lines = text.lines().skip(1).filter_map(|line| {
        let (span, function) = line.split_once('\t')?;
        let (file, place) = place_of(span.trim().strip_prefix("span: ")?)?;
        let file = Path::new(&file).strip_prefix(folder).ok()?.to_str()?;
        Some(((file.to_string(), place), definition(function)?))
    });
    lines.collect()
}

pub(super) fn compare(std: StdRecord) -> Result<(), XtaskError> {
    let folder = check_workspace("calls", WRAPPER)?;
    let root = std::env::current_dir().map_err(|e| failed("this folder", e))?;
    let packages = KnownPackages::default();
    let mut records = None;
    let mut lines = Vec::new();
    let mut unclear: BTreeMap<String, usize> = BTreeMap::new();
    let mut sums = [Counts::default(), Counts::default()];
    for (member, name) in members(&root)? {
        let features = packages.features_of_builds([(&*member, &*name, "")]).remove(0);
        let features = features.ok_or_else(|| failed(&name, "not in the build"))?;
        let rustc = expanded(&folder, &name)?;
        let rustc = rustc.iter().find(|one| one.features == features.normal);
        let Some(rustc) = rustc else {
            lines.push(format!("{name:<20} no library with these features"));
            continue;
        };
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
            match judged {
                Judged::Wrong => {
                    println!("{name}\twrong\t{sign}\t{file}:{place}\t{wanted}\t{targets:?}");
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
        let judged = |rustc: &str, own: &str| judge(rustc, &outside(own), "own");
        let iterator = "core::iter::traits::iterator::Iterator::map";
        assert_eq!(judged(iterator, "std::iter::Iterator::map"), Judged::Same);
        assert_eq!(judged(iterator, "std::iter::Iterator::zip"), Judged::Wrong);
        assert_eq!(judged(iterator, "std::option::Option::map"), Judged::Wrong);
        assert_eq!(judged(iterator, "rayon::iter::Iterator::map"), Judged::Wrong);
        let option = "core::option::{impl#0}::map";
        assert_eq!(judged(option, "std::option::Option::map"), Judged::Same);
        assert_eq!(judged(option, "std::result::Result::map"), Judged::Unclear);
        let here = |of: Option<&str>| Target::Here(of.map(str::to_string), "go".to_string());
        let judged = |rustc: &str, of| judge(rustc, &here(of), "own");
        assert_eq!(judged("crate::a::Walk::go", Some("Walk")), Judged::Same);
        assert_eq!(judged("crate::a::Walk::go", Some("Run")), Judged::Wrong);
        assert_eq!(judged("crate::a::Walk::go", None), Judged::Wrong);
        assert_eq!(judged("crate::a::{impl#1}::go", None), Judged::Same);
        assert_eq!(judged("core::ops::Walk::go", Some("Walk")), Judged::Wrong);
    }
}

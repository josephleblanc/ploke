//! Features that the build of the workspace turns on, and with which ploke did not read the package. Code under them runs,
//! and no fact is about it.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::Database;
use serde::Serialize;

use super::facts::{Facts, Gap, Reason};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// The features of one package. It has at least one.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Unread {
    on: Vec<String>,
    /// The build can have them: a package that could ask for them is not on this machine.
    not_known: Vec<String>,
}

/// By the name of the package, as code writes it.
pub fn read(db: &Database) -> Result<BTreeMap<String, Unread>, XtaskError> {
    let script = "?[package, name, in_build] := *crate_feature{owner_id: id, name, is_on: false, in_tests: false, in_build @ 'NOW'},
        in_build != false, *crate_context{id, name: package @ 'NOW'}";
    let mut found = BTreeMap::<String, Unread>::new();
    for row in db.raw_query(script).map_err(|e| failed(script, e))?.rows {
        let [Some(package), Some(name)] = [row[0].get_str(), row[1].get_str()] else {
            return Err(failed(script, format!("no names: {row:?}")));
        };
        let of = found.entry(package.replace('-', "_")).or_default();
        match row[2].get_bool() {
            Some(_) => of.on.push(name.to_string()),
            None => of.not_known.push(name.to_string()),
        }
    }
    Ok(found)
}

/// Such a feature can add a statement to any piece of its package, put another function in its place, or hide what it calls.
/// So each of them has a gap, and with it all that call them.
pub fn mark(db: &Database, facts: &mut Facts) -> Result<(), XtaskError> {
    let unread = read(db)?;
    for piece in &mut facts.pieces {
        let Some(Unread { on, not_known }) = unread.get(&piece.package) else {
            continue;
        };
        let runs = std::mem::replace(&mut piece.runs, Answer::All(Vec::new()));
        let (steps, mut gaps) = match runs {
            Answer::All(steps) => (steps, Vec::new()),
            Answer::AtLeast(more) => {
                let gaps = more.gaps().to_vec();
                (more.found, gaps)
            }
        };
        gaps.push(Gap {
            reason: Reason::UnreadFeature,
            name: on.iter().chain(not_known).join(", "),
            line: piece.line,
        });
        piece.runs = Answer::new(steps, gaps);
    }
    Ok(())
}

pub fn text(unread: &BTreeMap<String, Unread>) -> String {
    let title = "Features of the build with which ploke did not read the package. Nothing in these packages is clear";
    let mut text = title.to_string();
    for (package, Unread { on, not_known }) in unread {
        let unknown =
            (!not_known.is_empty()).then(|| format!("not known: {}", not_known.join(", ")));
        let on = (!on.is_empty()).then(|| on.join(", "));
        let line = on.into_iter().chain(unknown).join("; ");
        write!(text, "\n  {package}: {line}").expect("writing to a string");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lock file has a package that is not on disk, and nobody can tell what it asks of `far-lib`. Such a build cannot run,
    /// so this is no case for rustc.
    #[test]
    fn a_feature_that_the_build_can_have_is_a_gap_and_not_off() {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |file: &str, text: &str| {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("write");
        };
        let head = |name: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
        };
        let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"far-lib\"]\n";
        write("Cargo.toml", shared);
        let needs =
            "[dependencies]\nfar-lib = { path = \"../far-lib\" }\nploke-is-not-on-disk = \"1\"\n";
        write("app/Cargo.toml", &(head("app") + needs));
        write(
            "app/src/lib.rs",
            "pub fn go() { far_lib::run() }\npub fn alone() {}\n",
        );
        write(
            "far-lib/Cargo.toml",
            &(head("far-lib") + "[features]\nloud = []\n"),
        );
        let far = "pub fn run() { #[cfg(feature = \"loud\")] { std::process::abort() } }\n";
        write("far-lib/src/lib.rs", far);
        let registry = "registry+https://github.com/rust-lang/crates.io-index";
        let lock = format!(
            "version = 4\n\n\
             [[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"far-lib\", \"ploke-is-not-on-disk\"]\n\n\
             [[package]]\nname = \"far-lib\"\nversion = \"0.1.0\"\n\n\
             [[package]]\nname = \"ploke-is-not-on-disk\"\nversion = \"1.0.0\"\nsource = \"{registry}\"\n\
             dependencies = [\"far-lib\"]\n"
        );
        write("Cargo.lock", &lock);

        let (db, trees) =
            super::super::index(folder.path(), &Default::default()).expect("the database");
        let not_known = Unread {
            on: Vec::new(),
            not_known: vec!["loud".to_string()],
        };
        let unread = read(&db).expect("the features");
        assert_eq!(unread, BTreeMap::from([("far_lib".to_string(), not_known)]));

        let facts = super::super::stored::facts(
            &db,
            &trees,
            &Default::default(),
            super::super::facts::By::Text,
        );
        let facts = facts.expect("the facts");
        let run = facts.pieces.iter().find(|one| one.path == "far_lib::run");
        let (steps, gaps) = super::super::spread::parts(&run.expect("the function").runs);
        // The statement was left out, and is not taken for one that is off.
        assert!(steps.is_empty(), "{steps:?}");
        let reasons: Vec<_> = gaps.iter().map(|gap| gap.reason).collect();
        assert_eq!(
            reasons,
            [Reason::LeftOut, Reason::UnreadFeature],
            "{gaps:?}"
        );
    }
}

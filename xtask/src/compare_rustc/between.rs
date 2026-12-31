//! `cargo xtask compare-rustc --between [<member>...]`: what the code in the libraries of this workspace names, and the type of
//! each expression, where both can come from another member. [`super::bodies`] and [`super::typed`] compare, as for one package.
//!
//! Cargo checks the workspace for this, with the features of `cargo build --workspace`. What rustc prints is kept in
//! `target/compare-rustc/between`, and is made again for a member that changed.

use std::collections::BTreeSet;
use std::process::ChildStdout;

use ploke_transform::transform::Together;
use syn_parser::{ParseWorkspaceConfig, parse_workspace_with_packages};

use super::bodies::{Bodies, Elsewhere, Library};
use super::members::{features_in, members};
use super::*;
use crate::reach::crates_of;

/// Runs rustc, and for a library twice more for what it knows of the code. The text can be gigabytes. The file with the
/// arguments comes last, so it is only there if the others are whole. A library that is too large for the memory has none.
const WRAPPER: &str = r#"#!/bin/sh
"$@" || exit
case " $* " in
    *" --test "*) exit 0;;
    *" --crate-type lib "*|*" --crate-type rlib "*|*" --crate-type proc-macro "*) ;;
    *) exit 0;;
esac
for argument in "$@"; do
    case "$argument" in metadata=*) unit=${argument#metadata=};; esac
done
[ -n "$unit" ] || exit 0
file="$(dirname "$0")/$CARGO_PKG_NAME-$unit"
rm -f "$file.args"
for tree in hir thir; do
    { RUSTC_BOOTSTRAP=1 "$@" -Zunpretty=$tree-tree 2>"$file.err"; echo $? >"$file.status"; } | gzip -1 >"$file.$tree.gz"
    [ "$(cat "$file.status")" = 0 ] || { rm -f "$file".*.gz; exit 0; }
done
rm -f "$file.err" "$file.status"
echo "$*" >"$file.args"
"#;

/// The library of a member, as rustc was asked about it.
struct Asked {
    /// The name of the crate.
    name: String,
    /// The files with the answers, without what their names end with.
    files: PathBuf,
}

impl Asked {
    /// The newest one of the package `name` with these features.
    fn find(
        folder: &Path,
        name: &str,
        features: &BTreeSet<String>,
    ) -> Result<Option<Self>, XtaskError> {
        let mut newest = None;
        for entry in std::fs::read_dir(folder).map_err(|e| failed(folder.display(), e))? {
            let entry = entry.map_err(|e| failed(folder.display(), e))?;
            let path = entry.path();
            let stem = path.file_stem().and_then(|file| file.to_str());
            let of = stem.and_then(|file| file.rsplit_once('-'));
            let is_args = path.extension().is_some_and(|end| end == "args");
            if !is_args || of.is_none_or(|(package, _)| package != name) {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
            if features_in(&text) != *features {
                continue;
            }
            let time = entry.metadata().and_then(|about| about.modified());
            let time = time.map_err(|e| failed(path.display(), e))?;
            let name = text.split("--crate-name ").nth(1);
            let name = name.and_then(|rest| rest.split_whitespace().next());
            let name = name.ok_or_else(|| failed(path.display(), "no name of a crate"))?;
            if newest.as_ref().is_none_or(|(other, _)| *other < time) {
                let found = Self {
                    name: name.to_string(),
                    files: path.with_extension(""),
                };
                newest = Some((time, found));
            }
        }
        Ok(newest.map(|(_, found)| found))
    }

    /// `tree` is `hir` or `thir`.
    fn read<T>(
        &self,
        tree: &str,
        read: impl FnOnce(BufReader<ChildStdout>) -> Result<T, XtaskError>,
    ) -> Result<T, XtaskError> {
        let file = self.files.with_extension(format!("{tree}.gz"));
        let mut unpacking = Command::new("gzip");
        let unpacking = unpacking.arg("-dc").arg(&file).stdout(Stdio::piped());
        let mut unpacking = unpacking.spawn().map_err(|e| failed(file.display(), e))?;
        let text = unpacking.stdout.take().expect("stdout is a pipe");
        let found = read(BufReader::new(text))?;
        let status = unpacking.wait().map_err(|e| failed(file.display(), e))?;
        match status.success() {
            true => Ok(found),
            false => Err(failed(file.display(), "cannot be unpacked")),
        }
    }
}

fn check_workspace() -> Result<PathBuf, XtaskError> {
    let folder = Path::new("target/compare-rustc/between");
    let folder = std::path::absolute(folder).map_err(|e| failed(folder.display(), e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let wrapper = folder.join("rustc");
    std::fs::write(&wrapper, WRAPPER).map_err(|e| failed(wrapper.display(), e))?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| failed(wrapper.display(), e))?;
    let checked = Command::new("cargo")
        // Two of them at once can need more memory than there is
        .args(["check", "--workspace", "--jobs", "1"])
        .env("RUSTC_WORKSPACE_WRAPPER", &wrapper)
        .env_remove("RUSTC_BOOTSTRAP")
        .status();
    match checked.map_err(|e| failed("cargo", e))?.success() {
        true => Ok(folder),
        false => Err(failed("cargo check --workspace", "failed")),
    }
}

/// Without `chosen`, all members are compared. All are read in any case.
pub(super) fn compare(chosen: &[&str]) -> Result<(), XtaskError> {
    let folder = check_workspace()?;
    let known = known_packages()?;
    let mut asked = HashMap::new();
    let root = std::env::current_dir().map_err(|e| failed("this folder", e))?;
    for (member, name) in members(&root)? {
        let features = known.features_of_builds([(&*member, &name[..], "")]);
        let features = features.into_iter().next().flatten();
        let features = features.ok_or_else(|| failed(&name, "not in the build"))?;
        if let Some(found) = Asked::find(&folder, &name, &features.normal)? {
            asked.insert(name, found);
        }
    }

    let parsed = parse_workspace_with_packages(&root, &ParseWorkspaceConfig::default(), known)
        .map_err(|e| failed(root.display(), e))?;
    let crates = crates_of(&parsed)?;
    let together = Together::read(&crates).map_err(|e| failed(root.display(), e))?;
    let kept: HashSet<String> = asked.values().map(|own| own.name.clone()).collect();
    let mut elsewhere = Elsewhere::default();
    // Where the items in impls are, by the names that rustc has for them in other crates
    let mut places: HashMap<String, String> = HashMap::new();
    let mut libraries = Vec::new();
    for (at, (one, (graph, trees))) in parsed.crates.iter().zip(&crates).enumerate() {
        let package = &one.crate_context.name;
        let Some(own) = asked.get(package) else {
            eprintln!("{package}: not compared, rustc has printed nothing for its library");
            continue;
        };
        let library = Library::read(&root, graph, trees)?;
        elsewhere.add(&own.name, &library);
        let (paths, here) = own.read("hir", |text| bodies::read_hir(text, &kept))?;
        places.extend(here.iter().map(|(name, place)| {
            let name = bodies::name_in(&own.name, name);
            (name, bodies::name_in(&own.name, place))
        }));
        libraries.push((at, package, own, library, paths, here));
    }

    let mut counts = Vec::new();
    let mut types = TypeCounts::default();
    let mut methods: BTreeMap<_, usize> = BTreeMap::new();
    for (at, package, own, library, paths, here) in libraries {
        if !chosen.is_empty() && !chosen.contains(&&package[..]) {
            continue;
        }
        let code = together.code_of(at).map_err(|e| failed(package, e))?;
        let impls = together.impls_of(at).map_err(|e| failed(package, e))?;
        let ploke = library.code(code, &impls, &elsewhere)?;
        let read = |text| bodies::read_thir(text, paths, &kept);
        let mut rustc: Bodies = own.read("thir", read)?;
        for target in rustc.values_mut() {
            if let Some(place) = here.get(target).or_else(|| places.get(target)) {
                target.clone_from(place);
            }
        }
        let found = bodies::compare(&rustc, &ploke.said, &ploke.calls);
        counts.push(count_bodies(package, &ploke, &found));
        let whole = own.read("thir", bodies::read_whole_paths)?;
        for (place, answer) in bodies::judge_methods(&rustc, &whole, &ploke) {
            *methods.entry(answer).or_default() += 1;
            if !answer.starts_with("known, same") && answer.starts_with("known, ") {
                let (file, at) = place;
                let path = ploke.methods[place].join("::");
                let wanted = whole.get(place).or_else(|| rustc.get(place));
                println!(
                    "{package}\tmethod\t{file}:{at}\t{}\t{path}\t{answer}",
                    wanted.map_or("", String::as_str)
                );
            }
        }
        types.add(package, &own.read("thir", types::read)?, &ploke.types);
    }
    counts.iter().for_each(|line| eprintln!("{line}"));
    eprintln!("`x.name()` in these libraries, without what is in macro calls:");
    for (answer, count) in methods {
        eprintln!("  {count:>7}  {answer}");
    }
    types.finish()
}

//! `--mir`: rustc as the judge of the steps. It builds the standard library and writes down every call and every drop of each
//! function, also those that nobody wrote. Each has to be a step that ploke has, a question that the function asks its caller,
//! or stand in a function with a gap.
//!
//! rustc prints the place of an impl and ploke its type, so a call is compared by the name of the function and of its trait.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::Command;

use syn_parser::resolve::impls::{StdItem, StdRecord, StdRun};
use syn_parser::resolve::type_resolution_v2::bodies::StdRuns;

use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::reach::mir::{Body, last, read, type_and_trait, without_generics};

const FOLDER: &str = "target/compare-rustc/std-mir";
const MANIFEST: &str =
    "[package]\nname = \"std-mir\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n";

/// Where a function of the library is written.
pub struct Written {
    pub item: StdItem,
    pub file: PathBuf,
    pub lines: RangeInclusive<usize>,
}

/// The library is built as the one that comes with rustc: optimized, so without the checks of a debug build. The packages that
/// it needs are those of its own lock file, and Cargo fetches them if they are not there.
pub fn mir_of(packages: &[&str]) -> Result<Vec<Body>, XtaskError> {
    let folder = std::path::absolute(FOLDER).map_err(|e| failed(FOLDER, e))?;
    let write = |file: &str, text: &str| {
        std::fs::write(folder.join(file), text).map_err(|e| failed(file, e))
    };
    std::fs::create_dir_all(folder.join("src")).map_err(|e| failed(FOLDER, e))?;
    write("Cargo.toml", MANIFEST)?;
    write("src/lib.rs", "")?;
    let output = Command::new("cargo")
        .args(["build", "--release", "-Zbuild-std=std,panic_unwind"])
        .args(["--target", "x86_64-unknown-linux-gnu"])
        .current_dir(&folder)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .env(
            "RUSTFLAGS",
            "--emit=mir -Zmir-opt-level=0 -Zmir-include-spans=on -Ztrim-diagnostic-paths=no",
        )
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !output.status.success() {
        return Err(failed(FOLDER, String::from_utf8_lossy(&output.stderr)));
    }
    let mut bodies = Vec::new();
    for name in packages {
        let builds = folder.join("target/x86_64-unknown-linux-gnu/release/build");
        let builds = builds.join(name);
        let entries = |folder: &Path| -> Result<Vec<PathBuf>, XtaskError> {
            let all = std::fs::read_dir(folder).map_err(|e| failed(folder.display(), e))?;
            let all = all.map(|entry| entry.map(|entry| entry.path()));
            all.collect::<Result<_, _>>()
                .map_err(|e| failed(folder.display(), e))
        };
        let mut files = Vec::new();
        for build in entries(&builds)? {
            files.extend(entries(&build.join("out"))?);
        }
        files.retain(|file| file.extension().is_some_and(|end| end == "mir"));
        let [file] = &files[..] else {
            return Err(failed(builds.display(), format!("{} files", files.len())));
        };
        let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        bodies.extend(read(&text));
    }
    Ok(bodies)
}

/// The path below the folder of the library or of the registry.
fn below(file: &str) -> &str {
    let after = |name: &str| file.rsplit_once(name).map(|(_, rest)| rest);
    let registry = || {
        after("/registry/src/")?
            .split_once('/')
            .map(|(_, rest)| rest)
    };
    after("/library/").or_else(registry).unwrap_or(file)
}

/// The last name of a function, and that of its trait.
type Called = (Option<String>, String);

fn called(path: &str) -> Called {
    let (_, of_trait) = type_and_trait(path);
    let of_trait = of_trait.map(|name| last(name).to_string());
    (of_trait, last(path).to_string())
}

/// ploke writes `<Vec<T>>::len`, and a trait's own method as `Lit::lit`.
fn called_by(text: &str) -> Called {
    let (of_trait, name) = called(&without_generics(text));
    let before = text.rsplit_once("::").map(|(path, _)| last(path));
    let is_trait = |name: &&str| name.starts_with(|first: char| first.is_uppercase());
    let own = before.filter(|_| !text.starts_with('<')).filter(is_trait);
    (of_trait.or(own.map(str::to_string)), name)
}

/// What the steps of one function say.
#[derive(Default)]
struct Said {
    calls: HashSet<Called>,
    /// The last names of the types whose `Drop` runs.
    drops: HashSet<String>,
    has_pointer: bool,
    has_open_drop: bool,
    /// Of a value of which only the trait is said: `fn lock() -> impl Drop`.
    has_hidden_drop: bool,
}

impl Said {
    fn of(steps: &StdRuns, record: &StdRecord) -> Self {
        let mut said = Self::default();
        for run in &steps.runs {
            if let StdRun::Behind(..) = run {
                let text = record.text_of(run);
                let (of_trait, _) = text.split_once(" behind ").expect("as it is written");
                said.has_open_drop |= last(of_trait) == "Drop";
                said.has_hidden_drop |= text.contains("Drop behind impl ");
                said.has_pointer |= last(of_trait) == "FnOnce";
                let names = record.names_behind(run).into_iter();
                let of_trait = last(&without_generics(of_trait)).to_string();
                said.calls
                    .extend(names.map(|name| (Some(of_trait.clone()), name)));
            }
            for item in record.functions_of(run) {
                let text = record.text_of(&StdRun::One(item));
                let one = called_by(&text);
                if one == (Some("Drop".to_string()), "drop".to_string()) {
                    let text = without_generics(&text);
                    let (ty, _) = type_and_trait(&text);
                    said.drops.insert(last(ty).to_string());
                }
                said.calls.insert(one);
            }
        }
        said
    }
}

/// `T`, `F`, `<I as Iterator>::Item`: whoever calls knows it. Without what is in `<>`, the last one is `::Item`. rustc has
/// put the type in place of each that the function itself knows.
fn is_of_caller(ty: &str) -> bool {
    let ty = ty.trim_start_matches(['&', '*', ' ']);
    let ty = ty.trim_start_matches("mut ").trim_start_matches("const ");
    ty.starts_with("::")
        || (!ty.contains("::") && ty.starts_with(|first: char| first.is_uppercase()))
}

/// `T::Item` in the type of something that is dropped is no type with that name.
fn without_projections(ty: &str) -> String {
    let mut ty = ty.to_string();
    while let Some(end) = ty.find(">::") {
        let mut depth = 0;
        let start = ty[..=end].char_indices().rev().find(|(_, sign)| {
            depth += match sign {
                '>' => 1,
                '<' => -1,
                _ => 0,
            };
            depth == 0
        });
        let Some((start, _)) = start else { break };
        let rest = &ty[end + 3..];
        let name = rest.find(|sign: char| !(sign.is_alphanumeric() || sign == '_'));
        let rest = rest[name.unwrap_or(rest.len())..].to_string();
        ty.replace_range(start.., &format!("_{rest}"));
    }
    ty
}

/// `(usize, &mut Vec<u8>)` without the types behind a reference or pointer: dropping it leaves these as they are.
fn without_borrowed(ty: &str) -> String {
    let mut out = String::new();
    let mut depth: Option<i32> = None;
    let mut before = ' ';
    for sign in ty.chars() {
        depth = match (depth, sign) {
            (None, '&' | '*') => Some(0),
            (Some(0), ',' | ')' | ']' | '>') if before != '-' => None,
            (Some(at), '(' | '[' | '<') => Some(at + 1),
            (Some(at), ')' | ']' | '>') if before != '-' => Some(at - 1),
            (depth, _) => depth,
        };
        if depth.is_none() {
            out.push(sign);
        }
        before = sign;
    }
    out
}

/// Whether the type at this path has a `Drop`. rustc writes where it is defined and ploke where it can be used, so of all
/// types with the name it is one of those with the most words in common, and each of them counts.
fn can_drop(path: &str, types: &HashMap<&str, Vec<(&str, bool)>>) -> bool {
    let words = |path: &str| -> HashSet<String> {
        let words = path.split("::").flat_map(|name| name.split('_'));
        words.map(str::to_string).collect()
    };
    let own = words(path);
    let named = types.get(last(path)).into_iter().flatten();
    let named = named.map(|(path, has_drop)| {
        let other = words(path);
        let same = other.intersection(&own).count();
        ((same, std::cmp::Reverse(other.len() - same)), *has_drop)
    });
    let named: Vec<_> = named.collect();
    let most = named.iter().map(|(words, _)| *words).max();
    let mut nearest = named.iter().filter(|(words, _)| Some(*words) == most);
    nearest.any(|(_, has_drop)| *has_drop)
}

/// The place in `{closure@/file.rs:12:5: 12:9}`.
fn place_of_closure(ty: &str) -> Option<(&str, usize)> {
    let (_, place) = ty.split_once("closure@")?;
    let mut parts = place.split(':');
    Some((parts.next()?, parts.next()?.parse().ok()?))
}

#[derive(Default)]
struct Found {
    functions: usize,
    with_gap: usize,
    calls: usize,
    same: usize,
    asked: usize,
    drops: usize,
    /// What rustc has and ploke does not, beside a gap.
    missing: BTreeMap<String, Vec<String>>,
    /// The same in functions of which ploke claims to know everything.
    unsaid: BTreeMap<String, Vec<String>>,
    /// StdRuns that rustc has not.
    more: BTreeMap<String, Vec<String>>,
    /// Calls on an `impl Trait` that ploke does not say. The text does not tell who knows the type.
    opaque: BTreeMap<String, Vec<String>>,
}

pub fn compare<'b>(
    written: &[Written],
    steps: &HashMap<StdItem, StdRuns>,
    record: &StdRecord,
    rustc: &'b [Body],
) -> Result<(), XtaskError> {
    let name_of = |item: StdItem| record.text_of(&StdRun::One(item));
    let mut by_name: HashMap<(String, String), Vec<&Written>> = HashMap::new();
    for one in written {
        let file = one.file.display().to_string();
        let key = (
            last(&name_of(one.item)).to_string(),
            below(&file).to_string(),
        );
        by_name.entry(key).or_default().push(one);
    }
    let mut by_file: HashMap<String, Vec<&Written>> = HashMap::new();
    for one in written {
        let file = below(&one.file.display().to_string()).to_string();
        by_file.entry(file).or_default().push(one);
    }
    // Code inside of a function counts as its code, as it does for ploke: closures, and the functions that a macro call makes
    // in it. A written one is a function of its own.
    let around = |file: &str, line: usize| {
        let all = by_file.get(below(file)).into_iter().flatten();
        let all = all.filter(|one| one.lines.contains(&line));
        all.max_by_key(|one| *one.lines.start()).copied()
    };
    let mut bodies: BTreeMap<StdItem, Vec<&str>> = BTreeMap::new();
    let mut unknown = 0;
    // What `#[alloc_error_handler]` makes beside the function that it is on, and only the linker calls.
    let is_made = |body: &&Body| last(&body.name) != "__rust_alloc_error_handler";
    for body in rustc.iter().filter(is_made) {
        let key = (last(&body.name).to_string(), below(&body.file).to_string());
        let named = by_name.get(&key).into_iter().flatten();
        let fitting = named.filter(|one| one.lines.contains(&body.line));
        let fitting = fitting.max_by_key(|one| *one.lines.start()).copied();
        match fitting.or_else(|| around(&body.file, body.line)) {
            Some(one) => {
                // rustc has put the code of some small functions into this one. There it is compared already.
                let is_own = |(call, place): (&'b String, &Option<(String, usize)>)| {
                    let place = place.as_ref();
                    let other = place.and_then(|(file, line)| around(file, *line));
                    let is_inlined = other.is_some_and(|other| other.item != one.item);
                    (!is_inlined).then_some(call.as_str())
                };
                let calls = bodies.entry(one.item).or_default();
                calls.extend(body.calls.iter().zip(&body.places).filter_map(is_own));
            }
            None => unknown += 1,
        }
    }
    let mut types: HashMap<&str, Vec<(&str, bool)>> = HashMap::new();
    for (path, has_drop) in record.types_with_drop() {
        types.entry(last(path)).or_default().push((path, has_drop));
    }

    let mut found = Found::default();
    for (item, calls) in &bodies {
        let Some(steps) = steps.get(item) else {
            continue;
        };
        found.functions += 1;
        let has_gap = !steps.gaps.is_empty();
        found.with_gap += usize::from(has_gap);
        let place = name_of(*item);
        let inside = format!("::{}::", last(&place));
        let said = Said::of(steps, record);
        let bounds = record.asked_of_caller(*item);
        let mut seen = HashSet::new();
        let mut lost = |what: String| {
            let all = match has_gap {
                true => &mut found.missing,
                false => &mut found.unsaid,
            };
            all.entry(what).or_default().push(place.clone());
        };
        for call in calls {
            if let Some(ty) = call.strip_prefix("drop of ") {
                found.drops += 1;
                let ty = without_borrowed(&without_projections(ty));
                let paths = ty.split(|sign: char| !(sign.is_alphanumeric() || "_:".contains(sign)));
                for path in paths.filter(|path| can_drop(path, &types)) {
                    if !said.drops.contains(last(path)) && !said.has_hidden_drop {
                        lost(format!("drop of {path}"));
                    }
                }
                if ty.contains("dyn ") && !said.has_open_drop {
                    lost(format!("drop of {ty}"));
                }
                continue;
            }
            found.calls += 1;
            let one = called(call);
            seen.insert(one.clone());
            if said.calls.contains(&one) {
                found.same += 1;
                continue;
            }
            let (ty, of_trait) = type_and_trait(call);
            let is_asked = |name: &str| {
                let of = last(ty);
                let mut bounds = bounds.iter();
                bounds.any(|(ty, own)| last(&without_generics(ty)) == of && own == last(name))
            };
            if of_trait.is_some_and(|name| is_of_caller(ty) || is_asked(name)) {
                found.asked += 1;
                continue;
            }
            // The code of the closure, or of the function inside of this one, is compared as part of this one.
            let is_here = |(file, line)| around(file, line).is_some_and(|one| one.item == *item);
            let is_closure = of_trait.is_some() && place_of_closure(ty).is_some_and(is_here);
            let around_it = call.rsplit_once("::").map(|(path, _)| last(path));
            let is_inner =
                around_it == Some(last(&place)) || (of_trait.is_none() && call.contains(&inside));
            let is_own = || {
                let mut own = written.iter().filter(|other| other.item != *item);
                let name = last(call);
                own.any(|other| {
                    let text = name_of(other.item);
                    last(&text) == name && text.contains(&format!("{{fn {}}}", last(&place)))
                })
            };
            if is_closure || (is_inner && !is_own()) {
                found.same += 1;
                continue;
            }
            let is_function =
                of_trait.is_some_and(|name| ["Fn", "FnMut", "FnOnce"].contains(&last(name)));
            if is_function && ty.starts_with("dyn ") && said.has_pointer {
                found.same += 1;
                continue;
            }
            // `impl Fn()` in an argument is a parameter too. ploke has a step for one that the function makes itself.
            if of_trait.is_some() && ty.trim_start_matches("&mut ").starts_with("impl ") {
                found
                    .opaque
                    .entry((*call).to_string())
                    .or_default()
                    .push(place.clone());
                continue;
            }
            if (call.starts_with("move _") || call.starts_with("copy _")) && said.has_pointer {
                found.same += 1;
                continue;
            }
            lost((*call).to_string());
        }
        for run in &steps.runs {
            if let StdRun::One(item) = run {
                let text = name_of(*item);
                let one = called_by(&text);
                let is_drop = one.0.as_deref() == Some("Drop");
                if !is_drop && !seen.contains(&one) {
                    let all = found.more.entry(text).or_default();
                    all.push(place.clone());
                }
            }
        }
    }
    let count = |all: &BTreeMap<String, Vec<String>>| all.values().map(Vec::len).sum::<usize>();
    for (sign, all) in [
        ("more", &found.more),
        ("opaque", &found.opaque),
        ("missing", &found.missing),
        ("unsaid", &found.unsaid),
    ] {
        for (name, places) in all {
            println!("mir\t{sign}\t{}\t{name}\t{}", places.len(), places[0]);
        }
    }
    println!(
        "mir: {} functions compared, {} of them with a gap; {unknown} bodies of rustc that fit no function of ploke",
        found.functions, found.with_gap
    );
    println!(
        "mir: {} calls: {} are steps, {} ask the caller; {} drops; missing beside a gap {}, more than rustc {}, UNSAID {}",
        found.calls,
        found.same,
        found.asked,
        found.drops,
        count(&found.missing),
        count(&found.more),
        count(&found.unsaid)
    );
    match count(&found.unsaid) {
        0 => Ok(()),
        unsaid => Err(XtaskError::new(format!(
            "{unsaid} calls or drops of `std` that ploke does not say"
        ))),
    }
}

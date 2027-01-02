//! The lines of the list that lead into packages that were read. There a call has an item as its end and no path, so the item
//! has to know the line, whatever the path was that somebody wrote.
//!
//! A line that leads to nothing is an error: it would protect nothing, and nobody would see it. It is only told, and no error, if
//! something that was not read can have it, or if it is behind a feature that is off in the build. The packages are read again with
//! their features on to know that: see [`Listed::read`]. `reach/binary/doors.rs` asks rustc about each
//! line, also of packages that are not read.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use itertools::Itertools;
use ploke_db::Database;
use ploke_transform::schema::impls::IMPLS_OF_TYPES;
use ploke_transform::transform::{NamedItems, items_named};
use syn_parser::ParseWorkspaceConfig;

use super::lists::is_below;
use super::stored::{Id, Rows, id, text};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// `part[id, name, of]`: what is in the impls of `named[of]`, a type or trait, and in the trait itself. An alias is the type
/// behind it.
const PARTS: &str = "
behind[of, of] := named[of]
behind[of, item] := behind[of, alias], *type_alias{ id: alias, ty_id: name @ 'NOW' },
    *type_relation{ source_id: name, target_id: item, target_kind @ 'NOW' }, target_kind != 'GenericParam'
behind[of, item] := behind[of, alias], *type_alias{ id: alias, ty_id: name @ 'NOW' },
    from_crate[crate_id], *outside_user{ crate_id, target_id: item, source_id: name @ 'NOW' }
typed[item] := behind[_, item]
from_crate[id] := *crate_context{ namespace: id @ 'NOW' }
names_trait[of, of] := typed[of]
names_trait[of, name] := typed[of], from_crate[crate_id], *outside_user{ crate_id, target_id: of, source_id: name @ 'NOW' }
holds[of, of] := typed[of]
holds[of, id] := impl_of[of, id]
holds[of, id] := names_trait[of, name], *type_user{ target_id: name, role: 'ImplTrait', owner_id: id, depth @ 'NOW' }, depth == 0
?[id, name, of] := behind[of, item], holds[item, above], *method{ id, owner_id: above, name @ 'NOW' }
?[id, name, of] := behind[of, item], holds[item, above], *assoc_const{ id, owner_id: above, name @ 'NOW' }
:disable_magic_rewrite true
";

#[derive(Debug, Default)]
pub struct Listed {
    lines: HashMap<Id, String>,
    /// What to say about lines that lead to no item.
    pub notes: Vec<String>,
}

/// Features that packages were read without, by the name and the folder of each.
type Off = Vec<((String, PathBuf), Vec<String>)>;

/// Where lines of the list lead, in one graph.
#[derive(Default)]
pub struct Ends<'l> {
    items: HashMap<Id, String>,
    /// Each line about a package that was read, if it leads somewhere: `None`, or why it is not known where.
    found: BTreeMap<&'l str, Option<String>>,
    nowhere: Vec<&'l str>,
    /// About packages that were not read.
    unread: usize,
    unused: BTreeSet<String>,
}

/// The longer of two lines says what it is, as for paths.
fn put(lines: &mut HashMap<Id, String>, item: Id, line: &str) {
    let known = lines.entry(item).or_default();
    if known.len() < line.len() {
        *known = line.to_string();
    }
}

impl<'l> Ends<'l> {
    /// `owners` are the items with code, with their paths as pieces have them. `path_of` is that of a module.
    pub fn of(
        db: &Database,
        lines: &[&'l str],
        owners: &[(Id, String)],
        path_of: impl Fn(Id) -> String,
    ) -> Result<Self, XtaskError> {
        let mut ends = Self::default();
        // A line about `std` that names nothing is an error, as any other.
        let lost = super::std_named::missing(lines)?;
        if !lost.is_empty() {
            return Err(XtaskError::new(lost.join("\n")));
        }
        let read: HashSet<_> = owners.iter().map(|(_, path)| package_of(path)).collect();
        let used = Rows(db).of("?[name] := *dependency{ name @ 'NOW' }")?;
        let used: BTreeSet<_> = used.iter().map(|row| text(&row[0])).collect();
        // The types and traits that a line names, or one part of which.
        let mut types: BTreeMap<Id, Vec<(&str, Option<&str>)>> = BTreeMap::new();
        // Each line that leads to a module, by the path of that, and each other one by its own.
        let mut above = Vec::new();
        for line in lines.iter().copied() {
            let path: Vec<_> = line.split("::").map(str::to_string).collect();
            if path[0] == "std" {
                continue;
            }
            let named = items_named(db, &path).map_err(|e| failed(line, e))?;
            if named.is_empty() && !read.contains(&path[0][..]) {
                match used.contains(&path[0]) {
                    true => ends.unread += 1,
                    false => _ = ends.unused.insert(path[0].clone()),
                }
                continue;
            }
            // Code of the package itself can name what others cannot.
            above.push((line.to_string(), line));
            for end in named {
                match end {
                    NamedItems::Found { items, modules } => {
                        for item in items {
                            put(&mut ends.items, *item.as_bytes(), line);
                            types
                                .entry(*item.as_bytes())
                                .or_default()
                                .push((line, None));
                        }
                        above.extend(modules.iter().map(|id| (path_of(*id.as_bytes()), line)));
                        ends.found.insert(line, None);
                    }
                    NamedItems::InsideItem(item) => {
                        let name = line.rsplit("::").next();
                        types
                            .entry(*item.as_bytes())
                            .or_default()
                            .push((line, name));
                    }
                    NamedItems::Maybe(why) => {
                        ends.found.entry(line).or_insert(Some(why));
                    }
                    NamedItems::Nowhere(_) => {}
                }
            }
        }
        for (part, name, of) in parts(db, types.keys())? {
            for (line, wanted) in &types[&of] {
                if wanted.is_none_or(|wanted| wanted == name) {
                    put(&mut ends.items, part, line);
                    ends.found.insert(line, None);
                }
            }
        }
        for (owner, path) in owners.iter().filter(|_| !above.is_empty()) {
            for (_, line) in above.iter().filter(|(above, _)| is_below(path, above)) {
                put(&mut ends.items, *owner, line);
                ends.found.insert(line, None);
            }
        }
        let own = above.iter().map(|(_, line)| *line).unique();
        ends.nowhere = own.filter(|line| !ends.found.contains_key(line)).collect();
        Ok(ends)
    }
}

impl Listed {
    /// `again` reads the packages another time, and says where the lines lead then.
    ///
    /// A line that leads to nothing is only told if it leads to an item once features are on that are off in the build: it
    /// protects as soon as someone turns them on. In all other cases it is an error, also if that cannot be decided.
    pub fn read<'l>(
        db: &Database,
        ends: Ends<'l>,
        again: impl Fn(&ParseWorkspaceConfig, &[&'l str]) -> Result<Ends<'l>, XtaskError>,
    ) -> Result<Self, XtaskError> {
        let open = ends.found.iter();
        let open = open.filter_map(|(line, why)| Some((line, why.as_ref()?)));
        let mut notes: Vec<_> = open
            .map(|(line, why)| format!("  {line}: not found, and may be there, as {why}"))
            .collect();
        if !ends.nowhere.is_empty() {
            let off = features_off(db)?;
            for (line, features) in behind(&ends.nowhere, &off, again)? {
                notes.push(format!("  {line}: not there, as it is behind {features}"));
            }
        }
        if ends.unread > 0 {
            notes.push(format!(
                "  {} lines are about packages that were not read: compared with the paths in the code",
                ends.unread
            ));
        }
        if !ends.unused.is_empty() {
            notes.push(format!(
                "  No package here depends directly on {}",
                ends.unused.iter().format(", ")
            ));
        }
        Ok(Self {
            lines: ends.items,
            notes,
        })
    }

    /// The line that this item is, or is below.
    pub fn line_of(&self, item: &Id) -> Option<&str> {
        self.lines.get(item).map(String::as_str)
    }
}

/// The features that the packages were read without. That an optional dependency is one has no row if it is off.
fn features_off(db: &Database) -> Result<Off, XtaskError> {
    let script = "off[id, name] := *crate_feature{ owner_id: id, name, is_on: false, in_tests: false @ 'NOW' }
        off[id, name] := *dependency{ owner_id: id, name: key, is_optional: true @ 'NOW' }, name = key
        ?[package, root, name] := off[id, name], *crate_context{ id, name: package, root_path: root @ 'NOW' }";
    let rows = Rows(db).of(script)?;
    let rows = rows.iter().map(|row| {
        let package = text(&row[0]).replace('-', "_");
        ((package, PathBuf::from(text(&row[1]))), text(&row[2]))
    });
    Ok(rows.into_group_map().into_iter().sorted().collect())
}

/// The features that each of these lines is behind. All of them have to be.
fn behind<'l>(
    lines: &[&'l str],
    off: &Off,
    again: impl Fn(&ParseWorkspaceConfig, &[&'l str]) -> Result<Ends<'l>, XtaskError>,
) -> Result<BTreeMap<&'l str, String>, XtaskError> {
    let refused = |lines: &[&&str], why: &str| {
        let text = format!(
            "the package was read and has no such item{why}, so this line of the list protects nothing"
        );
        Err(failed(lines.iter().format(", "), text))
    };
    if off.is_empty() {
        return refused(&lines.iter().collect_vec(), "");
    }
    let all = off
        .iter()
        .map(|((_, folder), names)| (folder.clone(), names.clone()));
    let config = ParseWorkspaceConfig {
        more_features: &all.collect_vec(),
        ..Default::default()
    };
    let with_all = again(&config, lines)?;
    let is_there = |line: &&&str| matches!(with_all.found.get(**line), Some(None));
    let wrong: Vec<_> = lines.iter().filter(|line| !is_there(line)).collect();
    if !wrong.is_empty() {
        let open = wrong
            .iter()
            .find_map(|line| with_all.found.get(**line)?.as_ref());
        let open = open.map(|why| format!(", and that cannot be decided for all, as {why}"));
        let why = format!(
            ", also with all of its features{}",
            open.unwrap_or_default()
        );
        return refused(&wrong, &why);
    }
    // To name the features, only the package of the line is read, once with each.
    let mut enough: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for ((package, folder), names) in off {
        let own = lines.iter().copied();
        let own = own.filter(|line| line.split("::").next() == Some(package));
        let own = own.collect_vec();
        for name in names.iter().filter(|_| !own.is_empty()) {
            let config = ParseWorkspaceConfig {
                selected_crates: Some(&[folder]),
                more_features: &[(folder.clone(), vec![name.clone()])],
                ..Default::default()
            };
            for (line, why) in again(&config, &own)?.found {
                if why.is_none() {
                    enough.entry(line).or_default().insert(name);
                }
            }
        }
    }
    let named = lines.iter().map(|line| {
        let features = match enough.get(line) {
            Some(names) => format!("a feature that is off: {}", names.iter().join(" or ")),
            None => "several features that are off, or one of another package".to_string(),
        };
        (*line, features)
    });
    Ok(named.collect())
}

fn package_of(path: &str) -> &str {
    let path = path.trim_start_matches('<');
    path.split("::").next().unwrap_or(path)
}

/// Each with its name, and the one of `types` that it belongs to.
fn parts<'i>(
    db: &Database,
    types: impl Iterator<Item = &'i Id>,
) -> Result<Vec<(Id, String, Id)>, XtaskError> {
    let hex = |id: &Id| {
        id.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let types = types
        .map(|id| format!("[to_uuid('{}')]", hex(id)))
        .join(", ");
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let script = format!("named[of] <- [{types}]\n{IMPLS_OF_TYPES}{PARTS}");
    let rows = Rows(db).of(&script)?;
    let rows = rows
        .iter()
        .map(|row| Ok((id(&row[0])?, text(&row[1]), id(&row[2])?)));
    rows.collect()
}

#[cfg(test)]
pub mod tests {
    use syn_parser::KnownPackages;

    use super::*;
    use crate::reach::c_names::CNames;
    use crate::reach::facts::{Facts, PieceId, PieceKind, Reason};
    use crate::reach::lists::{Forbidden, Guard};
    use crate::reach::spread::{Verdict, spread};

    /// A workspace of `app` and these packages, each with its manifest after the first lines.
    fn workspace(packages: &[(&str, &str, &str)], app: &str) -> tempfile::TempDir {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |file: String, text: String| {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("write");
        };
        let names = packages.iter().map(|(name, ..)| *name);
        let members = names.clone().chain(["app"]);
        let members = members.map(|name| format!("{name:?}")).join(", ");
        write(
            "Cargo.toml".into(),
            format!("[workspace]\nresolver = \"2\"\nmembers = [{members}]\n"),
        );
        // Without a known release, nothing that `std` may do is certain.
        write(
            "rust-toolchain.toml".into(),
            "[toolchain]\nchannel = \"1.101.0\"\n".into(),
        );
        let needs = names.map(|name| format!("{name} = {{ path = \"../{name}\" }}\n"));
        let needs = format!("[dependencies]\n{}", needs.collect::<String>());
        for (name, more, code) in packages.iter().copied().chain([("app", &needs[..], app)]) {
            let head = "version = \"0.1.0\"\nedition = \"2021\"";
            write(
                format!("{name}/Cargo.toml"),
                format!("[package]\nname = \"{name}\"\n{head}\n{more}"),
            );
            write(format!("{name}/src/lib.rs"), code.to_string());
        }
        folder
    }

    /// The doors open nothing that is on the list by itself: only its line says what they are.
    pub fn verdicts(
        list: &str,
        packages: &[(&str, &str, &str)],
        app: &str,
    ) -> Result<BTreeMap<String, Verdict>, String> {
        let (facts, forbidden) = facts(list, packages, app)?;
        Ok(judge(&facts, &forbidden))
    }

    pub fn facts(
        list: &str,
        packages: &[(&str, &str, &str)],
        app: &str,
    ) -> Result<(Facts, Forbidden), String> {
        let folder = workspace(packages, app);
        let forbidden = Forbidden::parse(list).expect("a list");
        let facts = crate::reach::facts_of(folder.path(), &forbidden);
        let mut facts = facts.map_err(|e| format!("{e:?}"))?;
        // Some programs name a package that is nowhere. It could give the linker a name, so nothing in them is clear
        // (`each_package_of_the_build_is_asked` in `c_names.rs`). What these tests ask is what else is not known of a piece.
        assert!(
            facts.c_names.names().next().is_none(),
            "a name for the linker"
        );
        facts.c_names = CNames::of_no_build();
        Ok((facts, forbidden))
    }

    fn judge(facts: &Facts, forbidden: &Forbidden) -> BTreeMap<String, Verdict> {
        let spread = spread(facts, forbidden, &Guard::none(facts));
        all_of(facts, &spread)
    }

    fn all_of(facts: &Facts, spread: &crate::reach::spread::Spread) -> BTreeMap<String, Verdict> {
        let all = facts.pieces.iter().zip(&spread.reach);
        all.map(|(piece, reach)| (piece.path.clone(), reach.verdict))
            .collect()
    }

    /// `app` keeps the types that it was read with, and `far` has changed since.
    #[test]
    fn what_came_from_an_old_type_is_not_certain() {
        let far = |made: &str| {
            format!(
                "pub struct Quiet; impl Quiet {{ pub fn go(&self) {{}} }} pub struct Loud; impl Loud {{ pub fn go(&self) {{ door() }} }}
                pub fn door() {{}} pub fn quiet() {{}} pub fn make() -> &'static {made} {{ &{made} }}"
            )
        };
        let app = "fn by_type() { far::make().go() } fn by_name() { far::quiet() } fn door_by_name() { far::door() }";
        let forbidden = Forbidden::parse("[tasks]\nfar::door").expect("a list");
        for (first, then, wanted) in [
            ("Loud", "Quiet", Verdict::Forbidden),
            ("Quiet", "Loud", Verdict::Clear),
        ] {
            let folder = workspace(&[("far", "", &far(first))], app);
            let (db, trees) = crate::reach::index(folder.path(), &ParseWorkspaceConfig::default())
                .expect("an index");
            let judged = |trees| {
                let facts = crate::reach::stored::facts(&db, trees, &forbidden);
                let facts = facts.expect("the facts");
                let found = judge(&facts, &forbidden);
                ["by_type", "by_name", "door_by_name"].map(|name| found[&format!("app::{name}")])
            };
            let by_names = [Verdict::Clear, Verdict::Forbidden];
            let [by_type, others @ ..] = judged(&trees);
            assert_eq!((by_type, others), (wanted, by_names), "{first}");

            let far_folder = folder.path().join("far");
            std::fs::write(far_folder.join("src/lib.rs"), far(then)).expect("write");
            // `app` cannot be read again now.
            let known = syn_parser::KnownPackages::default();
            let read = |root: &std::path::Path| match root.ends_with("app") {
                true => Err(syn_parser::error::SynParserError::InternalState(
                    "broken".into(),
                )),
                false => syn_parser::parse_crate_with_packages(root, &known),
            };
            let stored = db.store_member(&far_folder, &known, &read).expect("stored");
            assert_eq!((stored.packages.len(), stored.unread.len()), (1, 1));
            let (_, trees) = crate::reach::index(folder.path(), &ParseWorkspaceConfig::default())
                .expect("an index");
            let [by_type, others @ ..] = judged(&trees);
            assert_eq!((by_type, others), (Verdict::CannotTell, by_names), "{then}");
        }
    }

    /// By the stored answers: `door..` is forbidden, `maybe..` can't be told, and the others are clear.
    #[test]
    fn the_types_say_what_runs_without_a_call() {
        let far = "pub fn door() {} pub fn quiet() {}";
        let app = "use std::ops::{Add, Deref};
            pub struct Loud(pub u8); pub struct Calm(pub u8);
            impl Loud { fn go(&self) { far::door() } } impl Calm { fn go(&self) { far::quiet() } }
            impl Add<u8> for Loud { type Output = u8; fn add(self, _: u8) -> u8 { far::door(); 1 } }
            impl Add<u8> for Calm { type Output = u8; fn add(self, _: u8) -> u8 { far::quiet(); 1 } }
            pub struct Cup { calm: Calm } impl Deref for Cup { type Target = Calm; fn deref(&self) -> &Calm { far::door(); &self.calm } }
            pub struct Mug(Calm); impl Deref for Mug { type Target = Calm; fn deref(&self) -> &Calm { &self.0 } }
            pub struct Bell(u8); impl Drop for Bell { fn drop(&mut self) { far::door() } }
            fn door_method(x: &Loud) { x.go() } fn method(x: &Calm) { x.go() }
            fn door_operator(x: Loud) -> u8 { x + 1 } fn operator(x: Calm) -> u8 { x + 1 }
            fn door_step(x: &Cup) { x.go() } fn step(x: &Mug) { x.go() }
            fn door_field(x: &Cup) -> u8 { x.0 } fn field(x: &Calm) -> u8 { x.0 }
            fn door_argument(x: &Cup) { take(x) } fn argument(x: &Mug) { take(x) } fn take(_: &Calm) {}
            fn maybe_drop(_: Bell) {} fn no_drop(_: &Bell) {} fn maybe_param<T>(_: T) {} fn maybe_dyn(x: &dyn Act) { x.act() }
            pub trait Act { fn act(&self); } impl Act for Loud { fn act(&self) { far::door() } }
            fn maybe_far(x: other::Lamp) { x.go() } const SUM: u8 = 1 + 1; fn sum(x: [u8; 2]) -> u8 { x[0] + SUM }";
        let folder = workspace(&[("far", "", far)], app);
        let forbidden = Forbidden::parse("[tasks]\nfar::door").expect("a list");
        let facts = crate::reach::facts_of(folder.path(), &forbidden);
        let found = judge(&facts.expect("the facts"), &forbidden);
        let own = found.iter().filter_map(|(path, verdict)| {
            let name = path.strip_prefix("app::")?;
            (!name.contains("::")).then_some((name, *verdict))
        });
        let wrong = own.filter(|(name, verdict)| {
            let wanted = match name.split('_').next() {
                Some("door") => Verdict::Forbidden,
                Some("maybe") => Verdict::CannotTell,
                _ => Verdict::Clear,
            };
            *verdict != wanted
        });
        assert_eq!(wrong.collect::<Vec<_>>(), []);
    }

    /// From outside, a certain step to protected code that is no entry point is forbidden, whatever kind of step it is: a
    /// call, a method, a function value, an operator, a `*`, a const or static, from a closure, and through another function.
    #[test]
    fn protected_code_that_is_no_entry_point_is_forbidden_from_outside() {
        let app = "mod p {
                pub fn internal() {} pub fn entry() {}
                pub struct Lamp(pub u8); impl Lamp { pub fn light(&self) -> u8 { self.0 } }
                pub struct Bell; impl Drop for Bell { fn drop(&mut self) {} }
                pub struct Sum(pub u8); impl std::ops::Add for Sum { type Output = u8; fn add(self, _: Sum) -> u8 { self.0 } }
                pub struct Ref<'a>(pub &'a u8); impl std::ops::Deref for Ref<'_> { type Target = u8; fn deref(&self) -> &u8 { self.0 } }
                pub const ONE: u8 = 1; pub static TWO: u8 = 2; pub struct Kind;
                pub fn take(_: fn()) {} pub fn outer() { internal(); }
            }
            fn call() { p::internal(); } fn method(x: &p::Lamp) -> u8 { x.light() }
            fn value() { let f: fn() = p::internal; f(); } fn named_value() { let _f: fn() = p::internal; }
            fn drop(x: p::Bell) { let _ = x; } fn operator(a: p::Sum, b: p::Sum) -> u8 { a + b }
            fn deref(x: p::Ref) -> u8 { *x } fn constant() -> u8 { p::ONE } fn statics() -> u8 { p::TWO }
            fn named(_: p::Kind) {} fn entry() { p::entry(); } fn closure() { let f = || p::internal(); f(); }
            fn chain() { call(); } fn hand_over() { p::take(|| ()); }";
        let (facts, forbidden) = facts("[tasks]\nelsewhere::go", &[], app).expect("the facts");
        let list = "protect app::p\nenter app::p::entry";
        let guard = Guard::parse(list, &facts).expect("the list of protected code");
        let judged = spread(&facts, &forbidden, &guard);
        let found = all_of(&facts, &judged);
        let is = |name: &str| found[&format!("app::{name}")];
        for name in [
            "call",
            "method",
            "value",
            "named_value",
            "operator",
            "deref",
            "constant",
            "statics",
            "closure",
            "chain",
            "hand_over",
        ] {
            assert_eq!(is(name), Verdict::Forbidden, "{name}");
        }
        // A drop is never certain: whether the value was moved away is not looked at.
        assert_eq!(is("drop"), Verdict::CannotTell);
        // An entry point ends the way, a type runs nothing, and protected code may run protected code.
        for name in ["named", "entry"] {
            assert_eq!(is(name), Verdict::Clear, "{name}");
        }
        assert_ne!(found["app::p::outer"], Verdict::Forbidden);
        assert_ne!(found["app::p::internal"], Verdict::Forbidden);
        // The way is named, as to a door, and the reason of the drop names it too.
        let of = |name: &str| {
            let number = facts
                .pieces
                .iter()
                .position(|piece| piece.path == format!("app::{name}"))
                .expect("a piece");
            (number, PieceId(number as u32))
        };
        let (number, id) = of("chain");
        let way = judged.way(&facts, &guard, id);
        assert_eq!(way.len(), 3, "{way:?}");
        assert!(way[0].starts_with("app::chain ("), "{way:?}");
        assert!(way[1].starts_with("app::call ("), "{way:?}");
        assert!(
            way[2].starts_with("app::p::internal (")
                && way[2].ends_with("protected code that is no entry point"),
            "{way:?}"
        );
        assert!(judged.reach[number].crossed);
        let (number, _) = of("drop");
        let reasons: Vec<_> = judged.gaps[number]
            .iter()
            .filter(|gap| gap.reason == Reason::MayCross)
            .map(|gap| gap.name.as_str())
            .collect();
        assert_eq!(reasons, ["<app::p::Bell as Drop>::drop"]);
        // Without the protection none of it is forbidden.
        let open = all_of(&facts, &spread(&facts, &forbidden, &Guard::none(&facts)));
        assert!(
            [
                "call",
                "method",
                "closure",
                "chain",
                "hand_over",
                "constant"
            ]
            .iter()
            .all(|name| open[&format!("app::{name}")] != Verdict::Forbidden)
        );
    }

    /// The code that a derive of `std` makes is read as written code is, and what it runs decides by the same rules. rustc
    /// writes `Clone::clone(&self.g)`, `Ord::cmp(..)` and `Default::default()` as calls of a trait by its path, which run what the
    /// type of the field has. Here only `default` has its types: without the record of the standard library ploke does not know
    /// what `clone` and the others take, so they are `can't tell`. An operator, as `==` of `PartialEq`, is resolved by its type,
    /// so the door behind it is found. `*self` runs nothing. `Debug` hands its fields over as `&dyn Debug`, which is not
    /// followed: it stays a gap.
    #[test]
    fn the_code_of_a_derive_of_std_is_read() {
        let app = "#![allow(dead_code)]
            fn door() { far::door() }
            struct G;
            impl Clone for G { fn clone(&self) -> G { door(); G } }
            impl std::fmt::Debug for G { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { door(); Ok(()) } }
            impl PartialEq for G { fn eq(&self, _: &G) -> bool { door(); true } }
            impl std::hash::Hash for G { fn hash<H: std::hash::Hasher>(&self, _: &mut H) { door() } }
            impl Default for G { fn default() -> G { door(); G } }
            #[derive(PartialEq, Eq)] struct OrdG;
            impl Ord for OrdG { fn cmp(&self, _: &OrdG) -> std::cmp::Ordering { door(); std::cmp::Ordering::Equal } }
            impl PartialOrd for OrdG { fn partial_cmp(&self, _: &OrdG) -> Option<std::cmp::Ordering> { door(); None } }
            #[derive(Clone)] struct Named { g: G }
            #[derive(Clone)] struct Tuple(G);
            #[derive(Clone)] enum Choice { A(G), B }
            #[derive(Clone, Copy)] struct Beside { _g: G }
            #[derive(Clone)] #[derive(Copy)] struct Later { _g: G }
            #[derive(Debug)] struct Shown(G);
            #[derive(PartialEq)] struct Equal(G);
            #[derive(PartialEq)] struct EqualNamed { g: G }
            #[derive(PartialEq)] enum EqualEnum { A(G), B }
            #[derive(PartialOrd)] struct Less(G);
            #[derive(PartialEq, Eq, PartialOrd, Ord)] struct Ordered(OrdG);
            #[derive(Hash)] struct Hashed(G);
            #[derive(Default)] struct Made { _g: G }
            #[derive(Default)] enum Kind { A(G), #[default] B }
            #[derive(Clone, Copy)] union Both { a: u8 }
            #[derive(Clone)] struct Param<T>(T);
            #[derive(Clone)] struct Outside { _s: String }
            #[derive(Clone)] struct Recursive { _next: Option<Box<Recursive>>, g: G }
            #[cfg_attr(all(), derive(Clone))] struct Under { g: G }
            fn open_named() { let _ = Named { g: G }.clone(); }
            fn open_tuple() { let _ = Tuple(G).clone(); }
            fn open_enum() { let _ = Choice::A(G).clone(); }
            fn open_later() { let _ = Later { _g: G }.clone(); }
            fn door_eq() { let _ = Equal(G) == Equal(G); }
            fn door_eq_named() { let _ = EqualNamed { g: G } == EqualNamed { g: G }; }
            fn door_eq_enum() { let _ = EqualEnum::A(G) == EqualEnum::A(G); }
            fn open_partial_cmp() { let _ = Less(G).partial_cmp(&Less(G)); }
            fn open_cmp() { let _ = Ordered(OrdG).cmp(&Ordered(OrdG)); }
            fn open_hash(h: std::collections::hash_map::DefaultHasher) { use std::hash::Hash; Hashed(G).hash(&mut h); }
            fn door_default() { let _ = Made::default(); }
            fn open_recursive() { let _ = Recursive { _next: None, g: G }.clone(); }
            fn under_cfg_attr() { let _ = Under { g: G }.clone(); }
            fn quiet_beside() { let _ = Beside { _g: G }.clone(); }
            fn quiet_union() { let _ = Both { a: 1 }.clone(); }
            fn quiet_default_enum() { let _ = Kind::default(); }
            fn open_debug() { let _ = format!(\"{:?}\", Shown(G)); }
            fn open_param() { let _ = Param(G).clone(); }
            fn open_outside() { let _ = Outside { _s: String::new() }.clone(); }
            fn open_hasher<H: std::hash::Hasher>(h: &mut H) { use std::hash::Hash; Hashed(G).hash(h); }";
        let far = ("far", "", "pub fn door() {}");
        let (facts, forbidden) = facts("[tasks]\nfar::door", &[far], app).expect("the facts");
        let found = judge(&facts, &forbidden);
        let is = |path: &str| found.get(path).unwrap_or_else(|| panic!("no piece {path}"));
        for name in ["door_eq", "door_eq_named", "door_eq_enum", "door_default"] {
            assert_eq!(*is(&format!("app::{name}")), Verdict::Forbidden, "{name}");
        }
        for name in [
            "open_named",
            "open_tuple",
            "open_enum",
            "open_later",
            "open_partial_cmp",
            "open_cmp",
            "open_hash",
            "open_recursive",
            "open_debug",
            "open_param",
            "open_outside",
            "open_hasher",
        ] {
            assert_eq!(*is(&format!("app::{name}")), Verdict::CannotTell, "{name}");
        }
        for name in ["quiet_beside", "quiet_union", "quiet_default_enum"] {
            assert_eq!(*is(&format!("app::{name}")), Verdict::Clear, "{name}");
        }
        // The derived methods themselves: found behind an operator and `default`, nothing in `*self`.
        for path in [
            "<app::Equal as PartialEq>::eq",
            "<app::EqualNamed as PartialEq>::eq",
            "<app::EqualEnum as PartialEq>::eq",
            "<app::Made as Default>::default",
        ] {
            assert_eq!(*is(path), Verdict::Forbidden, "{path}");
        }
        for path in [
            "<app::Named as Clone>::clone",
            "<app::Tuple as Clone>::clone",
            "<app::Choice as Clone>::clone",
            "<app::Later as Clone>::clone",
            "<app::Less as PartialOrd>::partial_cmp",
            "<app::Ordered as Ord>::cmp",
            "<app::Hashed as Hash>::hash",
            "<app::Recursive as Clone>::clone",
        ] {
            assert_eq!(*is(path), Verdict::CannotTell, "{path}");
        }
        for path in [
            "<app::Beside as Clone>::clone",
            "<app::Both as Clone>::clone",
            "<app::Kind as Default>::default",
            "<app::Ordered as PartialEq>::eq",
        ] {
            assert_eq!(*is(path), Verdict::Clear, "{path}");
        }
        // `Debug` is not read: its gap stays.
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let at = |path: &str| {
            facts
                .pieces
                .iter()
                .position(|piece| piece.path == path)
                .expect("a piece")
        };
        let reasons = |path: &str| -> Vec<&str> {
            spread.gaps[at(path)]
                .iter()
                .map(|gap| gap.reason.key())
                .collect()
        };
        assert_eq!(reasons("<app::Shown as Debug>::fmt"), ["derived"]);
        // What `clone` takes is not known, so neither is the impl, nor what it gives, which can be dropped. `Clone::clone` itself
        // is a step besides, to code of `std` that is not read here.
        assert_eq!(
            reasons("<app::Named as Clone>::clone"),
            ["trait-item", "drop", "std"]
        );
        assert_eq!(
            facts.pieces[at("<app::Named as Clone>::clone")].kind,
            PieceKind::Derived
        );
        // A derive behind `cfg_attr(all(), ..)` is made and read as the others are.
        assert_eq!(*is("<app::Under as Clone>::clone"), Verdict::CannotTell);
        assert_eq!(
            reasons("<app::Under as Clone>::clone"),
            ["trait-item", "drop", "std"]
        );
        assert_eq!(
            facts.pieces[at("<app::Under as Clone>::clone")].kind,
            PieceKind::Derived
        );
    }

    /// A derive on an item inside a function is read like the same one outside: its method is a piece of its own, and open for
    /// the same reasons.
    #[test]
    fn a_derive_inside_of_a_function_is_read() {
        let app = "fn far_door() { far::door() } struct G; impl Clone for G { fn clone(&self) -> G { far_door(); G } }
            fn in_function() { #[derive(Clone)] struct L(G); let _ = L(G).clone(); }
            #[derive(Clone)] struct Before(G);
            fn before() { let _ = Before(G).clone(); }";
        let far = ("far", "", "pub fn door() {}");
        let (facts, forbidden) = facts("[tasks]\nfar::door", &[far], app).expect("the facts");
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let found = all_of(&facts, &spread);
        assert_eq!(found["app::in_function"], Verdict::CannotTell);
        assert_eq!(found["app::before"], Verdict::CannotTell);
        let inside = "<app::in_function::L as Clone>::clone";
        let outside = "<app::Before as Clone>::clone";
        assert_eq!(found[inside], Verdict::CannotTell);
        assert_eq!(found[outside], Verdict::CannotTell);
        let reasons = |path: &str| -> Vec<_> {
            let mut pieces = facts.pieces.iter();
            let number = pieces.position(|piece| piece.path == path);
            let gaps = spread.gaps[number.expect("a piece")].iter();
            gaps.map(|gap| gap.reason.key()).collect()
        };
        assert_eq!(reasons(inside), ["trait-item", "drop", "std"]);
        assert_eq!(reasons(outside), reasons(inside));
    }

    /// A workspace whose `app` has `far` and a download of `serde` 1.0.228 with its derive, whose rules know the helper
    /// attribute `serde`. The rules for a derive only count for the source that they were compared with, which is that of
    /// crates.io. Gives the folder and the packages that it knows.
    fn serde_workspace(app: &str) -> (tempfile::TempDir, KnownPackages) {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |file: String, text: String| {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("write");
        };
        write(
            "Cargo.toml".into(),
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"far\"]\n".into(),
        );
        write(
            "rust-toolchain.toml".into(),
            "[toolchain]\nchannel = \"1.101.0\"\n".into(),
        );
        write(
            "far/Cargo.toml".into(),
            "[package]\nname = \"far\"\nversion = \"0.1.0\"\n".into(),
        );
        write("far/src/lib.rs".into(), "pub fn door() {}".into());
        let download = |name: &str, more: &str, text: String| {
            let folder = format!("home/registry/src/index.crates.io-1/{name}-1.0.228");
            let manifest = format!("[package]\nname = \"{name}\"\nversion = \"1.0.228\"\n{more}");
            write(format!("{folder}/Cargo.toml"), manifest);
            write(format!("{folder}/.cargo-ok"), "{\"v\":1}".into());
            write(format!("{folder}/src/lib.rs"), text);
        };
        download(
            "serde",
            "[dependencies]\nserde_derive = \"1\"\n",
            "pub use serde_derive::{Deserialize, Serialize};\npub trait Serialize { fn serialize(&self) -> u8; }\npub trait Deserialize<'de> {}\n".into(),
        );
        let derive = |name: &str| {
            format!(
                "#[proc_macro_derive({name}, attributes(serde))] pub fn derive_{name}(_: proc_macro::TokenStream) -> proc_macro::TokenStream {{ panic!(\"it was run\") }}\n"
            )
        };
        download(
            "serde_derive",
            "[lib]\nproc-macro = true\n",
            [derive("Serialize"), derive("Deserialize")].concat(),
        );
        let source = "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
        write(
            "Cargo.lock".into(),
            format!(
                "version = 4\n\
                 [[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"far\", \"serde\"]\n\
                 [[package]]\nname = \"far\"\nversion = \"0.1.0\"\n\
                 [[package]]\nname = \"serde\"\nversion = \"1.0.228\"\n{source}dependencies = [\"serde_derive\"]\n\
                 [[package]]\nname = \"serde_derive\"\nversion = \"1.0.228\"\n{source}"
            ),
        );
        write(
            "app/Cargo.toml".into(),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nfar = { path = \"../far\" }\nserde = \"1\"\n".into(),
        );
        write("app/src/lib.rs".into(), app.into());
        let known = KnownPackages::in_home(folder.path().join("home"));
        (folder, known)
    }

    /// The impl that a derive of a package makes is known by its rules, and the code of its methods is not: it keeps the
    /// gap, and nobody who calls it is clear. `serde` is a download here, named and versioned as the rules know it.
    #[test]
    fn the_derive_of_a_package_is_not_read() {
        let (folder, known) = serde_workspace(
            "#![allow(dead_code)] use serde::Serialize; struct G;
            #[derive(Serialize)] pub struct Lamp { g: G }
            pub fn start() -> u8 { Lamp { g: G }.serialize() }",
        );
        let forbidden = Forbidden::parse("[tasks]\nfar::door").expect("a list");
        let (db, trees, _) = crate::reach::index_with(folder.path(), &Default::default(), &known)
            .expect("the database");
        let facts = crate::reach::stored::facts(&db, &trees, &forbidden).expect("the facts");
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let found = all_of(&facts, &spread);
        let derived: Vec<_> = facts
            .pieces
            .iter()
            .filter(|piece| piece.kind == PieceKind::Derived)
            .map(|piece| (piece.path.clone(), found[&piece.path]))
            .collect();
        assert_eq!(
            derived,
            [(
                "<app::Lamp as Serialize>::serialize".to_string(),
                Verdict::CannotTell
            )]
        );
        let number = facts
            .pieces
            .iter()
            .position(|piece| piece.path == "<app::Lamp as Serialize>::serialize")
            .expect("the method");
        let reasons: Vec<_> = spread.gaps[number]
            .iter()
            .map(|gap| gap.reason.key())
            .collect();
        assert_eq!(reasons, ["derived"]);
        assert_eq!(found["app::start"], Verdict::CannotTell);
    }

    /// A member, a package that it uses, and one below that. Without the record of std only the packages are read that a macro can
    /// come from, and no other one has a part in the answers.
    #[test]
    fn each_build_script_without_a_result_is_named() {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |file: &str, text: &str| {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("write");
        };
        for (name, rest, code) in [
            (
                "app",
                "[dependencies]\nfar = { path = \"../far\" }",
                "far::made! {}",
            ),
            (
                "far",
                "[dependencies]\nlow = { path = \"../low\" }",
                "pub use low::made;",
            ),
            (
                "low",
                "",
                "#[macro_export] macro_rules! made { () => { pub fn start() {} } }",
            ),
            ("quiet", "", ""),
        ] {
            let manifest = format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}\n"
            );
            write(&format!("{name}/Cargo.toml"), &manifest);
            write(&format!("{name}/src/lib.rs"), code);
            if name != "quiet" {
                write(&format!("{name}/build.rs"), "fn main() {}");
            }
        }
        write(
            "Cargo.toml",
            "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"quiet\"]\nexclude = [\"far\", \"low\"]\n",
        );
        let known = syn_parser::KnownPackages::default();
        let found = crate::reach::index_with(folder.path(), &Default::default(), &known);
        let (_, _, found) = found.expect("the database");
        let expected = "# build scripts without a result:\tapp 0.1.0: NotSaved\tfar 0.1.0: NotSaved\tlow 0.1.0: NotSaved\n";
        assert_eq!(found.line(), expected);
    }

    /// Without a lock file, Cargo takes the newest version that the registry has, and ploke the newest on the disk. Another
    /// version can have other code behind each name, and each macro of it can make something else. Methods and drops are not here:
    /// without the record of std nothing is certain about them anyway.
    #[test]
    fn what_comes_from_a_guessed_version_is_not_certain() {
        let maker = "#[macro_export] macro_rules! function { () => { pub fn fill() {} } }
            #[macro_export] macro_rules! nothing { () => {} }
            #[macro_export] macro_rules! in_code { () => { () } }
            #[macro_export] macro_rules! makes_macro { () => { macro_rules! made { () => { () } } } }
            #[macro_export] macro_rules! module { () => { pub mod made { pub fn fill() {} } } }";
        let cases = [
            ("a made function", "maker::function!{} pub fn start() { fill() }"),
            (
                "a made module",
                "maker::module!{} pub fn start() { made::fill() }",
            ),
            (
                "a made macro",
                "maker::makes_macro!{} pub fn start() { made!() }",
            ),
            ("a macro in code", "pub fn start() { maker::in_code!() }"),
            (
                "an item that hides a glob",
                "mod calm { pub fn fill() {} } mod all { #[allow(unused_imports)] pub use crate::calm::*; maker::nothing!{} }
                pub fn start() { all::fill() }",
            ),
        ];
        let source = "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
        let lock = |version: &str| {
            format!(
                "version = 4\n\
                 [[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"maker\"]\n\
                 [[package]]\nname = \"maker\"\nversion = \"{version}\"\n{source}"
            )
        };
        let mut wrong = Vec::new();
        for (what, app) in cases {
            for (known, lock, wanted) in [
                ("listed", Some(lock("1.0.0")), Verdict::Clear),
                ("no lock file", None, Verdict::CannotTell),
                ("not on the disk", Some(lock("1.0.1")), Verdict::CannotTell),
            ] {
                let folder = tempfile::tempdir().expect("a folder");
                let write = |file: &str, text: &str| {
                    let file = folder.path().join(file);
                    std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
                    std::fs::write(file, text).expect("write");
                };
                let far = "home/registry/src/index.crates.io-1/maker-1.0.0";
                write(
                    &format!("{far}/Cargo.toml"),
                    "[package]\nname = \"maker\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
                );
                write(&format!("{far}/.cargo-ok"), "{\"v\":1}");
                write(&format!("{far}/src/lib.rs"), maker);
                write(
                    "Cargo.toml",
                    "[workspace]\nresolver = \"2\"\nmembers = [\"app\"]\n",
                );
                write(
                    "app/Cargo.toml",
                    "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nmaker = \"1\"\n",
                );
                write("app/src/lib.rs", app);
                if let Some(lock) = lock {
                    write("Cargo.lock", &lock);
                }
                let forbidden = Forbidden::parse("[tasks]\nmaker::door").expect("a list");
                let known_packages = KnownPackages::in_home(folder.path().join("home"));
                let (db, trees, _) =
                    crate::reach::index_with(folder.path(), &Default::default(), &known_packages)
                        .expect("the database");
                let facts =
                    crate::reach::stored::facts(&db, &trees, &forbidden).expect("the facts");
                let found = judge(&facts, &forbidden)["app::start"];
                if found != wanted {
                    wrong.push(format!("{what}, {known}: {found:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// A derive makes its impls from the text of the type, and an attribute macro on the type runs before the derive: it can give
    /// the type other fields and other derives. So what the derive made is not as written either, and each of its methods has the
    /// gap of the macro. The sides of the rule: the macro on the type (was missing: `Clone` beside `Copy` was clear, though the
    /// macro can take `Copy` away), the macro on a module around the type, the macro on a written impl, and code that reads a
    /// field of the type. Without a macro the derive is read as before.
    #[test]
    fn a_derive_beside_an_attribute_macro_on_the_type_is_not_trusted() {
        let far = ("far", "", "pub fn door() {}");
        let attr = (
            "attr",
            "[lib]\nproc-macro = true\n",
            "#[proc_macro_attribute] pub fn odd(_: proc_macro::TokenStream, _: proc_macro::TokenStream) -> proc_macro::TokenStream { panic!(\"it was run\") }",
        );
        let app = "#![allow(dead_code)]
            #[derive(Clone, Copy)] struct G;
            #[attr::odd] #[derive(Clone, Copy)] struct OnType(G);
            #[attr::odd] #[derive(Debug)] struct ShownOnType { a: G }
            #[attr::odd] #[derive(PartialEq)] struct EqualOnType(u8);
            #[derive(Clone, Copy)] struct Plain(G);
            #[attr::odd] mod around { #[derive(Clone, Copy)] pub struct InModule(G); }
            struct Written;
            #[attr::odd] impl Clone for Written { fn clone(&self) -> Self { Written } }
            fn use_on_type() { let _ = OnType(G).clone(); }
            fn use_shown() { let _ = format!(\"{:?}\", ShownOnType { a: G }); }
            fn use_in_module() { let _ = around::InModule(G).clone(); }
            fn use_written() { let _ = Written.clone(); }
            fn use_plain() { let _ = Plain(G).clone(); }";
        let packages = [far, attr];
        let (facts, forbidden) = facts("[tasks]\nfar::door", &packages, app).expect("the facts");
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let found = all_of(&facts, &spread);
        let has_macro = |path: &str| {
            let number = facts
                .pieces
                .iter()
                .position(|piece| piece.path == path)
                .unwrap_or_else(|| panic!("no piece {path}"));
            let reasons: Vec<_> = spread.gaps[number]
                .iter()
                .map(|gap| (gap.reason, gap.name.as_str()))
                .collect();
            assert_eq!(found[path], Verdict::CannotTell, "{path}");
            assert!(
                reasons.contains(&(Reason::AttributeMacro, "attr::odd")),
                "{path}: {reasons:?}"
            );
        };
        has_macro("<app::OnType as Clone>::clone");
        has_macro("<app::ShownOnType as Debug>::fmt");
        has_macro("<app::EqualOnType as PartialEq>::eq");
        has_macro("<app::around::InModule as Clone>::clone");
        has_macro("<app::Written as Clone>::clone");
        for name in ["use_on_type", "use_shown", "use_in_module", "use_written"] {
            assert_eq!(
                found[&format!("app::{name}")],
                Verdict::CannotTell,
                "{name}"
            );
        }
        // Without the macro, `*self` of a `Copy` type runs nothing. Its call stays open, since a macro that is not expanded
        // can give the type an inherent `clone`.
        assert_eq!(found["<app::Plain as Clone>::clone"], Verdict::Clear);
        assert_eq!(found["app::use_plain"], Verdict::CannotTell);
    }

    /// What a derived `Debug` runs in each of its forms. rustc's text passes each field to `Formatter` as `&dyn Debug`, the last
    /// one as `&&field`, and the method of `core::fmt` that takes them is not read. So today nothing of it is clear: every
    /// derived `fmt` is `can't tell` with `derived`, and who formats one of these values is `can't tell` with `std`. The programs
    /// in `tests/rustc_reach/debug.txt` are the same forms, run by rustc. A written `Debug` that opens a door is found.
    #[test]
    fn a_derived_debug_is_open_in_each_of_its_forms() {
        let far = (
            "far",
            "",
            "pub struct Far; impl std::fmt::Debug for Far { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { door(); Ok(()) } } pub fn door() {}",
        );
        let app = r#"#![allow(dead_code)]
            fn door() { far::door() }
            #[derive(Clone, Copy)] struct G;
            impl std::fmt::Debug for G { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { door(); Ok(()) } }
            #[derive(Debug)] struct Named { a: G, b: G }
            #[derive(Debug)] struct Tuple(G, G);
            #[derive(Debug)] struct Unit;
            #[derive(Debug)] enum Choice { A { a: G }, B(G), C }
            #[derive(Debug)] enum CLike { C1, C2, C3, C4 }
            #[derive(Debug)] enum CLikeLong { L1, L2, L3, L4, L5, L6 }
            #[derive(Debug)] struct Param<T: std::fmt::Debug>(T);
            #[derive(Debug)] struct ParamNamed<T: std::fmt::Debug> { a: T, b: T }
            #[derive(Debug)] struct Inner { g: G }
            #[derive(Debug)] struct Inner2 { g: G, z: G }
            #[derive(Debug)] struct WithRef<'a> { r: &'a G, z: G }
            #[derive(Debug)] struct WithBox { b: Box<G>, z: G }
            #[derive(Debug)] struct WithVec { v: Vec<G>, z: G }
            #[derive(Debug)] struct WithOption { o: Option<G>, z: G }
            #[derive(Debug)] struct Holds { d: Box<dyn std::fmt::Debug>, z: G }
            #[derive(Debug)] struct WithFn { f: fn(), z: G }
            #[derive(Debug)] struct WithPtr { p: *const G, z: G }
            #[derive(Debug)] struct WithFar { far: Far, z: G }
            #[derive(Debug)] struct Node { next: Option<Box<Node>>, name: String }
            #[derive(Debug)] struct Many { a: G, b: G, c: G, d: G, e: G, f: G }
            #[derive(Debug)] #[repr(packed)] struct Packed { a: G, b: G }
            #[derive(Debug)] #[allow(dead_code)] #[must_use] struct Attributed { a: G, b: G }
            struct Hand;
            impl std::fmt::Debug for Hand { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.debug_struct("Hand").field("g", &G).finish() } }
            #[derive(Debug)] struct WithHand { h: Hand, z: G }
            fn show_named() { let _ = format!("{:?}", Named { a: G, b: G }); }
            fn show_unit() { let _ = format!("{:?}", Unit); }
            fn show_hand() { let _ = format!("{:?}", Hand); }
            fn show_g() { let _ = format!("{:?}", G); }
            fn write_to(s: &mut String) { let _ = write!(s, "{:?}", Named { a: G, b: G }); }
            fn in_fn() { #[derive(Debug)] struct L(G); let _ = format!("{:?}", L(G)); }
            fn quiet() { let _ = 1 + 1; }
        "#;
        let (facts, forbidden) = facts("[tasks]\nfar::door", &[far], app).expect("the facts");
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let found = all_of(&facts, &spread);
        let derived: Vec<_> = facts
            .pieces
            .iter()
            .filter(|piece| piece.kind == PieceKind::Derived && piece.path.contains("Debug"))
            .map(|piece| piece.path.clone())
            .collect();
        // The one in the function too.
        assert_eq!(derived.len(), 24);
        for path in &derived {
            let number = facts
                .pieces
                .iter()
                .position(|piece| &piece.path == path)
                .expect("a piece");
            let reasons: Vec<_> = spread.gaps[number]
                .iter()
                .map(|gap| gap.reason.key())
                .collect();
            assert_eq!(found[path], Verdict::CannotTell, "{path}");
            assert_eq!(reasons, ["derived"], "{path}");
        }
        // A written `Debug` that opens a door is found, by whichever way it writes.
        assert_eq!(found["<app::G as Debug>::fmt"], Verdict::Forbidden);
        assert_eq!(found["<far::Far as Debug>::fmt"], Verdict::Forbidden);
        for name in [
            "show_named",
            "show_unit",
            "show_hand",
            "show_g",
            "write_to",
            "in_fn",
        ] {
            assert_eq!(
                found[&format!("app::{name}")],
                Verdict::CannotTell,
                "{name}"
            );
        }
        // Nothing of this is clear but the function that formats nothing, and `*self` of a `Copy` type.
        let clear: Vec<_> = found
            .iter()
            .filter(|(_, verdict)| **verdict == Verdict::Clear)
            .map(|(path, _)| path.clone())
            .collect();
        assert_eq!(clear, ["<app::G as Clone>::clone", "app::quiet"]);
    }

    /// An attribute that is the helper of another derive beside `Debug`, as `serde` is, belongs to that derive: `Debug` of `std`
    /// reads none, so its method has no gap for it. What is not read is still `derived`.
    #[test]
    fn a_helper_attribute_beside_debug_is_no_macro() {
        let (folder, known) = serde_workspace(
            "#![allow(dead_code)] use serde::Serialize; struct G;
            impl std::fmt::Debug for G { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { far::door(); Ok(()) } }
            #[derive(Debug, serde::Serialize)] #[serde(rename = \"other\")] pub struct Both { g: G }
            pub fn start() -> String { format!(\"{:?}\", Both { g: G }) }",
        );
        let forbidden = Forbidden::parse("[tasks]\nfar::door").expect("a list");
        let (db, trees, _) = crate::reach::index_with(folder.path(), &Default::default(), &known)
            .expect("the database");
        let facts = crate::reach::stored::facts(&db, &trees, &forbidden).expect("the facts");
        let spread = spread(&facts, &forbidden, &Guard::none(&facts));
        let found = all_of(&facts, &spread);
        for path in [
            "<app::Both as Debug>::fmt",
            "<app::Both as Serialize>::serialize",
            "app::start",
        ] {
            assert_eq!(found[path], Verdict::CannotTell, "{path}");
        }
        let number = facts
            .pieces
            .iter()
            .position(|piece| piece.path == "<app::Both as Debug>::fmt")
            .expect("the method");
        let reasons: Vec<_> = spread.gaps[number]
            .iter()
            .map(|gap| gap.reason.key())
            .collect();
        assert_eq!(reasons, ["derived"]);
    }

    /// Each function of `app` that is called `door..` is forbidden, and the others are clear.
    fn check(list: &str, packages: &[(&str, &str, &str)], app: &str) {
        let found = verdicts(list, packages, app).expect("the facts");
        let own = found.iter().filter(|(path, _)| path.starts_with("app::"));
        let mut count = 0;
        for (path, verdict) in own {
            count += 1;
            let wanted = match path.starts_with("app::door") {
                true => Verdict::Forbidden,
                false => Verdict::Clear,
            };
            assert_eq!(*verdict, wanted, "{path}");
        }
        assert!(count > 1);
    }

    #[test]
    fn a_door_is_known_where_it_is_defined() {
        let far =
            "pub mod task { mod start { pub fn spawn() {} pub fn wait() {} } pub use start::*; }
            pub use task::spawn;
            pub mod other { pub use crate::task::spawn as go; pub use crate::task::wait; }";
        let app = "use far::other::go; fn door_as_listed() { far::spawn() } fn door_where_it_is() { far::task::spawn() }
            fn door_renamed() { go() } fn door_as_value() { let _: fn() = far::spawn; } fn quiet() { far::other::wait() }";
        check("[tasks]\nfar::spawn", &[("far", "", far)], app);
    }

    /// The impls of a type can be in any module, and in other packages.
    #[test]
    fn all_of_a_type_is_on_the_list_with_it() {
        let far = "pub mod run { pub struct Pool(u8); pub struct Free; impl Free { pub fn go() {} } }
            pub trait Start { fn start(); } pub type Same = run::Pool;
            mod inner { impl crate::run::Pool { pub fn go() {} pub const TOP: u8 = 1; } impl crate::Start for crate::Same { fn start() {} } }";
        let app = "fn door_own() { far::run::Pool::go() } fn door_alias() { far::Same::go() }
            fn door_const() { let _ = far::run::Pool::TOP; } fn quiet() { far::run::Free::go() }";
        check("[tasks]\nfar::run::Pool", &[("far", "", far)], app);
        let list = "[tasks]\nfar::Same::start";
        let found = verdicts(list, &[("far", "", far)], app).expect("the facts");
        let starts = found.iter().filter(|(path, _)| path.ends_with("::start"));
        let starts: Vec<_> = starts.map(|(_, verdict)| *verdict).collect();
        assert_eq!(starts, [Verdict::Forbidden]);
        assert_eq!(found["app::door_own"], Verdict::Clear);
    }

    /// The impl is for the type, and the line has an alias of it, also from another package.
    #[test]
    fn an_alias_is_the_type_behind_it() {
        let deep = "pub trait Start { fn start(); fn stop() {} } pub struct Pool(u8); impl Start for Pool { fn start() {} }
            pub struct Free; impl Start for Free { fn start() {} }";
        let far = "pub type Same = deep::Pool; pub type Again = Same; pub struct Own; pub type Mine = Own; impl Own { pub fn go() {} }";
        let needs = "[dependencies]\ndeep = { path = \"../deep\" }\n";
        let packages = [("deep", "", deep), ("far", needs, far)];
        for (line, door) in [
            ("Again::start", "<deep::Pool as Start>::start"),
            ("Same", "<deep::Pool as Start>::start"),
            ("Mine::go", "far::Own::go"),
        ] {
            let found = verdicts(&format!("[tasks]\nfar::{line}"), &packages, "");
            let found = found.expect("the facts");
            let doors = found
                .iter()
                .filter(|(_, verdict)| **verdict == Verdict::Forbidden);
            let doors: Vec<_> = doors.map(|(path, _)| &path[..]).collect();
            assert_eq!(doors, [door], "{line}: {found:?}");
        }
    }

    /// Also what a third package gives to it, and what others cannot name.
    #[test]
    fn all_of_a_module_is_on_the_list_with_it() {
        let deep = "pub mod thread { pub fn scope() {} mod own { pub fn hidden() {} } pub fn way() { own::hidden() } } pub fn free() {}";
        let far = "pub use deep::thread; pub mod more { pub use deep::free; } pub mod glob { pub use deep::thread::*; }";
        let needs = "[dependencies]\ndeep = { path = \"../deep\" }\n";
        let packages = [("deep", "", deep), ("far", needs, far)];
        let app = "fn door_far() { far::thread::scope() } fn door_deep() { deep::thread::scope() } fn quiet() { deep::free() }";
        check("[tasks]\nfar::thread", &packages, app);
        check("[tasks]\nfar::glob", &packages, app);
        let found = verdicts("[tasks]\nfar::thread", &packages, app).expect("the facts");
        assert_eq!(found["deep::thread::own::hidden"], Verdict::Forbidden);
        let app =
            "fn door_all() { far::more::free() } fn door_deep() { deep::free() } fn quiet() {}";
        check("[tasks]\nfar", &packages, app);
    }

    /// `far` is read, and what it gives comes from a package that is not.
    #[test]
    fn a_door_from_a_package_that_is_not_read_keeps_its_line() {
        let far = "pub use deep::go as spawn; pub mod task { pub use deep::tasks::*; } pub use deep::Pool; pub fn free() {}";
        let packages = [("far", "[dependencies]\ndeep = \"1\"\n", far)];
        let app = "fn door_renamed() { far::spawn() } fn door_glob() { far::task::start() } fn door_type() { far::Pool::new() } fn quiet() { far::free() }";
        check("[tasks]\nfar::spawn\nfar::task\nfar::Pool", &packages, app);
    }

    #[test]
    fn a_line_that_leads_to_nothing_is_an_error() {
        let far = ("far", "", "pub fn spawn() {} fn own() {}");
        let app = "fn door() { far::spawn() } fn quiet() {}";
        for (line, is_right) in [("spwan", false), ("spawn::deep", false), ("own", true)] {
            let list = format!("[tasks]\nfar::spawn\nfar::{line}");
            let found = verdicts(&list, &[far], app);
            assert_eq!(found.is_ok(), is_right, "{line}: {found:?}");
            if let Err(error) = found {
                let own = format!("far::{line}: the package was read");
                assert!(error.contains(&own), "{error}");
            }
        }
        // A line about a package that is not here is only counted.
        assert!(verdicts("[tasks]\nfar::spawn\nelsewhere::go", &[far], app).is_ok());
    }

    /// The notes about these lines of the list, or the error.
    fn notes(lines: &str, packages: &[(&str, &str, &str)]) -> Result<Vec<String>, String> {
        let app = "fn quiet() {}";
        Ok(facts(&format!("[tasks]\n{lines}"), packages, app)?
            .0
            .list_notes)
    }

    #[test]
    fn a_feature_that_is_off_excuses_only_what_is_behind_it() {
        let code = "pub fn spawn() {} #[cfg(feature = \"more\")] mod own { pub fn hidden() {} }
            #[cfg(feature = \"more\")] pub mod task { pub fn start() {} pub struct Pool; impl Pool { pub fn go() {} } }
            #[cfg(all(feature = \"more\", feature = \"loud\"))] pub fn both() {}";
        let far = "[features]\nmore = []\nloud = []\nfull = [\"more\"]\n";
        let packages = [("far", far, code)];
        for behind in [
            "task",
            "task::start",
            "task::Pool",
            "task::Pool::go",
            "own::hidden",
        ] {
            let notes = notes(&format!("far::{behind}"), &packages).expect(behind);
            let wanted = format!(
                "  far::{behind}: not there, as it is behind a feature that is off: full or more"
            );
            assert_eq!(notes, [wanted]);
        }
        let both = notes("far::both", &packages).expect("it is there with both");
        let wanted = "  far::both: not there, as it is behind several features that are off, or one of another package";
        assert_eq!(both, [wanted]);
        for wrong in [
            "spwan",
            "more",
            "task::strat",
            "task::Pool::og",
            "spawn::deep",
        ] {
            let error = notes(&format!("far::{wrong}"), &packages).expect_err(wrong);
            assert!(error.contains(&format!("far::{wrong}: ")), "{error}");
            assert!(error.contains("also with all of its features"), "{error}");
        }
    }

    /// `deep` is not on this machine. With `more`, all of its names are in `far`, and nobody knows which these are.
    #[test]
    fn a_line_that_cannot_be_decided_is_an_error() {
        let far = "#[cfg(feature = \"more\")] pub use deep::*;";
        let needs = "[dependencies]\ndeep = \"1\"\n[features]\nmore = []\n";
        let error = notes("far::start", &[("far", needs, far)]).expect_err("nobody knows");
        assert!(error.contains("far::start: "), "{error}");
        assert!(error.contains("cannot be decided"), "{error}");
    }

    /// `dep:deep` takes away the feature with the name of the dependency, so nothing turns it on.
    #[test]
    fn a_dependency_that_is_no_feature_excuses_nothing() {
        let far = "#[cfg(feature = \"deep\")] pub fn start() {}";
        let needs = "[dependencies]\ndeep = { version = \"1\", optional = true }\n[features]\n";
        let is_one = format!("{needs}more = [\"deep\"]\n");
        let told = notes("far::start", &[("far", &is_one, far)]).expect("it is a feature");
        assert!(
            told[0].ends_with("a feature that is off: deep or more"),
            "{told:?}"
        );
        let is_none = format!("{needs}more = [\"dep:deep\"]\n");
        assert!(notes("far::start", &[("far", &is_none, far)]).is_err());
    }

    /// The feature of the package behind it decides.
    #[test]
    fn an_item_of_another_package_can_be_behind_a_feature() {
        let deep = "pub mod task { #[cfg(feature = \"more\")] pub fn start() {} }";
        let needs = "[dependencies]\ndeep = { path = \"../deep\" }\n";
        let packages = [
            ("deep", "[features]\nmore = []\n", deep),
            ("far", needs, "pub use deep::task;"),
        ];
        assert_eq!(
            notes("far::task::start", &packages)
                .expect("it is there")
                .len(),
            1
        );
        assert!(notes("far::task::strat", &packages).is_err());
    }
}

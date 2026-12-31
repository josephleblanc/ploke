//! The lists. `forbidden.txt` and `protected.txt` are those of `check-reach`. `bottom.txt` belongs to this tool: what is below the
//! standard library, where there is no more Rust code to read.

use rustc_data_structures::fx::{FxIndexMap as HashMap, FxIndexSet as HashSet};
use std::path::{Path, PathBuf};

use rustc_hir::def::{DefKind, Res};
use rustc_middle::ty::{self, TyCtxt};
use rustc_span::def_id::{CRATE_DEF_ID, CrateNum, DefId, LOCAL_CRATE};

/// Lines of a file below their `[kind]`.
fn sections(file: &Path) -> Result<Vec<(String, String)>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut kind = None;
    let mut all = Vec::new();
    for line in text
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
    {
        match (line, &kind) {
            ("", _) => {}
            (line, _) if line.starts_with('[') => {
                kind = Some(line.trim_matches(['[', ']']).to_string())
            }
            (line, Some(kind)) => all.push((kind.clone(), line.to_string())),
            (line, None) => {
                return Err(format!(
                    "{}: `{line}` stands before the first [kind]",
                    file.display()
                ));
            }
        }
    }
    Ok(all)
}

/// The kind of `forbidden.txt` whose lines are meant for our own code. What outside packages do with these is judged where it arrives:
/// at the C function.
const FOREIGN: &str = "foreign code";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bottom {
    Harmless,
    Door,
    Panic,
}

#[derive(Default)]
pub struct Lists {
    /// What stands on a line, by its definition, so no other name leads around it.
    doors: HashMap<DefId, (String, String)>,
    /// Functions that are known by hand, and the line that says so.
    passes: HashMap<DefId, (String, bool)>,
    /// Whether `std` calls it, and its name.
    bottom: HashMap<(bool, String), Bottom>,
    assembly: HashSet<DefId>,
    /// Traits whose `dyn` counts only where it is made.
    pub given: HashSet<DefId>,
    /// Functions that run only what the one who calls them made: see [direct] in the list.
    pub direct: HashSet<DefId>,
    /// Pointers to functions of which it is known by hand that this program has none: see [never made] in the list.
    pub never_made: HashSet<String>,
    protect: Vec<String>,
    enter: Vec<String>,
    std: HashSet<CrateNum>,
    outside: HashSet<CrateNum>,
    /// Lines that fit nothing in this build.
    pub without: Vec<String>,
}

/// `std` and the packages that are built into it, by the file that rustc loaded. A name says nothing: a package of ours can be called `test`.
fn is_library(tcx: TyCtxt<'_>, of: CrateNum, library: &Path) -> bool {
    let mut files = tcx.used_crate_source(of).paths().peekable();
    files.peek().is_some() && files.all(|file| file.starts_with(library))
}

pub fn name(tcx: TyCtxt<'_>, id: DefId) -> String {
    let path =
        ty::print::with_no_visible_paths!(ty::print::with_no_trimmed_paths!(tcx.def_path_str(id)));
    match id.is_local() {
        true => match path.strip_prefix('<') {
            Some(rest) => format!("<{}::{rest}", tcx.crate_name(LOCAL_CRATE)),
            None => format!("{}::{path}", tcx.crate_name(LOCAL_CRATE)),
        },
        false => path,
    }
}

impl Lists {
    pub fn read(
        tcx: TyCtxt<'_>,
        folder: &Path,
        library: &Path,
        stores: &[PathBuf],
        protected: Option<&Path>,
    ) -> Result<Self, String> {
        let mut lists = Self {
            std: tcx
                .crates(())
                .iter()
                .copied()
                .filter(|of| is_library(tcx, *of, library))
                .collect(),
            ..Self::default()
        };
        // What Cargo loaded. All else is ours, so a package that nobody thought of is judged and not trusted.
        let is_loaded = |of: &CrateNum| {
            let file = tcx
                .sess
                .source_map()
                .span_to_filename(tcx.def_span(of.as_def_id()))
                .into_local_path();
            file.is_some_and(|file| stores.iter().any(|store| file.starts_with(store)))
        };
        lists.outside = tcx.crates(()).iter().copied().filter(is_loaded).collect();
        if lists.std.len() < 3 {
            return Err(format!(
                "the standard library does not come from {}",
                library.display()
            ));
        }
        let mut wrong = Vec::new();
        for (kind, path) in sections(&folder.join("forbidden.txt"))? {
            let found = definitions(tcx, &path, false);
            if found.is_empty() {
                lists.without.push(path.clone());
            }
            for id in found {
                lists.doors.insert(id, (kind.clone(), path.clone()));
            }
        }
        for (kind, line) in sections(&folder.join("bottom.txt"))? {
            let how = match &kind[..] {
                "C door" | "std C door" => Bottom::Door,
                "C harmless" | "std C harmless" => Bottom::Harmless,
                "std C panic" => Bottom::Panic,
                "given" => {
                    lists.given.extend(definitions(tcx, &line, true));
                    continue;
                }
                "direct" => {
                    lists.direct.extend(definitions(tcx, &line, true));
                    continue;
                }
                "never made" => {
                    lists.never_made.insert(line);
                    continue;
                }
                "assembly" => {
                    lists.assembly.extend(definitions(tcx, &line, true));
                    continue;
                }
                "passes" | "panic" => {
                    let found = definitions(tcx, &line, true);
                    if found.is_empty() {
                        // Outside packages need not be there. `std` always is.
                        let is_std = ["std::", "core::", "alloc::"]
                            .iter()
                            .any(|one| line.starts_with(one));
                        match is_std {
                            true => wrong.push(format!("bottom.txt: `{line}` fits nothing")),
                            false => lists.without.push(line.clone()),
                        }
                    }
                    for id in found {
                        lists.passes.insert(id, (line.clone(), kind == "panic"));
                    }
                    continue;
                }
                _ => return Err(format!("bottom.txt: [{kind}] is no kind")),
            };
            for name in line.split_whitespace() {
                if lists
                    .bottom
                    .insert((kind.starts_with("std "), name.to_string()), how)
                    .is_some_and(|other| other != how)
                {
                    wrong.push(format!("bottom.txt: `{name}` has two answers"));
                }
            }
        }
        if let Some(file) = protected {
            let text =
                std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
            for line in text
                .lines()
                .map(|line| line.split('#').next().unwrap_or_default().trim())
            {
                match line.split_once(' ') {
                    None if line.is_empty() => {}
                    Some(("protect", path)) => lists.protect.push(path.trim().to_string()),
                    Some(("enter", path)) => lists.enter.push(path.trim().to_string()),
                    _ => wrong.push(format!(
                        "protected.txt: `{line}`: a line starts with `protect` or `enter`"
                    )),
                }
            }
        }
        match wrong.is_empty() {
            true => Ok(lists),
            false => Err(wrong.join("\n")),
        }
    }

    pub fn is_std(&self, of: CrateNum) -> bool {
        self.std.contains(&of)
    }

    /// Code that somebody else wrote.
    pub fn is_outside(&self, of: CrateNum) -> bool {
        self.std.contains(&of) || self.outside.contains(&of)
    }

    /// The line of the forbidden list that this function stands on, for somebody in `from`.
    pub fn door(
        &self,
        tcx: TyCtxt<'_>,
        id: DefId,
        from: CrateNum,
        from_ours: bool,
    ) -> Option<&(String, String)> {
        // Code of the same package is read to the end, so its names say nothing new. `std` counts as one package.
        if from == id.krate || self.is_std(from) && self.is_std(id.krate) {
            return None;
        }
        // To end a value, to print it or to ask an error for its cause is no use of what it can do, though its type is on the list. The code
        // of `drop`, `fmt` and `source` is read, so that a door in there is found.
        let above = tcx
            .opt_parent(id)
            .filter(|id| matches!(tcx.def_kind(*id), DefKind::Impl { of_trait: true }));
        if let Some(of) = above.map(|id| tcx.impl_trait_ref(id).skip_binder().def_id)
            && (tcx.is_lang_item(of, rustc_attr_ir::lang_items::LangItem::Drop)
                || [rustc_span::sym::Debug, rustc_span::sym::Display]
                    .iter()
                    .any(|one| tcx.is_diagnostic_item(*one, of))
                || name(tcx, of) == "core::error::Error")
        {
            return None;
        }
        self.above(tcx, id)
            .find_map(|id| self.doors.get(&id))
            .filter(|(kind, _)| from_ours || kind != FOREIGN)
    }

    /// The line of `bottom.txt`, and whether it is about panics.
    pub fn pass(&self, tcx: TyCtxt<'_>, id: DefId) -> Option<&(String, bool)> {
        self.above(tcx, id).find_map(|id| self.passes.get(&id))
    }

    pub fn bottom(&self, name: &str, from_std: bool) -> Option<Bottom> {
        let of = |from_std| self.bottom.get(&(from_std, name.to_string())).copied();
        // What is known for everybody holds for `std` too.
        if from_std {
            of(true).or_else(|| of(false))
        } else {
            of(false)
        }
    }

    pub fn is_known_assembly(&self, tcx: TyCtxt<'_>, id: DefId) -> bool {
        self.above(tcx, id).any(|id| self.assembly.contains(&id))
    }

    /// The item, all that it stands in, and the type and the trait of its `impl`.
    fn above(&self, tcx: TyCtxt<'_>, id: DefId) -> impl Iterator<Item = DefId> + use<> {
        let mut all = Vec::new();
        let mut left = vec![id];
        while let Some(id) = left.pop() {
            all.push(id);
            if let DefKind::Impl { of_trait } = tcx.def_kind(id) {
                if of_trait {
                    left.push(tcx.impl_trait_ref(id).skip_binder().def_id);
                }
                // The place of the `impl` says less than the type. `impl Tool for Command` stands anywhere.
                match tcx.type_of(id).skip_binder().ty_adt_def() {
                    Some(of) => left.push(of.did()),
                    None => left.extend(tcx.opt_parent(id)),
                }
            } else {
                left.extend(tcx.opt_parent(id));
            }
        }
        all.into_iter()
    }

    pub fn is_protected(&self, name: &str) -> bool {
        let name = &plain(name);
        self.protect.iter().any(|path| is_below(name, path))
    }

    pub fn is_entry(&self, name: &str) -> bool {
        let name = &plain(name);
        self.enter.iter().any(|path| same(name, path))
    }

    /// Lines about protected code that fit none of these names. A list that is wrong must not look like a strict one.
    pub fn unused<'a>(&'a self, names: &[String], packages: &HashSet<String>) -> Vec<&'a str> {
        let names: Vec<_> = names.iter().map(|name| plain(name)).collect();
        let is_here = |path: &&String| {
            packages.contains(
                path.trim_start_matches('<')
                    .split("::")
                    .next()
                    .unwrap_or_default(),
            )
        };
        let protect = self
            .protect
            .iter()
            .filter(is_here)
            .filter(|path| !names.iter().any(|name| is_below(name, path)));
        let enter = self
            .enter
            .iter()
            .filter(is_here)
            .filter(|path| !names.iter().any(|name| same(name, path)));
        protect.chain(enter).map(String::as_str).collect()
    }
}

/// `a::B::<'_>::f` and `<a::B<X> as T<Y>>::f` without what stands in the `<..>` of a type, as the list has them.
fn plain(name: &str) -> String {
    let mut out = String::new();
    let (mut depth, mut before) = (0, ' ');
    for (at, one) in name.char_indices() {
        // `a::<impl Trait for Type>::f` says where the code stands. That is no argument of a type.
        let opens = one == '<'
            && (before.is_alphanumeric() || before == '_' || before == ':')
            && !name[at..].starts_with("<impl ");
        if depth > 0 && one == '<' || opens {
            depth += 1;
        }
        if depth == 0 {
            out.push(one);
        } else if one == '>' && before != '-' {
            depth -= 1;
        }
        before = one;
    }
    out.replace("::::", "::")
}

/// `<a::B as T>::f` is below `a` and `a::B`, as its code stands there.
fn is_below(name: &str, path: &str) -> bool {
    let rest = name.trim_start_matches('<').strip_prefix(path);
    rest.is_some_and(|rest| {
        ["", "::", " as ", "<", ">"].iter().any(|next| {
            if next.is_empty() {
                rest.is_empty()
            } else {
                rest.starts_with(next)
            }
        })
    })
}

/// The list has the trait as the code writes it: `<a::B as Tool>::f`.
fn same(name: &str, path: &str) -> bool {
    if name == path {
        return true;
    }
    let (Some((ty, rest)), Some((also, other))) =
        (name.split_once(" as "), path.split_once(" as "))
    else {
        return false;
    };
    ty == also && rest.rsplit("::").take(2).eq(other.rsplit("::").take(2))
}

/// All definitions that a path leads to, through every `pub use` and private module, in each version of the package. A door in `std` can
/// also stand in `core`. What is trusted has to be `is_exact`: `core::panicking` must not be `std::panicking` as well.
fn definitions(tcx: TyCtxt<'_>, path: &str, is_exact: bool) -> HashSet<DefId> {
    if let Some(of) = path.strip_prefix("end of ") {
        let types = definitions(tcx, of, is_exact).into_iter();
        return types
            .filter(|id| matches!(tcx.def_kind(*id), DefKind::Struct | DefKind::Enum))
            .filter_map(|id| Some(tcx.adt_destructor(id)?.did))
            .collect();
    }
    let mut parts = path.split("::");
    let first = parts.next().unwrap_or_default();
    let parts: Vec<_> = parts.collect();
    let roots: &[&str] = match first {
        "std" | "core" | "alloc" if !is_exact => &["std", "core", "alloc"],
        _ => &[first],
    };
    let mut found = HashSet::default();
    for of in tcx
        .crates(())
        .iter()
        .filter(|of| roots.contains(&tcx.crate_name(**of).as_str()))
    {
        let mut at: HashSet<DefId> = HashSet::from_iter([of.as_def_id()]);
        for part in &parts {
            at = at.into_iter().flat_map(|id| below(tcx, id, part)).collect();
        }
        found.extend(at);
    }
    found
}

fn below(tcx: TyCtxt<'_>, id: DefId, part: &str) -> Vec<DefId> {
    let is_one = |id: DefId| {
        tcx.opt_item_name(id)
            .is_some_and(|name| name.as_str() == part)
    };
    match tcx.def_kind(id) {
        DefKind::Mod if id != CRATE_DEF_ID.to_def_id() => {
            let children = tcx
                .module_children(id)
                .iter()
                .filter(|one| one.ident.name.as_str() == part);
            let ids = children.filter_map(|one| match one.res {
                Res::Def(DefKind::Macro(..), _) => None,
                Res::Def(_, id) => Some(id),
                _ => None,
            });
            ids.collect()
        }
        DefKind::Struct | DefKind::Enum | DefKind::Union => {
            let impls = tcx.inherent_impls(id).iter();
            impls
                .flat_map(|one| tcx.associated_item_def_ids(*one))
                .copied()
                .filter(|id| is_one(*id))
                .collect()
        }
        DefKind::Trait => tcx
            .associated_item_def_ids(id)
            .iter()
            .copied()
            .filter(|id| is_one(*id))
            .collect(),
        // `impl File {..}` in a function or a const has no path.
        _ => Vec::new(),
    }
}

//! The text of each package of a build, as the build has it: for a question about what some package does to the whole program,
//! such as which one gives the linker a name. The graph has no such text, and the records of packages only what others can name.
//!
//! Left out is only what no build has on this platform, with these features and with what the build script and the flags said
//! ([`ActiveCfg::is_never`]). Macros are not expanded: what they are given and what they are made of is text like any other. A file
//! that no `mod` or `include!` leads to is not read, and if one of those could not be followed, that is said.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, Group};
pub use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens as _;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::visit_mut::{self, VisitMut};
use walkdir::WalkDir;

use super::features::BuiltWith;
use super::include;
use super::leads::{Leads, Of, To, Words, has_way_out, is as is_word, texts_in};
use super::packages::Packages;
use crate::discovery::build_script::Given as GivenFlags;
use crate::discovery::{BuildScript, CrateContext, DependencyMap as _, TargetKind, context_with};
use crate::error::SynParserError;
use crate::parser::visitor::{ActiveCfg, AskedFeatures, in_parallel, with_texts};
use crate::resolve::module_files::Place;
use crate::resolve::module_tree::PathNormalize as _;

/// A package of a build, with one set of features.
///
/// Who asks gives the words that he looks for. If none of them stands in a file of the package, and nothing leads to a file
/// elsewhere, the files are not taken apart, and there are none here.
pub struct BuiltPackage {
    pub name: String,
    pub folder: PathBuf,
    /// Whether `cargo build` makes it. If not, only `cargo test` does.
    pub is_in_program: bool,
    /// Whether it runs while others are compiled: a procedural macro, a build script, or something that one of them uses. Then a
    /// text in it can become code of the others.
    pub makes_code: bool,
    pub files: Vec<BuiltFile>,
    /// Files with one of the words that can be part of it, and nobody knows whether: what the build script wrote and no
    /// `include!` here names, and the others of the package if there is an [`Unfollowed::InPackage`] or a macro that leads to a
    /// file ([`Leads`]).
    pub beside: Vec<BuiltFile>,
    pub unfollowed: Vec<Unfollowed>,
}

pub struct BuiltFile {
    pub path: PathBuf,
    pub text: BuiltText,
}

pub enum BuiltText {
    /// Without what the build leaves out. In [`BuiltPackage::beside`] with all.
    File(syn::File),
    /// What is no file for `syn`: edition 2015, or an expression that is included. With all that a `cfg` can leave out.
    Tokens(TokenStream),
    /// What is no Rust.
    Text(String),
}

/// Why there can be more than what was read. Each says what it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfollowed {
    /// It can only be a file of the package.
    InPackage(String),
    /// It can be anything.
    Anywhere(String),
}

/// What is asked for of one package.
struct Job<'a> {
    built: BuiltWith<'a>,
    is_member: bool,
    for_tests: bool,
}

/// What one package has by itself.
struct Followed {
    package: BuiltPackage,
    /// Each file that it was followed to.
    seen: HashSet<PathBuf>,
    /// Files with one of the words that it was not followed to: in its folder, and from its build script.
    with_word: Vec<PathBuf>,
    written: Vec<PathBuf>,
    /// What a macro is given.
    given: Given,
    /// What its own macros lead to.
    leads: Leads,
    /// Why the build script can write another file than those, if nobody knows what it writes.
    open_script: Option<String>,
}

/// What a package gives to macros that can lead to a file with it.
#[derive(Default)]
struct Given {
    /// Whether a macro can lead to a file with it alone: with `include`, with `mod` without what belongs to it, or with a module
    /// and a `path = ..`.
    leads: bool,
    /// Whether one of these words can be kept for another call: a `mod` that is more than `Token![mod]`.
    can_be_kept: bool,
    /// A `mod name;` or a `mod name { .. }`. It leads to another file if the macro can write it anew ([`Leads::rewrites`]).
    has_module: bool,
    /// Files elsewhere, by a path from the file with the call.
    files: Vec<PathBuf>,
    /// Whether there is a path out of the folder, or a part of one, that is no file from there.
    has_way_out: bool,
    /// Whether one of the files is outside of the folder and can lead to another: nobody follows it from there.
    leads_on: bool,
    /// Whether the same macro gets one of the words.
    leads_out: bool,
}

pub(super) fn all<R: Send>(
    packages: &Packages,
    words: &[&str],
    of: impl Fn(&BuiltPackage) -> R + Send + Sync,
) -> Result<Vec<R>, SynParserError> {
    let build = packages.build();
    let all: Vec<_> = build.all();
    let of_macros: HashSet<&Path> = build
        .macro_folders()
        .flat_map(|folder| build.with_needs(folder))
        .collect();
    let mut jobs = Vec::new();
    for built in all {
        let is_member = build.selection.has(built.folder);
        // Others get a package without its tests.
        let parts = match is_member {
            true => [
                built.is_in_program.then_some(false),
                built.is_in_tests.then_some(true),
            ],
            false => [Some(!built.is_in_program), None],
        };
        jobs.extend(parts.into_iter().flatten().map(|for_tests| Job {
            built,
            is_member,
            for_tests,
        }));
    }
    let leading = in_parallel(jobs.iter().collect(), |job: &Job| {
        let of = match of_macros.contains(job.built.folder) {
            true => Of::Code,
            false => Of::Others,
        };
        (job.built.folder, with_texts(|| job.leads(packages, of)))
    })?;
    let leading: Vec<_> = leading
        .into_iter()
        .filter(|(_, leads)| *leads != Leads::default())
        .collect();
    let mut found = in_parallel(jobs, |job| {
        let needs = build.with_needs(job.built.folder);
        let leading = leading
            .iter()
            .filter(|(folder, _)| *folder != job.built.folder && needs.contains(folder));
        let leads = leading.fold(Leads::default(), |all, (_, leads)| all.with(*leads));
        with_texts(|| of(&job.read(packages, words, leads)))
    })?;
    let unknown = |name: &str, is_in_program, why: String| BuiltPackage {
        name: name.to_string(),
        folder: PathBuf::new(),
        is_in_program,
        makes_code: false,
        files: Vec::new(),
        beside: Vec::new(),
        unfollowed: vec![Unfollowed::Anywhere(why)],
    };
    for (name, is_in_program) in build.lacking() {
        let why = "it is not on this machine, or the build can have several of it".to_string();
        found.push(of(&unknown(name, is_in_program, why)));
    }
    for file in packages.unread_files() {
        let name = file.path.display().to_string();
        found.push(of(&unknown(&name, true, file.error)));
    }
    Ok(found)
}

impl Job<'_> {
    /// What the macros lead to that this package lets others call, in whatever file it has them.
    fn leads(&self, packages: &Packages, of: Of) -> Leads {
        let folder = self.built.folder;
        // What is only in its tests nobody else has.
        if self.is_member && self.for_tests && self.built.is_in_program {
            return Leads::default();
        }
        let Followed {
            package,
            seen,
            given,
            leads,
            ..
        } = self.follow(packages, &[], false);
        let in_any = is_open(&package, leads, &given);
        let (mut own, others): (BTreeSet<_>, BTreeSet<_>) =
            files_of(folder).partition(|path| is_rust(path) && !is_apart(folder, path));
        own.extend(seen.into_iter().chain(given.files));
        let all = leads_of(&own, of);
        // A text of words can read as tokens too, but it defines no macro.
        match in_any {
            true => all.with(leads_of(&others, Of::Others)),
            false => all,
        }
    }

    /// `leads`: what the macros lead to that others let this package call.
    fn read(&self, packages: &Packages, words: &[&str], leads: Leads) -> BuiltPackage {
        let folder = self.built.folder;
        let Followed {
            mut package,
            seen,
            mut with_word,
            written,
            given,
            leads: own,
            open_script,
        } = self.follow(packages, words, leads.to > To::Nowhere || leads.rewrites);
        // The package can call its own macros elsewhere than where they stand, and what it gives to a macro can end up elsewhere.
        let leads = own.with(leads);
        let is_open = is_open(&package, leads, &given);
        if let (true, Some(why)) = (is_open || leads.to == To::Written, open_script) {
            // What could not be followed can be a file that the script writes. What it sets is open for each `cfg` by itself.
            package.unfollowed.push(Unfollowed::Anywhere(why));
        }
        let has_way_out = leads.has_way_out
            || given.leads_out
            || (given.has_way_out || given.leads_on) && leads.to >= To::InPackage
            || leads.makes_macro && (given.can_be_kept && given.has_way_out || given.leads_on);
        if leads.to == To::Anywhere || is_open && has_way_out {
            let why = "a macro can lead to a file that is not in the package with the call";
            package
                .unfollowed
                .push(Unfollowed::Anywhere(why.to_string()));
        }
        if is_open {
            // Also one that a `cfg` leaves out where it is named: the macro can name it a second time.
            with_word.retain(|path| self.is_member || !is_apart(folder, path));
            let given = given.files.into_iter();
            with_word.extend(given.filter(|path| can_have(path, words)));
        } else {
            with_word.clear();
        }
        let beside = with_word.into_iter().chain(written);
        let beside: BTreeSet<_> = beside.filter(|path| !seen.contains(path)).collect();
        let beside = beside.into_iter();
        package.beside = beside.map(|path| BuiltFile::read(path).0).collect();
        package
    }

    /// `is_wanted`: whether the files are read in any case, and not only if one of them has a word or leads out of the folder.
    fn follow(&self, packages: &Packages, words: &[&str], is_wanted: bool) -> Followed {
        let folder = self.built.folder;
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let mut followed = Followed {
            package: BuiltPackage {
                name: name.into(),
                folder: folder.to_path_buf(),
                is_in_program: !self.for_tests,
                makes_code: self.built.for_host,
                files: Vec::new(),
                beside: Vec::new(),
                unfollowed: Vec::new(),
            },
            seen: HashSet::new(),
            with_word: Vec::new(),
            written: Vec::new(),
            given: Given::default(),
            leads: Leads::default(),
            open_script: None,
        };
        let package = &mut followed.package;
        let asked = AskedFeatures::These {
            names: self.built.enabled.names.clone(),
            default: false,
        };
        let has_target = |kind: &TargetKind| match kind {
            TargetKind::Lib => true,
            TargetKind::Bin => self.is_member,
            TargetKind::Test | TargetKind::Example | TargetKind::Bench => {
                self.is_member && self.for_tests
            }
        };
        let context = match context_with(folder, &asked, packages.built_in(), has_target) {
            Ok(Some(context)) => context,
            // A program that somebody depends on for its build script alone: Cargo links nothing of it.
            Ok(None) => return followed,
            Err(error) => {
                let why = Unfollowed::Anywhere(error.to_string());
                package.unfollowed.push(why);
                return followed;
            }
        };
        package.name = context.name.clone();
        if !self.built.enabled.is_sure {
            let why = "the build can have it in another version or with other features";
            package
                .unfollowed
                .push(Unfollowed::Anywhere(why.to_string()));
        }
        let (mut leads_away, mut has_own_cfg_if) = (false, false);
        let all: Vec<_> = files_of(folder).collect();
        for path in &all {
            match std::fs::read(path) {
                Ok(text) => {
                    let text = String::from_utf8_lossy(&text);
                    leads_away |= can_lead_away(&text);
                    has_own_cfg_if |= text.contains("macro_rules! cfg_if");
                    if has_word(&text, words) && can_be_rust(path, &text) {
                        followed.with_word.push(path.clone());
                    }
                }
                Err(error) => {
                    let why = format!("`{}`: {error}", path.display());
                    package.unfollowed.push(Unfollowed::Anywhere(why));
                }
            }
        }
        let script = context.build_script.as_ref();
        if let Some(BuildScript::Ran(run)) = script {
            let written = files_of(&run.out_dir).filter(|path| can_have(path, words));
            followed.written = written.collect();
        }
        let open_script = script.filter(|one| one.open_kind().is_some());
        followed.open_script = open_script.map(|one| one.problem().unwrap_or_default());
        let is_outside = |root: &PathBuf| !root.normalize().starts_with(folder);
        let leads_away = leads_away || context.targets.iter().any(|one| is_outside(&one.root));
        let has_any = !followed.with_word.is_empty() || !followed.written.is_empty();
        if !(is_wanted || has_any || leads_away || open_script.is_some()) {
            return followed;
        }

        let mut needs = context.dependencies.inner_map().iter();
        let needs_cfg_if = needs.any(|(name, spec)| spec.package().unwrap_or(name) == "cfg-if");
        let flags = GivenFlags::find(packages.built_in(), &context.name, context.cfg.triple());
        let cfg = ActiveCfg::clone(&context.cfg).with_given(&flags);
        let kept = Kept {
            cfg: match self.for_tests && self.is_member {
                true => cfg.with_tests(),
                false => cfg,
            },
            knows_cfg_if: needs_cfg_if && !has_own_cfg_if,
        };
        let mut reader = Reader::new(&context, kept);
        let roots = context.targets.iter().map(|target| &target.root);
        roots.for_each(|root| reader.read_from(root));
        let Reader {
            seen,
            files,
            unfollowed,
            given,
            ..
        } = reader;
        package.files = files;
        package.unfollowed.extend(unfollowed);
        followed.given = given;
        followed.seen = seen.into_keys().collect();
        let all = all.into_iter().filter(|path| is_rust(path));
        let all: BTreeSet<_> = all.chain(followed.seen.clone()).collect();
        followed.leads = leads_of(&all, Of::Itself);
        followed
    }
}

/// Whether the package can have a file that it was not followed to. `leads`: what the macros lead to that it can call.
fn is_open(package: &BuiltPackage, leads: Leads, given: &Given) -> bool {
    let in_package = |one: &Unfollowed| matches!(one, Unfollowed::InPackage(_));
    package.unfollowed.iter().any(in_package)
        || leads.to >= To::InPackage
        || leads.rewrites && (given.has_module || leads.gives_module)
        || given.leads
}

/// Whether the file is of the tests and examples of a package, or of its build script. They are in no build of who uses it.
fn is_apart(folder: &Path, path: &Path) -> bool {
    let inner = path.strip_prefix(folder).unwrap_or(path);
    let apart = ["tests", "examples", "benches", "build.rs"];
    apart.iter().any(|one| inner.starts_with(one))
}

/// What the macros in these files lead to.
fn leads_of(files: &BTreeSet<PathBuf>, of: Of) -> Leads {
    let texts = files.iter().filter_map(|path| std::fs::read(path).ok());
    let leads = texts.map(|text| Leads::of(&String::from_utf8_lossy(&text), of));
    leads.fold(Leads::default(), Leads::with)
}

fn has_word(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

/// A file with another ending can be Rust as well: `include!` takes any name.
fn can_be_rust(path: &Path, text: &str) -> bool {
    is_rust(path) || text.parse::<TokenStream>().is_ok()
}

fn is_rust(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "rs")
}

/// Whether the file can have code with one of the words. One that cannot be read can.
fn can_have(path: &Path, words: &[&str]) -> bool {
    std::fs::read(path).map_or(true, |text| {
        let text = String::from_utf8_lossy(&text);
        has_word(&text, words) && can_be_rust(path, &text)
    })
}

/// The files in a folder and below it, without those of other packages there.
fn files_of(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let walk = WalkDir::new(folder).sort_by_file_name().into_iter();
    let walk = walk.filter_entry(|entry| {
        let is_other = entry.file_name() == "target" || entry.path().join("Cargo.toml").is_file();
        entry.depth() == 0 || !(entry.file_type().is_dir() && is_other)
    });
    let files = walk.flatten().filter(|entry| entry.file_type().is_file());
    files.map(|entry| entry.into_path())
}

/// Whether the text can have what leads to a file outside of the folder: an `include!`, also by another name, or a `#[path]`.
/// Each needs its word. Lines that are only a comment do not count.
fn can_lead_away(text: &str) -> bool {
    let is_part = |one: char| one.is_alphanumeric() || one == '_';
    let has = |line: &str, word: &str| {
        line.match_indices(word).any(|(at, _)| {
            !line[..at].ends_with(is_part) && !line[at + word.len()..].starts_with(is_part)
        })
    };
    let mut lines = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    lines.any(|line| has(line, "include") || has(line, "path"))
}

impl BuiltFile {
    /// With the problem if it cannot be read.
    fn read(path: PathBuf) -> (Self, Option<String>) {
        let (_, text) = include::read(path.clone());
        let (text, problem) = match text {
            Ok(text) => (BuiltText::of(text), None),
            Err(gap) => (BuiltText::Text(String::new()), Some(gap.to_string())),
        };
        (Self { path, text }, problem)
    }
}

impl BuiltText {
    fn of(text: String) -> Self {
        match syn::parse_file(&text) {
            Ok(file) => Self::File(file),
            Err(_) => match text.parse() {
                Ok(tokens) => Self::Tokens(tokens),
                Err(_) => Self::Text(text),
            },
        }
    }
}

/// Follows a package from the root file of each target.
struct Reader<'a> {
    context: &'a CrateContext,
    kept: Kept,
    /// Each file with the places that the modules in it were looked for from.
    seen: HashMap<PathBuf, Vec<Place>>,
    files: Vec<BuiltFile>,
    unfollowed: Vec<Unfollowed>,
    given: Given,
}

impl<'a> Reader<'a> {
    fn new(context: &'a CrateContext, kept: Kept) -> Self {
        Self {
            context,
            kept,
            seen: HashMap::new(),
            files: Vec::new(),
            unfollowed: Vec::new(),
            given: Given::default(),
        }
    }

    /// The root file of a target.
    fn read_from(&mut self, root: &Path) {
        let place = Place::of_file(root, None);
        self.read(place.into_iter().map(|place| (root.normalize(), place)));
    }

    fn read(&mut self, files: impl Iterator<Item = (PathBuf, Place)>) {
        let mut open: Vec<_> = files.collect();
        while let Some((path, place)) = open.pop() {
            let seen = self.seen.entry(path.clone()).or_default();
            if seen.contains(&place) {
                continue;
            }
            let is_new = seen.is_empty();
            seen.push(place.clone());
            let (mut file, problem) = BuiltFile::read(path);
            if let Some(why) = problem {
                self.unfollowed.push(Unfollowed::Anywhere(why));
                continue;
            }
            let mut ways = Ways {
                context: self.context,
                file: &file.path.clone(),
                place,
                open: &mut open,
                unfollowed: &mut self.unfollowed,
                given: &mut self.given,
                knows_cfg_if: self.kept.knows_cfg_if,
                is_in_rules: false,
            };
            match &mut file.text {
                BuiltText::File(file) => {
                    self.kept.visit_file_mut(file);
                    ways.visit_file(file);
                }
                BuiltText::Tokens(tokens) => ways.tokens(tokens.clone(), false),
                BuiltText::Text(_) => {
                    let why = format!("`{}` is no Rust", file.path.display());
                    ways.unfollowed.push(Unfollowed::InPackage(why));
                }
            }
            if is_new {
                self.files.push(file);
            }
        }
    }
}

/// Takes out what the build leaves out: items, statements, and what a `cfg_attr` adds. A field, an arm or an argument stays.
struct Kept {
    cfg: ActiveCfg,
    /// Whether `cfg_if!` is the macro of the package `cfg-if`.
    knows_cfg_if: bool,
}

impl Kept {
    fn can_have(&self, condition: &str) -> bool {
        !self.cfg.is_never(&[condition], !self.cfg.has_tests())
    }

    /// Puts what a `cfg_attr` adds in its place. One that cannot be read stays as it is.
    fn settle(&self, attributes: &mut Vec<syn::Attribute>) {
        let all = std::mem::take(attributes);
        for attribute in all {
            let added = match &attribute.meta {
                syn::Meta::List(list) if list.path.is_ident("cfg_attr") => list
                    .parse_args_with(Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
                    .ok(),
                _ => None,
            };
            let Some(mut added) = added.map(Punctuated::into_iter) else {
                attributes.push(attribute);
                continue;
            };
            let condition = added.next().map(|one| one.to_token_stream().to_string());
            if condition.is_some_and(|condition| self.can_have(&condition)) {
                let mut added = added
                    .map(|meta| syn::Attribute {
                        meta,
                        ..attribute.clone()
                    })
                    .collect();
                self.settle(&mut added);
                attributes.extend(added);
            }
        }
    }

    /// `if #[cfg(..)] { .. } else if #[cfg(..)] { .. } else { .. }` without what is in the brackets that the build leaves out.
    fn branches(&self, tokens: TokenStream) -> TokenStream {
        let (mut left, mut before) = (TokenStream::new(), None);
        // Whether the next branch can be there, and any after it.
        let (mut is_on, mut can_follow) = (true, true);
        for token in tokens {
            let token = match token {
                TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => {
                    let inside = match is_on {
                        true => self.branches(group.stream()),
                        false => TokenStream::new(),
                    };
                    TokenTree::Group(Group::new(Delimiter::Brace, inside))
                }
                TokenTree::Group(group)
                    if group.delimiter() == Delimiter::Bracket && before == Some("if") =>
                {
                    let condition = syn::parse2::<syn::MetaList>(group.stream());
                    if let Ok(condition) = condition.map(|one| one.tokens.to_string()) {
                        is_on = can_follow && self.can_have(&condition);
                        can_follow &= self.can_have(&format!("not({condition})"));
                    }
                    TokenTree::Group(group)
                }
                other => other,
            };
            match &token {
                TokenTree::Ident(word) if word == "if" => before = Some("if"),
                TokenTree::Ident(word) if word == "else" => (before, is_on) = (None, can_follow),
                TokenTree::Punct(_) => {}
                // An item that is no branch of this.
                TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket => {}
                _ => before = None,
            }
            left.extend([token]);
        }
        left
    }

    fn keeps(&self, attributes: &mut Vec<syn::Attribute>) -> bool {
        self.settle(attributes);
        attributes.iter().all(|attribute| match &attribute.meta {
            syn::Meta::List(list) if list.path.is_ident("cfg") => {
                self.can_have(&list.tokens.to_string())
            }
            _ => true,
        })
    }
}

/// The attributes of what can stand in a list, `None` for what `syn` does not read.
fn of_item(item: &mut syn::Item) -> Option<&mut Vec<syn::Attribute>> {
    use syn::Item::*;
    Some(match item {
        Const(one) => &mut one.attrs,
        Enum(one) => &mut one.attrs,
        ExternCrate(one) => &mut one.attrs,
        Fn(one) => &mut one.attrs,
        ForeignMod(one) => &mut one.attrs,
        Impl(one) => &mut one.attrs,
        Macro(one) => &mut one.attrs,
        Mod(one) => &mut one.attrs,
        Static(one) => &mut one.attrs,
        Struct(one) => &mut one.attrs,
        Trait(one) => &mut one.attrs,
        TraitAlias(one) => &mut one.attrs,
        Type(one) => &mut one.attrs,
        Union(one) => &mut one.attrs,
        Use(one) => &mut one.attrs,
        _ => return None,
    })
}

fn of_impl_item(item: &mut syn::ImplItem) -> Option<&mut Vec<syn::Attribute>> {
    Some(match item {
        syn::ImplItem::Const(one) => &mut one.attrs,
        syn::ImplItem::Fn(one) => &mut one.attrs,
        syn::ImplItem::Type(one) => &mut one.attrs,
        syn::ImplItem::Macro(one) => &mut one.attrs,
        _ => return None,
    })
}

fn of_trait_item(item: &mut syn::TraitItem) -> Option<&mut Vec<syn::Attribute>> {
    Some(match item {
        syn::TraitItem::Const(one) => &mut one.attrs,
        syn::TraitItem::Fn(one) => &mut one.attrs,
        syn::TraitItem::Type(one) => &mut one.attrs,
        syn::TraitItem::Macro(one) => &mut one.attrs,
        _ => return None,
    })
}

fn of_foreign_item(item: &mut syn::ForeignItem) -> Option<&mut Vec<syn::Attribute>> {
    Some(match item {
        syn::ForeignItem::Fn(one) => &mut one.attrs,
        syn::ForeignItem::Static(one) => &mut one.attrs,
        syn::ForeignItem::Type(one) => &mut one.attrs,
        syn::ForeignItem::Macro(one) => &mut one.attrs,
        _ => return None,
    })
}

fn of_statement(statement: &mut syn::Stmt) -> Option<&mut Vec<syn::Attribute>> {
    match statement {
        syn::Stmt::Local(one) => Some(&mut one.attrs),
        syn::Stmt::Item(item) => of_item(item),
        syn::Stmt::Macro(one) => Some(&mut one.attrs),
        // The attribute of `#[cfg(..)] { .. }` and `#[cfg(..)] call();`. Before `a.b()` it is deeper in, and then all stays.
        syn::Stmt::Expr(syn::Expr::Block(one), _) => Some(&mut one.attrs),
        syn::Stmt::Expr(syn::Expr::Unsafe(one), _) => Some(&mut one.attrs),
        syn::Stmt::Expr(syn::Expr::Call(one), _) => Some(&mut one.attrs),
        syn::Stmt::Expr(..) => None,
    }
}

impl VisitMut for Kept {
    fn visit_file_mut(&mut self, file: &mut syn::File) {
        if !self.keeps(&mut file.attrs) {
            file.items.clear();
            file.attrs.clear();
        }
        file.items
            .retain_mut(|item| of_item(item).is_none_or(|attributes| self.keeps(attributes)));
        visit_mut::visit_file_mut(self, file);
    }

    fn visit_item_mod_mut(&mut self, module: &mut syn::ItemMod) {
        if let Some((_, items)) = &mut module.content {
            // `mod a { #![cfg(..)] }` has its attributes among those of the module, which was asked already.
            items.retain_mut(|item| of_item(item).is_none_or(|attributes| self.keeps(attributes)));
        }
        visit_mut::visit_item_mod_mut(self, module);
    }

    fn visit_item_impl_mut(&mut self, one: &mut syn::ItemImpl) {
        one.items
            .retain_mut(|item| of_impl_item(item).is_none_or(|attributes| self.keeps(attributes)));
        visit_mut::visit_item_impl_mut(self, one);
    }

    fn visit_item_trait_mut(&mut self, one: &mut syn::ItemTrait) {
        one.items
            .retain_mut(|item| of_trait_item(item).is_none_or(|attributes| self.keeps(attributes)));
        visit_mut::visit_item_trait_mut(self, one);
    }

    fn visit_item_foreign_mod_mut(&mut self, one: &mut syn::ItemForeignMod) {
        one.items.retain_mut(|item| {
            of_foreign_item(item).is_none_or(|attributes| self.keeps(attributes))
        });
        visit_mut::visit_item_foreign_mod_mut(self, one);
    }

    fn visit_block_mut(&mut self, block: &mut syn::Block) {
        block
            .stmts
            .retain_mut(|one| of_statement(one).is_none_or(|attributes| self.keeps(attributes)));
        visit_mut::visit_block_mut(self, block);
    }

    fn visit_macro_mut(&mut self, call: &mut syn::Macro) {
        let last = call.path.segments.last();
        if self.knows_cfg_if && last.is_some_and(|last| last.ident == "cfg_if") {
            call.tokens = self.branches(std::mem::take(&mut call.tokens));
        }
    }

    fn visit_attributes_mut(&mut self, attributes: &mut Vec<syn::Attribute>) {
        self.settle(attributes);
    }
}

/// Finds which files a file leads to.
struct Ways<'a> {
    context: &'a CrateContext,
    file: &'a Path,
    place: Place,
    open: &'a mut Vec<(PathBuf, Place)>,
    unfollowed: &'a mut Vec<Unfollowed>,
    given: &'a mut Given,
    knows_cfg_if: bool,
    /// Whether this is what a `macro_rules!` is made of.
    is_in_rules: bool,
}

impl Ways<'_> {
    /// `mod name;`. `paths`: what stands in a `#[path]`, several if a `cfg` decides and nobody knows how. Gives whether a
    /// file was found.
    fn module(&mut self, name: &str, paths: &[String]) -> bool {
        let asked = paths.iter().map(|path| Some(&path[..]));
        // Of a `cfg_attr` in a macro, or in what the build leaves out, nobody asks whether it holds.
        let asked: Vec<_> = asked.chain([None]).collect();
        let mut is_found = false;
        for path in asked {
            let files = self.place.files_named(name, path).unwrap_or_default();
            for (file, place) in files {
                if file.is_file() {
                    is_found = true;
                    self.open.push((file, place));
                }
            }
        }
        is_found
    }

    fn in_package(&mut self, why: String) {
        let why = format!("`{}`: {why}", self.file.display());
        self.unfollowed.push(Unfollowed::InPackage(why));
    }

    fn include(&mut self, argument: &str) {
        let found = include::file(argument, self.file, self.context);
        // A macro means a file beside its call, and that there is none beside itself is no fault ([`Leads`]).
        let is_there =
            |found: &Result<(PathBuf, _), _>| found.as_ref().is_ok_and(|(path, _)| path.is_file());
        if self.is_in_rules && !is_there(&found) {
            return;
        }
        match found {
            Ok((path, _)) => match Place::of_file(&path, None) {
                Ok(place) => self.open.push((path, place)),
                Err(error) => self.in_package(error.to_string()),
            },
            Err(gap) => self.in_package(gap.to_string()),
        }
    }

    /// What stands in no item that `syn` reads: a `mod name;` and an `include!` in it count as if they stood here. Who calls a
    /// macro that was made elsewhere is asked by [`Leads`]. `is_given`: whether a macro gets it, and its words are noted.
    fn tokens(&mut self, tokens: TokenStream, is_given: bool) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let is = |at: usize, sign: char| matches!(tokens.get(at), Some(TokenTree::Punct(one)) if one.as_char() == sign);
        let is_name = |at: usize| matches!(tokens.get(at), Some(TokenTree::Ident(_)));
        let is_gap = |at: usize| at > 0 && is(at - 1, '$');
        // The attributes before an item
        let mut before = TokenStream::new();
        for (at, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => {
                    let is_called = at > 1 && is(at - 1, '!') && is_name(at - 2);
                    if is_called && !is_given {
                        self.note(
                            Words::given(&tokens[at - 2], group.stream()),
                            group.stream(),
                        );
                    }
                    self.tokens(group.stream(), is_given || is_called);
                    match at > 0 && (is(at - 1, '#') || is(at - 1, '!')) {
                        true => before.extend(group.stream()),
                        false => before = TokenStream::new(),
                    }
                }
                TokenTree::Punct(sign) if sign.as_char() == ';' => before = TokenStream::new(),
                TokenTree::Ident(word) if is_word(word, "include") && !is_gap(at) => {
                    match tokens.get(at + 2) {
                        _ if !is(at + 1, '!') => {}
                        Some(TokenTree::Group(group)) => {
                            self.include(&group.stream().to_string());
                        }
                        _ if self.is_in_rules => {}
                        _ => self.in_package("an `include!` that a macro makes".to_string()),
                    }
                }
                TokenTree::Ident(word) if is_word(word, "mod") && !is_gap(at) => {
                    match tokens.get(at + 1) {
                        Some(TokenTree::Ident(name)) if is(at + 2, ';') => {
                            let paths = paths_in(before.clone());
                            // None is no fault: the macro can be called elsewhere ([`Leads`]), or only speaks of such a line.
                            self.module(&name.to_string(), &paths);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    /// What one macro is given.
    fn note(&mut self, words: Words, tokens: TokenStream) {
        let can_lead = words.has_include || words.has_mod || words.has_module && words.has_path;
        self.given.leads |= can_lead || words.has_keyword;
        self.given.can_be_kept |= can_lead;
        self.given.has_module |= words.has_module;
        let mut texts = Vec::new();
        texts_in(tokens, &mut texts);
        let mut is_way_out = false;
        for text in &texts {
            let files = self.files(text);
            let is_unknown = files.is_empty() && has_way_out(text);
            let leads_on = files.iter().any(|path| self.leads_on(path));
            self.given.has_way_out |= is_unknown;
            self.given.leads_on |= leads_on;
            is_way_out |= is_unknown || leads_on;
            self.given.files.extend(files);
        }
        self.given.leads_out |= is_way_out && words != Words::default();
    }

    /// The files that a macro can mean by a text, if it is a path out of the folder or a part of one.
    fn files(&self, text: &str) -> Vec<PathBuf> {
        let inner = text.trim_start_matches('/');
        // What stands behind `env!("CARGO_MANIFEST_DIR")` starts with a `/` too.
        if !has_way_out(text) && inner == text {
            return Vec::new();
        }
        let root = &self.context.root_path;
        let found = [self.file.with_file_name(text), root.join(inner)];
        let found = found.iter().map(|path| path.normalize());
        found.filter(|path| path.is_file()).collect()
    }

    /// Whether the file is outside of the folder and can lead to another. Nobody follows it from there.
    fn leads_on(&self, path: &Path) -> bool {
        let text = std::fs::read(path).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        !path.starts_with(&self.context.root_path) && (can_lead_away(&text) || text.contains("mod"))
    }
}

/// The text after each `path =`.
fn paths_in(tokens: TokenStream) -> Vec<String> {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) => found.extend(paths_in(group.stream())),
            TokenTree::Ident(word) if is_word(word, "path") => {
                let text = tokens.get(at + 2).map(ToString::to_string);
                let text = text.and_then(|text| syn::parse_str::<syn::LitStr>(&text).ok());
                found.extend(text.map(|text| text.value()));
            }
            _ => {}
        }
    }
    found
}

impl<'a> Visit<'a> for Ways<'_> {
    fn visit_item_mod(&mut self, module: &'a syn::ItemMod) {
        let attributes = module.attrs.iter();
        // A `cfg_attr` is only there if what the build leaves out is followed too.
        let is_path = |attribute: &&syn::Attribute| {
            ["path", "cfg_attr"].iter().any(|name| {
                attribute
                    .path()
                    .get_ident()
                    .is_some_and(|one| is_word(one, name))
            })
        };
        let paths = attributes
            .filter(is_path)
            .flat_map(|attribute| paths_in(attribute.meta.to_token_stream()));
        let paths: Vec<_> = paths.collect();
        let name = module.ident.to_string();
        if module.content.is_none() {
            if !self.module(&name, &paths) {
                self.in_package(format!("there is no file for `mod {name};`"));
            }
            return;
        }
        let mut places: Vec<_> = paths
            .iter()
            .map(|path| self.place.of_inline_named(&name, Some(path)))
            .collect();
        // See [`Self::module`] for a `cfg_attr`.
        let mut attributes = module.attrs.iter();
        if places.is_empty()
            || attributes.any(|one| {
                one.path()
                    .get_ident()
                    .is_some_and(|one| is_word(one, "cfg_attr"))
            })
        {
            places.push(self.place.of_inline_named(&name, None));
        }
        for place in places {
            let outer = std::mem::replace(&mut self.place, place);
            visit::visit_item_mod(self, module);
            self.place = outer;
        }
    }

    fn visit_macro(&mut self, call: &'a syn::Macro) {
        match call.path.segments.last() {
            Some(last) if is_word(&last.ident, "include") => self.include(&call.tokens.to_string()),
            Some(last) if last.ident == "macro_rules" => {
                let outer = std::mem::replace(&mut self.is_in_rules, true);
                self.tokens(call.tokens.clone(), false);
                self.is_in_rules = outer;
            }
            last => {
                let is_known = last.is_some_and(|last| last.ident == "cfg_if") && self.knows_cfg_if;
                if !is_known {
                    let name = last.map(|last| TokenTree::Ident(last.ident.clone()));
                    let words = match &name {
                        Some(name) => Words::given(name, call.tokens.clone()),
                        None => Words::of(call.tokens.clone()),
                    };
                    self.note(words, call.tokens.clone());
                }
                self.tokens(call.tokens.clone(), !is_known);
            }
        }
    }

    /// What an attribute macro is given
    fn visit_meta_list(&mut self, list: &'a syn::MetaList) {
        self.note(Words::of(list.tokens.clone()), list.tokens.clone());
        self.tokens(list.tokens.clone(), true);
    }

    fn visit_item(&mut self, item: &'a syn::Item) {
        if let syn::Item::Verbatim(tokens) = item {
            self.tokens(tokens.clone(), false);
        }
        visit::visit_item(self, item);
    }
}

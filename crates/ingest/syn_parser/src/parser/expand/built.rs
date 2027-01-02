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
use super::leads::{Leads, Of, To, texts_in};
use super::packages::Packages;
use crate::discovery::build_script::Given;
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
    /// What the macros lead to that others let this package call.
    leads: Leads,
    is_member: bool,
    for_tests: bool,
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
    let folders: BTreeSet<&Path> = all.iter().map(|built| built.folder).collect();
    let folders = folders.into_iter().collect();
    let leading = in_parallel(folders, |folder| {
        let of = match of_macros.contains(folder) {
            true => Of::Code,
            false => Of::Others,
        };
        let mut files = files_of(folder);
        files.retain(|path| !is_apart(folder, path));
        (folder, leads_of(&files, of))
    })?;
    let leading: Vec<_> = leading
        .into_iter()
        .filter(|(_, leads)| *leads != Leads::default())
        .collect();
    let mut jobs = Vec::new();
    for built in all {
        let needs = build.with_needs(built.folder);
        let leading = leading
            .iter()
            .filter(|(folder, _)| *folder != built.folder && needs.contains(folder));
        let leads = leading.fold(Leads::default(), |all, (_, leads)| all.with(*leads));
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
            leads,
            is_member,
            for_tests,
        }));
    }
    let mut found = in_parallel(jobs, |job| with_texts(|| of(&job.read(packages, words))))?;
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
    fn read(&self, packages: &Packages, words: &[&str]) -> BuiltPackage {
        let folder = self.built.folder;
        let mut package = BuiltPackage {
            name: folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            folder: folder.to_path_buf(),
            is_in_program: !self.for_tests,
            makes_code: self.built.for_host,
            files: Vec::new(),
            beside: Vec::new(),
            unfollowed: Vec::new(),
        };
        let asked = AskedFeatures::These {
            names: self.built.enabled.names.clone(),
            default: false,
        };
        let is_wanted = |kind: &TargetKind| match kind {
            TargetKind::Lib => true,
            TargetKind::Bin => self.is_member,
            TargetKind::Test | TargetKind::Example | TargetKind::Bench => {
                self.is_member && self.for_tests
            }
        };
        let context = match context_with(folder, &asked, packages.built_in(), is_wanted) {
            Ok(Some(context)) => context,
            // A program that somebody depends on for its build script alone: Cargo links nothing of it.
            Ok(None) => return package,
            Err(error) => {
                let why = Unfollowed::Anywhere(error.to_string());
                package.unfollowed.push(why);
                return package;
            }
        };
        package.name = context.name.clone();
        if !self.built.enabled.is_sure {
            let why = "the build can have it in another version or with other features";
            package
                .unfollowed
                .push(Unfollowed::Anywhere(why.to_string()));
        }
        let has_word = |text: &str| words.iter().any(|word| text.contains(word));
        let all = files_of(folder);
        let (mut with_word, mut leads_away, mut has_own_cfg_if) = (Vec::new(), false, false);
        for path in &all {
            match std::fs::read(path) {
                Ok(text) => {
                    let text = String::from_utf8_lossy(&text);
                    leads_away |= can_lead_away(&text);
                    has_own_cfg_if |= text.contains("macro_rules! cfg_if");
                    if has_word(&text) {
                        with_word.push(path.clone());
                    }
                }
                Err(error) => {
                    let why = format!("`{}`: {error}", path.display());
                    package.unfollowed.push(Unfollowed::Anywhere(why));
                }
            }
        }
        let script = context.build_script.as_ref();
        let written = match script {
            Some(BuildScript::Ran(run)) => {
                let found = files_of(&run.out_dir).into_iter();
                found.chain(others_of(&run.out_dir)).collect()
            }
            Some(BuildScript::Gap(_)) | None => Vec::new(),
        };
        let open_script = script.filter(|one| one.open_kind().is_some());
        let is_written = |path: &PathBuf| {
            let text = std::fs::read(path);
            text.map_or(true, |text| has_word(&String::from_utf8_lossy(&text)))
        };
        let written: Vec<_> = written.into_iter().filter(is_written).collect();
        let is_outside = |root: &PathBuf| !root.normalize().starts_with(folder);
        let leads_away = leads_away || context.targets.iter().any(|one| is_outside(&one.root));
        let is_plain = open_script.is_none() && !leads_away && self.leads.to == To::Nowhere;
        if with_word.is_empty() && written.is_empty() && is_plain {
            return package;
        }

        let mut needs = context.dependencies.inner_map().iter();
        let needs_cfg_if = needs.any(|(name, spec)| spec.package().unwrap_or(name) == "cfg-if");
        let given = Given::find(packages.built_in(), &context.name, context.cfg.triple());
        let cfg = ActiveCfg::clone(&context.cfg).with_given(&given);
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
            gives_module,
            ..
        } = reader;
        package.files = files;
        package.unfollowed.extend(unfollowed);
        with_word.retain(|path| !seen.contains_key(path));
        // The package can call its own macros elsewhere than where they stand, and what it gives to a macro can end up elsewhere.
        let own = match with_word.is_empty() && !leads_away {
            true => Leads::default(),
            false => leads_of(&all, Of::Itself),
        };
        let leads = own.with(self.leads);
        let in_package = |one: &Unfollowed| matches!(one, Unfollowed::InPackage(_));
        let is_open = package.unfollowed.iter().any(in_package)
            || leads.to >= To::InPackage
            || leads.moves && gives_module;
        if let (true, Some(script)) = (is_open || leads.to == To::Written, open_script) {
            // What could not be followed can be a file that the script writes. What it sets is open for each `cfg` by itself.
            let why = script.problem().unwrap_or_default();
            package.unfollowed.push(Unfollowed::Anywhere(why));
        }
        if leads.to == To::Anywhere {
            let why = "a macro can lead to a file that is not in the package with the call";
            package
                .unfollowed
                .push(Unfollowed::Anywhere(why.to_string()));
        }
        if is_open {
            // Also one that a `cfg` leaves out where it is named: the macro can name it a second time.
            let more = others_of(folder).into_iter().chain(given);
            with_word.extend(more.filter(is_written));
            with_word.retain(|path| self.is_member || !is_apart(folder, path));
        } else {
            with_word.clear();
        }
        let beside = with_word.into_iter().chain(written);
        let beside: BTreeSet<_> = beside.filter(|path| !seen.contains_key(path)).collect();
        let beside = beside.into_iter();
        package.beside = beside.map(|path| BuiltFile::read(path).0).collect();
        package
    }
}

/// Whether the file is of the tests and examples of a package, or of its build script. They are in no build of who uses it.
fn is_apart(folder: &Path, path: &Path) -> bool {
    let inner = path.strip_prefix(folder).unwrap_or(path);
    let apart = ["tests", "examples", "benches", "build.rs"];
    apart.iter().any(|one| inner.starts_with(one))
}

/// What the macros in these files lead to.
fn leads_of(files: &[PathBuf], of: Of) -> Leads {
    let texts = files.iter().filter_map(|path| std::fs::read(path).ok());
    let leads = texts.map(|text| Leads::of(&String::from_utf8_lossy(&text), of));
    leads.fold(Leads::default(), Leads::with)
}

/// The files with Rust in a folder and below it, without those of other packages there.
fn files_of(folder: &Path) -> Vec<PathBuf> {
    let files = in_folder(folder);
    files.filter(|path| is_rust(path)).collect()
}

/// The files there with another ending that can be Rust as well: `include!` takes any name.
fn others_of(folder: &Path) -> Vec<PathBuf> {
    let can_be = |path: &PathBuf| {
        let text = std::fs::read_to_string(path);
        text.is_ok_and(|text| text.parse::<TokenStream>().is_ok())
    };
    let files = in_folder(folder).filter(|path| !is_rust(path));
    files.filter(can_be).collect()
}

fn is_rust(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "rs")
}

fn in_folder(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let walk = WalkDir::new(folder).sort_by_file_name().into_iter();
    let walk = walk.filter_entry(|entry| {
        let is_other = entry.file_name() == "target" || entry.path().join("Cargo.toml").is_file();
        entry.depth() == 0 || !(entry.file_type().is_dir() && is_other)
    });
    let files = walk.flatten().filter(|entry| entry.file_type().is_file());
    files.map(|entry| entry.into_path())
}

/// Whether the text can have an `include!` or a `#[path = ".."]`, which can lead to a file outside of the package.
fn can_lead_away(text: &str) -> bool {
    let after = |word: &'static str| {
        let found = text.match_indices(word);
        found.map(move |(at, _)| text[at + word.len()..].trim_start())
    };
    after("include").any(|rest| rest.starts_with('!') || rest.starts_with("as "))
        || after("path").any(|rest| {
            let value = rest.strip_prefix('=').map(str::trim_start);
            value.is_some_and(|value| {
                value.starts_with('"') || value.starts_with("r#") || value.starts_with("r\"")
            })
        })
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
    /// Files elsewhere that a macro is given the path of, from the file with the call.
    given: Vec<PathBuf>,
    /// Whether a macro other than `cfg_if!` is given a `mod name;`.
    gives_module: bool,
}

impl<'a> Reader<'a> {
    fn new(context: &'a CrateContext, kept: Kept) -> Self {
        Self {
            context,
            kept,
            seen: HashMap::new(),
            files: Vec::new(),
            unfollowed: Vec::new(),
            given: Vec::new(),
            gives_module: false,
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
                gives_module: &mut self.gives_module,
                knows_cfg_if: self.kept.knows_cfg_if,
                is_in_rules: false,
            };
            match &mut file.text {
                BuiltText::File(file) => {
                    self.kept.visit_file_mut(file);
                    ways.visit_file(file);
                }
                BuiltText::Tokens(tokens) => ways.tokens(tokens.clone()),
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
    given: &'a mut Vec<PathBuf>,
    gives_module: &'a mut bool,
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

    /// What a macro is given or made of: a `mod name;` and an `include!` in it count as if they stood here. Who calls a macro that
    /// was made elsewhere is asked by [`Leads`].
    fn tokens(&mut self, tokens: TokenStream) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let is = |at: usize, sign: char| matches!(tokens.get(at), Some(TokenTree::Punct(one)) if one.as_char() == sign);
        // The attributes before an item
        let mut before = TokenStream::new();
        for (at, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Group(group) => {
                    self.tokens(group.stream());
                    match at > 0 && (is(at - 1, '#') || is(at - 1, '!')) {
                        true => before.extend(group.stream()),
                        false => before = TokenStream::new(),
                    }
                }
                TokenTree::Punct(sign) if sign.as_char() == ';' => before = TokenStream::new(),
                TokenTree::Ident(word) if word == "include" && is(at + 1, '!') => {
                    match tokens.get(at + 2) {
                        Some(TokenTree::Group(group)) => {
                            self.include(&group.stream().to_string());
                        }
                        _ if self.is_in_rules => {}
                        _ => self.in_package("an `include!` that a macro makes".to_string()),
                    }
                }
                TokenTree::Ident(word) if word == "mod" => match tokens.get(at + 1) {
                    Some(TokenTree::Ident(name)) if is(at + 2, ';') => {
                        let paths = paths_in(before.clone());
                        // None is no fault: the macro can be called elsewhere ([`Leads`]), or only speaks of such a line.
                        self.module(&name.to_string(), &paths);
                    }
                    _ => {}
                },
                TokenTree::Literal(_) => {
                    let mut texts = Vec::new();
                    texts_in(token.clone().into(), &mut texts);
                    let away = texts.iter().filter(|text| text.contains(".."));
                    let away = away.map(|text| self.file.with_file_name(text).normalize());
                    self.given.extend(away.filter(|path| path.is_file()));
                }
                _ => {}
            }
        }
    }
}

/// Whether there is a `mod name;` in it.
fn has_module(tokens: TokenStream) -> bool {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let is_end =
        |token: &TokenTree| matches!(token, TokenTree::Punct(sign) if sign.as_char() == ';');
    let mut lines = tokens.windows(3);
    lines
        .any(|line| matches!(&line[0], TokenTree::Ident(word) if word == "mod") && is_end(&line[2]))
        || tokens
            .iter()
            .any(|token| matches!(token, TokenTree::Group(group) if has_module(group.stream())))
}

/// The text after each `path =`.
fn paths_in(tokens: TokenStream) -> Vec<String> {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let mut found = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) => found.extend(paths_in(group.stream())),
            TokenTree::Ident(word) if word == "path" => {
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
            ["path", "cfg_attr"]
                .iter()
                .any(|name| attribute.path().is_ident(name))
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
        if places.is_empty() || attributes.any(|one| one.path().is_ident("cfg_attr")) {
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
            Some(last) if last.ident == "include" => self.include(&call.tokens.to_string()),
            Some(last) if last.ident == "macro_rules" => {
                let outer = std::mem::replace(&mut self.is_in_rules, true);
                self.tokens(call.tokens.clone());
                self.is_in_rules = outer;
            }
            Some(last) if last.ident == "cfg_if" && self.knows_cfg_if => {
                self.tokens(call.tokens.clone());
            }
            _ => {
                *self.gives_module |= has_module(call.tokens.clone());
                self.tokens(call.tokens.clone());
            }
        }
    }

    /// What an attribute macro is given
    fn visit_meta_list(&mut self, list: &'a syn::MetaList) {
        self.tokens(list.tokens.clone());
    }

    fn visit_item(&mut self, item: &'a syn::Item) {
        if let syn::Item::Verbatim(tokens) = item {
            self.tokens(tokens.clone());
        }
        visit::visit_item(self, item);
    }
}

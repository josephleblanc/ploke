//! Questions inside of the generic code of a package, with the bounds that are in scope there.
//!
//! The parameters and `where` lines are those of real functions, methods, impls and traits, and most types are from their
//! signatures. The questions themselves are drawn from these with fixed numbers, so each run asks the same. A new trait in
//! ploke's list of `std` gives other questions, so one draw says little: each package is asked with several.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use itertools::Itertools;
use quote::ToTokens;
use syn::visit::Visit;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{AnyNodeId, ItemSpan};
use syn_parser::parser::types::{GenericParamKind, GenericParamNode};
use syn_parser::resolve::impls::known_traits;
use syn_parser::resolve::module_tree::ModuleTree;

use super::asked::{self, Around, Counts, Kind, Question};
use super::impls::{ModulePlace, check, own_types, parents, place_of, some_of, write_questions};
use super::methods::{self, Subject, with_graph};
use super::{XtaskError, copy_package, copy_place, failed};

/// The most questions about one package: in generic code, and in other code.
const MOST: (usize, usize) = (3000, 1000);

/// The most types to ask methods of.
const MOST_SUBJECTS: usize = 500;

const FORMS: [&str; 11] = [
    "{}",
    "&{}",
    "&mut {}",
    "::std::vec::Vec<{}>",
    "::std::option::Option<{}>",
    "::std::boxed::Box<{}>",
    "::std::sync::Arc<{}>",
    "[{}; 2]",
    "[{}]",
    "({}, u8)",
    "fn({}) -> {}",
];

/// Traits of `std` with an associated type.
const VALUES: [(&str, &str); 12] = [
    ("::std::iter::Iterator", "Item"),
    ("::std::iter::IntoIterator", "Item"),
    ("::std::iter::IntoIterator", "IntoIter"),
    ("::std::ops::Deref", "Target"),
    ("::std::borrow::ToOwned", "Owned"),
    ("::std::str::FromStr", "Err"),
    ("::std::future::Future", "Output"),
    ("::std::future::IntoFuture", "Output"),
    ("::std::convert::TryFrom<u8>", "Error"),
    ("::std::ops::Add<u8>", "Output"),
    ("::std::ops::Index<usize>", "Output"),
    ("::std::ops::Neg", "Output"),
];

/// Numbers that are the same in each run (xorshift).
pub(super) struct Dice(u64);

impl Dice {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub(super) fn below(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % count
    }

    pub(super) fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    pub(super) fn pick<'t, T>(&mut self, of: &'t [T]) -> &'t T {
        &of[self.below(of.len())]
    }
}

/// Code with parameters, and what stands there.
#[derive(Default)]
struct Scope {
    /// The names of the types among the parameters.
    params: Vec<String>,
    /// The traits that the bounds name.
    bounds: BTreeSet<String>,
    /// The types in the signature and the bounds.
    types: BTreeSet<String>,
}

type Scopes = BTreeMap<(ModulePlace, Around), Scope>;
type ScopeAt<'s> = (&'s (ModulePlace, Around), &'s Scope);

/// The answers for each of `seeds`.
pub fn compare(package: &str, seeds: &[u64]) -> Result<Vec<(Counts, methods::Counts)>, XtaskError> {
    let folder = std::path::absolute("target/compare-inside");
    let folder = folder.map_err(|e| failed("target/compare-inside", e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let copy = copy_place(&folder, package)?;
    if copy.is_dir() {
        std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    }
    copy_package(package, &folder)?;
    // A build script says which code there is, so it runs before ploke reads the package.
    check(&copy)?;
    let (mut scopes, own) = with_graph(&copy, false, |graph, _, tree| {
        Ok((scopes(graph, tree)?, Own::read(graph, tree)))
    })?;
    let places = scopes.keys().map(|(place, _)| place.clone()).collect();
    let compiled = compiled(package, &copy, places)?;
    scopes.retain(|(place, _), _| compiled.contains(place));

    let (generic, plain): (Vec<_>, Vec<_>) = scopes
        .iter()
        .partition(|((_, around), _)| !around.params.is_empty());
    let found = seeds.iter().map(|seed| {
        let dice = Dice::new(*seed);
        judge(package, &copy, &own, (&generic, &plain), dice)
    });
    let found = found.collect::<Result<_, _>>()?;
    std::fs::remove_dir_all(&copy).map_err(|e| failed(copy.display(), e))?;
    Ok(found)
}

/// Asks about the scopes with parameters and those without in `copy`.
fn judge(
    package: &str,
    copy: &Path,
    own: &Own,
    (generic, plain): (&[ScopeAt<'_>], &[ScopeAt<'_>]),
    mut dice: Dice,
) -> Result<(Counts, methods::Counts), XtaskError> {
    let mut questions = own.questions(generic, MOST.0, &mut dice);
    questions.extend(own.questions(plain, MOST.1, &mut dice));
    let counts = asked::compare(package, copy, &questions)?;

    let mut subjects = Vec::new();
    for ((place, around), scope) in generic {
        let mut types = own.types(scope, &mut dice);
        types.truncate(12);
        let bounds = scope.bounds.iter().take(2);
        let bounds = bounds.filter(|bound| !bound.starts_with('?'));
        types.extend(bounds.map(|bound| format!("impl {bound}")));
        subjects.extend(types.into_iter().map(|ty| Subject {
            place: place.clone(),
            around: around.clone(),
            ty,
        }));
    }
    let methods = methods::judge(package, copy, &some_of(subjects, MOST_SUBJECTS), false)?;
    Ok((counts, methods))
}

/// Those of `places` that rustc compiles: a function that is wrong gives an error there.
pub(super) fn compiled(
    package: &str,
    copy: &Path,
    places: BTreeSet<ModulePlace>,
) -> Result<BTreeSet<ModulePlace>, XtaskError> {
    let places = places.into_iter().collect_vec();
    let sources = super::impls::sources(&places)?;
    let all = (0..places.len()).collect_vec();
    let lines = write_questions(&sources, &places, &all, "", |at| {
        format!("fn ploke_control{at}() {{ let _: () = 1u8; }}")
    })?;
    let mut found = BTreeSet::new();
    for error in check(copy)? {
        let at = error.places.iter().find_map(|place| lines.get(place));
        let at = at.ok_or_else(|| failed(package, &error.text))?;
        found.insert(places[*at].clone());
    }
    for (file, text) in sources {
        std::fs::write(&file, text).map_err(|e| failed(file.display(), e))?;
    }
    Ok(found)
}

/// `Self` in `text` with what it stands for: a type, and the trait in which `Self::Out` is looked for.
fn without_self(text: &str, own: &str, of_trait: Option<&str>) -> String {
    let is_word = |char: char| char.is_alphanumeric() || char == '_';
    let mut all = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("Self") {
        let (before, after) = (&rest[..at], &rest[at + 4..]);
        all += before;
        rest = after;
        if before.ends_with(is_word) || after.starts_with(is_word) {
            all += "Self";
            continue;
        }
        let is_path = after.trim_start().starts_with("::");
        let is_name = own.chars().all(is_word);
        all += &match (is_path, of_trait) {
            (true, Some(of_trait)) if !is_name => format!("<{own} as {of_trait}>"),
            (true, None) if !is_name => format!("<{own}>"),
            // `&(dyn Shape + Send)`
            _ if own.starts_with("dyn") && own.contains('+') => format!("({own})"),
            _ => own.to_string(),
        };
    }
    all + rest
}

/// The types and traits in a piece of code.
#[derive(Default)]
struct Found {
    types: BTreeSet<String>,
    bounds: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for Found {
    fn visit_type(&mut self, ty: &'ast syn::Type) {
        self.types.insert(ty.to_token_stream().to_string());
        syn::visit::visit_type(self, ty);
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn::TraitBound) {
        if matches!(bound.modifier, syn::TraitBoundModifier::None) {
            self.bounds.insert(bound.path.to_token_stream().to_string());
        }
        syn::visit::visit_trait_bound(self, bound);
    }

    fn visit_block(&mut self, _: &'ast syn::Block) {}
}

/// What stands around some code: the generics from the outside in, and what `Self` is.
#[derive(Clone, Default)]
struct Outer {
    generics: Vec<syn::Generics>,
    own: Option<(String, Option<String>)>,
    /// `PlokeSelf: ?Sized + Shape`, for the code of a trait.
    more: Option<String>,
}

impl Outer {
    fn with(&self, generics: &syn::Generics) -> Self {
        let mut outer = self.clone();
        outer.generics.push(generics.clone());
        outer
    }

    fn text(&self, text: &str) -> String {
        match &self.own {
            Some((own, of_trait)) => without_self(text, own, of_trait.as_deref()),
            None => text.to_string(),
        }
    }

    /// Adds the scope with the types that stand there.
    fn add(&self, place: &ModulePlace, mut found: Found, scopes: &mut Scopes) {
        let (mut lifetimes, mut params, mut args) = (Vec::new(), Vec::new(), Vec::new());
        let mut names = Vec::new();
        let mut predicates = Vec::new();
        if let Some(more) = &self.more {
            params.push(more.clone());
            names.push("PlokeSelf".to_string());
            args.push("core::marker::PhantomData<PlokeSelf>".to_string());
        }
        for generics in &self.generics {
            found.visit_generics(generics);
            for param in &generics.params {
                match param {
                    syn::GenericParam::Lifetime(param) => {
                        let name = &param.lifetime;
                        args.push(format!("core::marker::PhantomData<&{name} ()>"));
                        lifetimes.push(param.to_token_stream().to_string());
                    }
                    syn::GenericParam::Type(param) => {
                        let mut param = param.clone();
                        (param.attrs, param.default, param.eq_token) = (Vec::new(), None, None);
                        names.push(param.ident.to_string());
                        args.push(format!("core::marker::PhantomData<{}>", param.ident));
                        params.push(self.text(&param.to_token_stream().to_string()));
                    }
                    syn::GenericParam::Const(param) => {
                        let mut param = param.clone();
                        (param.attrs, param.default, param.eq_token) = (Vec::new(), None, None);
                        if param.ty.to_token_stream().to_string() == "usize" {
                            args.push(format!("[(); {}]", param.ident));
                        }
                        params.push(param.to_token_stream().to_string());
                    }
                }
            }
            let own = generics.where_clause.iter();
            let own = own.flat_map(|clause| &clause.predicates);
            predicates.extend(own.map(|own| self.text(&own.to_token_stream().to_string())));
        }
        lifetimes.append(&mut params);
        let around = match lifetimes.is_empty() {
            true => Around {
                args: "()".to_string(),
                ..Around::default()
            },
            false => Around {
                params: format!("<{}>", lifetimes.join(", ")),
                args: format!("({},)", args.join(", ")),
                predicates: match predicates.is_empty() {
                    true => String::new(),
                    false => format!("where {}", predicates.join(", ")),
                },
            },
        };
        let scope = scopes.entry((place.clone(), around)).or_default();
        scope.params = names;
        // Neither of these can be written in another place.
        let is_plain = |text: &String| {
            let mut words = text.split(|char: char| !char.is_alphanumeric() && char != '_');
            !words.any(|word| word == "impl" || word == "_") && !text.contains('!')
        };
        let own = |texts: BTreeSet<String>| {
            let texts = texts.into_iter().map(|text| self.text(&text));
            texts.filter(is_plain).collect_vec()
        };
        scope.types.extend(own(found.types));
        scope.bounds.extend(own(found.bounds));
    }
}

/// The scopes of all functions, methods, impls and traits that are written in the library.
fn scopes(graph: &ParsedCodeGraph, tree: &ModuleTree) -> Result<Scopes, XtaskError> {
    let parents = parents(tree);
    let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut text_of = |id: AnyNodeId, span: ItemSpan| -> Result<_, XtaskError> {
        let module = parents.get(&id).map(|id| &tree.modules()[id]);
        let place = module.and_then(|module| place_of(tree, &parents, module));
        let (Some(place), ItemSpan::Written { place: bytes, .. }) = (place, span) else {
            return Ok(None);
        };
        if !texts.contains_key(&place.0) {
            let text = std::fs::read_to_string(&place.0);
            let text = text.map_err(|e| failed(place.0.display(), e))?;
            texts.insert(place.0.clone(), text);
        }
        let text = texts[&place.0][bytes.range()].to_string();
        Ok(Some((place, text)))
    };
    let mut scopes = Scopes::new();
    let is_test = |cfgs: &[String]| cfgs.iter().any(|cfg| cfg == "test");
    for node in graph.functions().iter().filter(|n| !is_test(&n.cfgs)) {
        let Some((place, text)) = text_of(node.id.into(), node.span)? else {
            continue;
        };
        if let Ok(item) = syn::parse_str::<syn::ItemFn>(&text) {
            let mut found = Found::default();
            found.visit_signature(&item.sig);
            let outer = Outer::default().with(&item.sig.generics);
            outer.add(&place, found, &mut scopes);
        }
    }
    for node in graph.impls().iter().filter(|n| !is_test(&n.cfgs)) {
        let Some((place, text)) = text_of(node.id.into(), node.span)? else {
            continue;
        };
        let Ok(item) = syn::parse_str::<syn::ItemImpl>(&text) else {
            continue;
        };
        let of_trait = item.trait_.as_ref();
        let of_trait = of_trait.map(|(_, path, _)| path.to_token_stream().to_string());
        let own = item.self_ty.to_token_stream().to_string();
        let mut found = Found::default();
        found.visit_type(&item.self_ty);
        found.bounds.extend(of_trait.clone());
        let outer = Outer {
            own: Some((own, of_trait)),
            ..Outer::default()
        };
        let outer = outer.with(&item.generics);
        for item in &item.items {
            match item {
                syn::ImplItem::Fn(item) if item.sig.generics.params.is_empty() => {
                    found.visit_signature(&item.sig);
                }
                syn::ImplItem::Fn(item) => {
                    let mut found = Found::default();
                    found.visit_signature(&item.sig);
                    let outer = outer.with(&item.sig.generics);
                    outer.add(&place, found, &mut scopes);
                }
                syn::ImplItem::Type(item) if item.generics.params.is_empty() => {
                    found.visit_type(&item.ty);
                }
                _ => {}
            }
        }
        outer.add(&place, found, &mut scopes);
    }
    for node in graph.traits().iter().filter(|n| !is_test(&n.cfgs)) {
        let Some((place, text)) = text_of(node.id.into(), node.span)? else {
            continue;
        };
        let Ok(item) = syn::parse_str::<syn::ItemTrait>(&text) else {
            continue;
        };
        let (_, args, _) = item.generics.split_for_impl();
        let of_trait = format!("{}{}", item.ident, args.to_token_stream());
        let outer = Outer {
            own: Some(("PlokeSelf".to_string(), None)),
            more: Some(format!("PlokeSelf: ?Sized + {of_trait}")),
            ..Outer::default()
        };
        let outer = outer.with(&item.generics);
        let mut found = Found::default();
        found.bounds.insert(of_trait);
        for item in &item.items {
            match item {
                syn::TraitItem::Fn(item) if item.sig.generics.params.is_empty() => {
                    found.visit_signature(&item.sig);
                }
                syn::TraitItem::Fn(item) => {
                    let mut found = Found::default();
                    found.visit_signature(&item.sig);
                    let outer = outer.with(&item.sig.generics);
                    outer.add(&place, found, &mut scopes);
                }
                syn::TraitItem::Type(item) if item.generics.params.is_empty() => {
                    found.types.insert(format!("Self :: {}", item.ident));
                }
                _ => {}
            }
        }
        outer.add(&place, found, &mut scopes);
    }
    // Types without parameters, from their own modules
    let around = Around {
        args: "()".to_string(),
        ..Around::default()
    };
    for (place, fillings) in own_types(graph, tree, &parents) {
        let scope = scopes.entry((place, around.clone())).or_default();
        scope.types.extend(fillings.into_iter().take(3));
    }
    Ok(scopes)
}

/// A trait of the package, with the parameters that it wants and the names of its associated types.
struct OwnTrait {
    path: String,
    params: Vec<GenericParamNode>,
    assoc: Vec<String>,
}

/// What the package declares.
struct Own {
    traits: Vec<OwnTrait>,
    /// `crate::a::Gen<{}>`
    types: Vec<String>,
}

fn args(params: &[GenericParamNode], mut ty: impl FnMut() -> String) -> String {
    let args = params.iter().map(|param| match &param.kind {
        GenericParamKind::Type { .. } => ty(),
        GenericParamKind::Lifetime { .. } => "'static".to_string(),
        GenericParamKind::Const { .. } => "1".to_string(),
    });
    match params {
        [] => String::new(),
        _ => format!("<{}>", args.collect_vec().join(", ")),
    }
}

impl Own {
    fn read(graph: &ParsedCodeGraph, tree: &ModuleTree) -> Self {
        let parents = parents(tree);
        let traits = graph.traits().iter().filter_map(|node| {
            let module = &tree.modules()[parents.get(&node.id.into())?];
            let assoc = node.assoc_types.iter();
            let assoc = assoc.filter(|own| own.generic_params.is_empty());
            Some(OwnTrait {
                path: format!("{}::{}", module.path.join("::"), node.name),
                params: node.generic_params.clone(),
                assoc: assoc.map(|own| own.name.clone()).collect(),
            })
        });
        let types = graph.defined_types().iter().filter_map(|node| {
            use syn_parser::parser::nodes::{GraphNode, TypeDefNode};
            let params = match node {
                TypeDefNode::Struct(node) => &node.generic_params,
                TypeDefNode::Enum(node) => &node.generic_params,
                TypeDefNode::Union(_) | TypeDefNode::TypeAlias(_) => return None,
            };
            let mut has_types = params.iter();
            if !has_types.any(|param| matches!(param.kind, GenericParamKind::Type { .. })) {
                return None;
            }
            let module = &tree.modules()[parents.get(&node.any_id())?];
            let args = args(params, || "{}".to_string());
            Some(format!("{}::{}{args}", module.path.join("::"), node.name()))
        });
        Self {
            traits: traits.collect(),
            types: types.collect(),
        }
    }

    /// Types for questions in this scope.
    fn types(&self, scope: &Scope, dice: &mut Dice) -> Vec<String> {
        let mut types = Vec::new();
        for param in &scope.params {
            types.push(param.clone());
            for _ in 0..3 {
                types.push(dice.pick(&FORMS).replace("{}", param));
            }
            if !self.types.is_empty() {
                types.push(dice.pick(&self.types).replace("{}", param));
            }
        }
        let written = scope.types.iter().filter(|ty| !scope.params.contains(ty));
        for ty in written {
            types.push(ty.clone());
            if dice.one_in(3) {
                // `&(dyn Shape + Send)`
                let has_plus =
                    ty.contains('+') && (ty.starts_with("dyn") || ty.starts_with("impl"));
                let inner = if has_plus {
                    format!("({ty})")
                } else {
                    ty.clone()
                };
                types.push(dice.pick(&FORMS).replace("{}", &inner));
            }
        }
        // In another order, so that the first few are not those with the same name.
        for at in (1..types.len()).rev() {
            types.swap(at, dice.below(at + 1));
        }
        types
    }

    /// A trait to ask for, with parameters that stand in the scope.
    fn of_trait(&self, scope: &Scope, types: &[String], dice: &mut Dice) -> String {
        let std = known_traits();
        let bounds = scope.bounds.iter().collect_vec();
        match dice.below(10) {
            0..4 if !bounds.is_empty() => dice.pick(&bounds).to_string(),
            4..7 if !self.traits.is_empty() => {
                let of = dice.pick(&self.traits);
                let args = args(&of.params, || match dice.one_in(3) {
                    true => "u8".to_string(),
                    false => dice.pick(types).clone(),
                });
                format!("{}{args}", of.path)
            }
            _ => {
                let (path, count) = dice.pick(&std);
                if path.starts_with("ops::Fn") {
                    return format!("::std::{path}<({},)>", dice.pick(types));
                }
                let args = (0..*count).map(|_| dice.pick(types).clone());
                match count {
                    0 => format!("::std::{path}"),
                    _ => format!("::std::{path}<{}>", args.collect_vec().join(", ")),
                }
            }
        }
    }

    /// A trait and the name of its associated type.
    fn value(&self, types: &[String], dice: &mut Dice) -> (String, String) {
        let own = self.traits.iter().filter(|of| !of.assoc.is_empty());
        let own = own.collect_vec();
        if own.is_empty() || dice.one_in(2) {
            let (of_trait, name) = dice.pick(&VALUES);
            return (of_trait.to_string(), name.to_string());
        }
        let of = *dice.pick(&own);
        let args = args(&of.params, || dice.pick(types).clone());
        (format!("{}{args}", of.path), dice.pick(&of.assoc).clone())
    }

    fn questions(&self, scopes: &[ScopeAt<'_>], most: usize, dice: &mut Dice) -> Vec<Question> {
        let mut questions = BTreeSet::new();
        // About three times as many as needed, as many are refused or the same.
        let each = (3 * most).div_ceil(scopes.len().max(1)).clamp(6, 400);
        for ((place, around), scope) in scopes {
            let types = self.types(scope, dice);
            if types.is_empty() {
                continue;
            }
            for _ in 0..each {
                let mut ty = dice.pick(&types).clone();
                let (of_trait, kind) = match dice.one_in(3) {
                    false => (self.of_trait(scope, &types, dice), Kind::Has),
                    true => {
                        let (of_trait, name) = self.value(&types, dice);
                        // Through two steps
                        if dice.one_in(3) {
                            let (first, name) = self.value(&types, dice);
                            ty = format!("<{ty} as {first}>::{name}");
                        }
                        (of_trait, Kind::Value(name))
                    }
                };
                questions.insert(Question {
                    place: place.clone(),
                    around: around.clone(),
                    ty,
                    of_trait,
                    kind,
                });
            }
        }
        some_of(questions.into_iter().collect(), most)
    }
}

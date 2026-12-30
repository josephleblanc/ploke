//! What `x.name()` means: the method lookup of rustc (`rustc_hir_typeck::method::probe`).
//!
//! The type of `x` gives a list of steps: `T`, then `*T`, and so on. At each step rustc tries a value, then `&`, then
//! `&mut`, and looks for a method whose `self` has just that type: first among those of the type itself and those that
//! a bound promises, then among the traits in scope. The first place with a method decides.
//!
//! What ploke cannot read, such as the methods of a trait of another package, can stand in an earlier place than what is
//! found. Then the answer is [`Lookup::Unknown`], with what was found and why it is not sure.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use super::{
    By, Choice, ImplKey, Impls,
    lower::{Asks, Place, internal, own_args},
    solve::{Eval, Solver},
    ty::{
        self, Arg, AssocOf, Doubt, Goal, Leaf, OpaqueId, ParamKey, StdId, TraitKey, TraitRef, Ty,
        TypeKey,
    },
};
use crate::{
    error::SynParserError,
    parser::{
        graph::GraphNode,
        nodes::{
            AnyNodeId, AsAnyNodeId, FunctionNodeId, ImplNode, ImplNodeId, MethodNode, MethodNodeId,
            ModuleNodeId, OrdinaryTypeUseId, PrimaryNodeId, TraitNodeId, TypeDefNode,
        },
        types::GenericParamNode,
    },
};

/// How often `x` can be taken apart by `*`. rustc stops at 128.
const MAX_STEPS: usize = 32;

/// The item that has the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeOwner {
    Function(FunctionNodeId),
    Method(MethodNodeId),
    /// A const, static or anything else without parameters.
    Item(PrimaryNodeId),
}

/// Where code stands: what its names mean, which bounds count and which traits are in scope.
#[derive(Clone)]
pub struct CodeSite<'a> {
    place: Place<'a>,
    module: ModuleNodeId,
    known: Vec<Goal>,
    traits: Vec<TraitKey>,
    /// Names in scope from other packages. Each may be a trait, and nobody knows the methods of these.
    unread: Vec<Doubt>,
}

/// What happens to `x` before the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Adjust {
    Deref,
    Reference {
        is_mutable: bool,
    },
    /// `[T; 3]` taken as `[T]`.
    Slice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declared {
    /// For a trait, the method in the trait.
    Here(MethodNodeId),
    /// A method of a trait of `std`, such as `clone::Clone::clone`.
    Outside(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub declared: Declared,
    /// The one that runs: that of the impl, or the default in the trait. `None` if only a bound is known, as for
    /// `T: Shape` and `dyn Shape`.
    pub runs: Option<MethodNodeId>,
    pub by: Vec<Adjust>,
    /// What the call gives. Parts that only the arguments of the call decide are open.
    pub output: Ty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    One(Method),
    /// One of these, and nothing else can be meant.
    OneOf {
        methods: Vec<Method>,
        because: Vec<Doubt>,
    },
    /// What was found, first what rustc would take if none of the doubts holds. Another method can be meant.
    Unknown {
        methods: Vec<Method>,
        because: Vec<Doubt>,
    },
    /// No method of this package: if the code compiles, it is one of `std` or of another package.
    Outside,
    /// Everything is known and nothing fits. The compiler would refuse this.
    None,
}

/// The type of `x.field`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldLookup {
    One { ty: Ty, by: Vec<Adjust> },
    Unknown(Vec<Doubt>),
    None,
}

/// `T`, `*T` and so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Steps {
    pub types: Vec<Ty>,
    /// Why the list may go on.
    pub end: Vec<Doubt>,
}

/// The methods of a package by their names.
#[derive(Default)]
pub(super) struct Methods<'a> {
    /// Those of impls without a trait.
    inherent: HashMap<&'a str, Vec<(ImplNodeId, &'a MethodNode)>>,
    /// Those that traits declare.
    of_traits: HashMap<&'a str, Vec<(TraitNodeId, &'a MethodNode)>>,
    owners: HashMap<MethodNodeId, Home>,
    /// Those of impls of traits that are not in the package. `std_items.rs` has most methods of `std`, and these not.
    foreign: HashMap<&'a str, Vec<(ImplNodeId, &'a MethodNode, TraitKey)>>,
    /// What a method takes as `self` and gives, as it is written.
    signatures: RwLock<HashMap<MethodNodeId, Arc<(Option<Ty>, Ty)>>>,
    nodes: HashMap<MethodNodeId, &'a MethodNode>,
}

#[derive(Clone, Copy)]
enum Home {
    Impl(ImplNodeId),
    Trait(TraitNodeId),
}

impl<'a> Methods<'a> {
    pub(super) fn add_impl(&mut self, node: &'a ImplNode) {
        for method in &node.methods {
            self.owners.insert(method.id, Home::Impl(node.id));
            self.nodes.insert(method.id, method);
            if node.trait_type.is_none() {
                let same = self.inherent.entry(&method.name).or_default();
                same.push((node.id, method));
            }
        }
    }

    pub(super) fn add_trait(&mut self, id: TraitNodeId, methods: &'a [MethodNode]) {
        for method in methods {
            self.owners.insert(method.id, Home::Trait(id));
            self.nodes.insert(method.id, method);
            let same = self.of_traits.entry(&method.name).or_default();
            same.push((id, method));
        }
    }

    /// An impl of a trait that has no node, or no such method in `std_items.rs`.
    pub(super) fn add_foreign(
        &mut self,
        id: ImplNodeId,
        method: &'a MethodNode,
        of_trait: TraitKey,
    ) {
        let same = self.foreign.entry(&method.name).or_default();
        same.push((id, method, of_trait));
    }

    fn has(&self, name: &str) -> bool {
        self.inherent.contains_key(name) || self.of_traits.contains_key(name)
    }
}

type Found<T> = Result<T, SynParserError>;

/// A method that can be meant.
#[derive(Clone)]
enum Candidate<'a> {
    Inherent(ImplNodeId, &'a MethodNode),
    /// `T: Shape`, `dyn Shape`: the trait as the bound asks it, of this type.
    Bound(Ty, TraitRef, TraitMethod<'a>),
    /// A trait in scope, with unknowns for its parameters, or one that is named.
    Trait(TraitRef, TraitMethod<'a>),
    /// A method in an impl of a trait of another package.
    Foreign(ImplNodeId, &'a MethodNode, TraitKey),
}

#[derive(Clone, Copy)]
enum TraitMethod<'a> {
    Own(TraitNodeId, &'a MethodNode),
    Std(StdId, usize),
}

impl Candidate<'_> {
    /// Whether it comes before the traits in scope.
    fn is_first(&self) -> bool {
        !matches!(self, Candidate::Trait(..) | Candidate::Foreign(..))
    }
}

/// A name that is looked for, and what was found that is not sure.
struct Search<'q> {
    name: &'q str,
    args: &'q [Arg],
    /// `Lamp::name` in place of `lamp.name()`
    is_path: bool,
    /// `<Lamp as Shape>::name`
    has_trait: bool,
    /// Whether an impl of the package for a trait of another one has such a method, and the trait may be in scope under
    /// another name.
    can_be_foreign: bool,
    /// A macro call that can make a method.
    unread: Option<Doubt>,
    has_std_types: bool,
    maybe: Vec<Method>,
    because: Vec<Doubt>,
}

impl<'q> Search<'q> {
    fn new(name: &'q str, args: &'q [Arg], is_path: bool) -> Self {
        Self {
            name,
            args,
            is_path,
            has_trait: false,
            can_be_foreign: false,
            unread: None,
            has_std_types: false,
            maybe: Vec::new(),
            because: Vec::new(),
        }
    }

    fn has_all_foreign(&mut self, candidates: &[Candidate<'_>], impls: &Impls<'_>) {
        let known = candidates
            .iter()
            .filter(|of| matches!(of, Candidate::Foreign(..)));
        let all = impls.methods.foreign.get(self.name).map_or(0, Vec::len);
        self.can_be_foreign = known.count() < all;
    }

    fn add(&mut self, doubt: Doubt) {
        if !self.because.contains(&doubt) {
            self.because.push(doubt);
        }
    }
}

impl Method {
    fn is_outside(&self) -> bool {
        matches!(self.declared, Declared::Outside(_)) && self.runs.is_none()
    }
}

/// Whether the package can have an impl without a trait whose methods take this as `self`.
fn can_be_ours(own: &Ty) -> bool {
    match own {
        Ty::Item(TypeKey::Own(_), _) | Ty::Object(_) | Ty::Open(_) => true,
        // `self: Rc<Self>`
        Ty::Item(TypeKey::Std(_), args) => {
            matches!(args.first(), Some(Arg::Type(inner)) if can_be_ours(inner))
        }
        Ty::Reference(_, inner) => can_be_ours(inner),
        _ => false,
    }
}

/// A candidate that fits at some place.
struct Fit {
    method: Method,
    doubts: Vec<Doubt>,
}

impl<'a> Impls<'a> {
    /// The place of the code of `owner`.
    pub fn site(&self, owner: CodeOwner) -> Found<CodeSite<'a>> {
        let (place, item) = match owner {
            CodeOwner::Function(id) => {
                let node = self.functions.get(&id).copied();
                let node = node.ok_or_else(|| internal(format!("{id} is not in the graph")))?;
                let place = Place::of(&node.generic_params, &node.where_predicates);
                (place, AnyNodeId::from(id))
            }
            CodeOwner::Method(id) => {
                let node = self.method_node(id)?;
                let home = self.methods.owners[&id];
                let item = match home {
                    Home::Impl(id) => id.into(),
                    Home::Trait(id) => id.into(),
                };
                (self.in_method(home, node)?, item)
            }
            CodeOwner::Item(id) => (Place::of(&[], &[]), id.as_any()),
        };
        let (module, scope) = self.scopes.of(item)?;
        let mut known = self.links.asked_in(&place)?;
        if let (Some(own @ Ty::Param(_)), Some(of_trait)) = (&place.self_type, &place.of_trait) {
            known.push(own.clone().has(of_trait.clone()));
        }
        let mut site = CodeSite {
            place,
            module,
            known: self.with_supertraits(known)?,
            traits: self.links.known.prelude_traits().collect(),
            unread: Vec::new(),
        };
        let own = scope.own.iter().map(|id| TraitKey::Own(*id));
        self.add_to_site(
            &mut site,
            own,
            scope.outside.iter().map(|(_, path)| path),
            scope.globs.iter().map(|(_, path)| path),
        );
        Ok(site)
    }

    /// `site` inside of a block with `use` lines: the traits of the package that they bring, and the paths that lead to
    /// other packages.
    pub fn site_with(
        &self,
        site: &CodeSite<'a>,
        traits: &[TraitNodeId],
        outside: &[Vec<String>],
    ) -> CodeSite<'a> {
        let mut site = site.clone();
        let own = traits.iter().map(|id| TraitKey::Own(*id));
        self.add_to_site(&mut site, own, outside.iter(), [].iter());
        site
    }

    fn add_to_site<'p>(
        &self,
        site: &mut CodeSite<'a>,
        own: impl Iterator<Item = TraitKey>,
        outside: impl Iterator<Item = &'p Vec<String>>,
        globs: impl Iterator<Item = &'p Vec<String>>,
    ) {
        let known = self.links.known;
        site.traits.extend(own);
        for path in outside {
            if let Some(id) = known.trait_at(path) {
                site.traits.push(TraitKey::Std(id));
            } else if known.type_at(path).is_none()
                && !known.is_no_trait(path)
                && !self.links.types_outside.contains(path)
            {
                site.unread.push(Doubt::Names(path.clone()));
            }
        }
        for path in globs {
            match known.traits_in(path) {
                Some(traits) => site.traits.extend(traits),
                None => site.unread.push(Doubt::Names(path.clone())),
            }
        }
        let mut seen = std::collections::HashSet::new();
        site.traits.retain(|key| seen.insert(key.clone()));
    }

    /// The type written as `id` in the signature or the header around the code.
    pub fn type_at(&self, site: &CodeSite<'a>, id: OrdinaryTypeUseId) -> Found<Ty> {
        self.links.lower(id, &site.place)
    }

    /// `Self`.
    pub fn self_type<'s>(&self, site: &'s CodeSite<'a>) -> Option<&'s Ty> {
        site.place.self_type.as_ref()
    }

    fn path_of(&self, key: &TraitKey) -> String {
        match key {
            TraitKey::Outside { path, .. } => path.join("::"),
            TraitKey::Std(id) => self.links.known.trait_of(*id).path.clone(),
            TraitKey::Own(id) => id.to_string(),
        }
    }

    fn method_node(&self, id: MethodNodeId) -> Found<&'a MethodNode> {
        let node = self.methods.nodes.get(&id).copied();
        node.ok_or_else(|| internal(format!("{id} is not in the graph")))
    }

    fn in_method(&self, home: Home, node: &'a MethodNode) -> Found<Place<'a>> {
        let mut place = match home {
            Home::Impl(id) => self.links.in_impl(self.links.impl_nodes[&id])?,
            Home::Trait(id) => self.links.in_trait(id)?,
        };
        let asks = Asks {
            params: &node.generic_params,
            predicates: &node.where_predicates,
        };
        place.asks.insert(0, asks);
        Ok(place)
    }

    /// `ty`, `*ty` and so on. The last one can be a slice instead of an array, which no `*` makes.
    pub fn steps(&self, site: &CodeSite<'a>, ty: &Ty) -> Found<Steps> {
        let mut solver = Solver::new(self, &site.known);
        self.steps_in(&mut solver, ty)
    }

    fn steps_in(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Steps> {
        let mut types: Vec<Ty> = Vec::new();
        let mut end = Vec::new();
        let mut next = Some(ty.clone());
        while let Some(ty) = next.take() {
            let ty = solver.normal(&ty)?;
            if types.contains(&ty) {
                break;
            }
            if types.len() == MAX_STEPS {
                end = vec![Doubt::TooDeep];
                break;
            }
            next = match &ty {
                Ty::Reference(_, inner) => Some((**inner).clone()),
                Ty::Open(id) => {
                    end = vec![Doubt::Type(*id)];
                    None
                }
                _ => {
                    let deref = self.links.known.trait_named("ops::Deref");
                    let of = AssocOf {
                        subject: ty.clone(),
                        of_trait: TraitRef::plain(TraitKey::Std(deref)),
                        name: "Target".to_string(),
                    };
                    match solver.value_of(&of)? {
                        super::solve::AssocValue::Known(ty) => Some(ty),
                        super::solve::AssocValue::Fixed => Some(Ty::Assoc(Box::new(of))),
                        super::solve::AssocValue::None => None,
                        super::solve::AssocValue::Unknown(doubts) => {
                            end = doubts;
                            None
                        }
                    }
                }
            };
            types.push(ty);
        }
        if let Some(Ty::Array(inner, _)) = types.last() {
            types.push(Ty::Slice(inner.clone()));
        }
        Ok(Steps { types, end })
    }

    /// What `x.name(..)` means for an `x` of type `ty`. `args` are those of `x.name::<..>(..)`, if they are written.
    pub fn method(&self, site: &CodeSite<'a>, ty: &Ty, name: &str, args: &[Arg]) -> Found<Lookup> {
        let mut search = Search::new(name, args, false);
        if let Some(found) = self.by_name(site, &mut search) {
            return Ok(found);
        }
        let mut solver = Solver::new(self, &site.known);
        let steps = self.steps_in(&mut solver, ty)?;
        let candidates = self.candidates(site, &mut solver, &steps.types, name)?;
        search.has_all_foreign(&candidates, self);
        for (at, step) in steps.types.iter().enumerate() {
            let mut by: Vec<Adjust> = vec![Adjust::Deref; at];
            if at > 0
                && matches!(step, Ty::Slice(_))
                && matches!(steps.types[at - 1], Ty::Array(..))
            {
                by[at - 1] = Adjust::Slice;
            }
            for reference in [None, Some(false), Some(true)] {
                let mut by = by.clone();
                let own = match reference {
                    None => step.clone(),
                    Some(is_mutable) => {
                        by.push(Adjust::Reference { is_mutable });
                        Ty::Reference(is_mutable, Box::new(step.clone()))
                    }
                };
                let place = (&own, &by[..]);
                if let Some(found) =
                    self.at_place(site, &mut solver, &candidates, place, &mut search)?
                {
                    return Ok(found);
                }
            }
        }
        Ok(self.at_end(search, steps.end))
    }

    /// What the function `Lamp::name` or, with `of_trait`, `<Lamp as Shape>::name` is. Variants and consts are not looked
    /// for here.
    pub fn item(
        &self,
        site: &CodeSite<'a>,
        ty: &Ty,
        of_trait: Option<&TraitRef>,
        name: &str,
        args: &[Arg],
    ) -> Found<Lookup> {
        let mut search = Search::new(name, args, true);
        if let Some(found) = self.by_name(site, &mut search) {
            return Ok(found);
        }
        let mut solver = Solver::new(self, &site.known);
        let ty = solver.normal(ty)?;
        let mut site = site.clone();
        let candidates = match of_trait {
            None => self.candidates(&site, &mut solver, std::slice::from_ref(&ty), name)?,
            Some(of_trait) => {
                site.unread.clear();
                search.has_trait = true;
                match self.trait_method(&of_trait.key, name) {
                    Some(method) => vec![Candidate::Trait(of_trait.clone(), method)],
                    None => self.foreign_methods(name, |key| *key == of_trait.key),
                }
            }
        };
        search.has_all_foreign(&candidates, self);
        match self.at_place(&site, &mut solver, &candidates, (&ty, &[]), &mut search)? {
            Some(found) => Ok(found),
            None => Ok(self.at_end(search, Vec::new())),
        }
    }

    /// The answer if the name alone gives it.
    fn by_name(&self, site: &CodeSite<'a>, search: &mut Search<'_>) -> Option<Lookup> {
        let name = search.name;
        let unknown = |doubt: Doubt| Lookup::Unknown {
            methods: Vec::new(),
            because: vec![doubt],
        };
        if self.local_methods.contains(name) {
            return Some(unknown(Doubt::Local(name.to_string())));
        }
        search.unread = self.unread.calls.first().map(|call| Doubt::Macro(*call));
        search.can_be_foreign = self.methods.foreign.contains_key(name);
        if self.methods.has(name) || search.can_be_foreign {
            return None;
        }
        // The impl of a trait of `std` can be ours: `lamp.clone()`.
        let known = self.links.known;
        let has_it =
            |key: &TraitKey| matches!(key, TraitKey::Std(id) if known.method(*id, name).is_some());
        let of_bounds = |goal: &Goal| matches!(goal, Goal::Has(_, of) if has_it(&of.key));
        if site.traits.iter().any(has_it) || site.known.iter().any(of_bounds) {
            return None;
        }
        Some(search.unread.clone().map_or(Lookup::Outside, unknown))
    }

    /// The methods that fit where `x`, with what stands in front of it, has the type `own`. For a path, `own` is the type
    /// of the impl.
    fn at_place(
        &self,
        site: &CodeSite<'a>,
        solver: &mut Solver<'_, 'a>,
        candidates: &[Candidate<'a>],
        (own, by): (&Ty, &[Adjust]),
        search: &mut Search<'_>,
    ) -> Found<Option<Lookup>> {
        let known = self.links.known;
        // A method of `std` that the table does not have can be in this place.
        let of_std = match search.is_path {
            true => known.with_own_functions(own),
            false => known.with_own_self(own, search.name),
        };
        search.has_std_types |= of_std.is_some();
        for is_first in [true, false] {
            let mut sure: Vec<Method> = Vec::new();
            let mut has_maybe = false;
            for candidate in candidates.iter().filter(|of| of.is_first() == is_first) {
                let fit = self.fits(solver, candidate, own, by, search)?;
                let Some(Fit { method, doubts }) = fit else {
                    continue;
                };
                if doubts.is_empty() {
                    if !sure.contains(&method) {
                        sure.push(method);
                    }
                    continue;
                }
                has_maybe = true;
                doubts.into_iter().for_each(|doubt| search.add(doubt));
                if !search.maybe.contains(&method) {
                    search.maybe.push(method);
                }
            }
            if !is_first {
                for doubt in &site.unread {
                    if !self.settles(solver, candidates, doubt, own, by, search)? {
                        search.add(doubt.clone());
                    }
                }
            }
            if sure.is_empty() {
                // An impl from a macro call, or one of `std`, comes before the traits.
                if is_first && !search.has_trait {
                    if let Some(path) = of_std {
                        search.add(Doubt::Partial(path.to_string()));
                    }
                    if can_be_ours(own) {
                        search
                            .unread
                            .clone()
                            .into_iter()
                            .for_each(|doubt| search.add(doubt));
                    }
                } else {
                    search
                        .unread
                        .clone()
                        .into_iter()
                        .for_each(|doubt| search.add(doubt));
                }
                continue;
            }
            let is_one = sure.len() == 1 && !has_maybe && search.maybe.is_empty();
            if search.because.is_empty() && is_one {
                let method = sure.remove(0);
                return Ok(Some(match method.is_outside() {
                    true => Lookup::Outside,
                    false => Lookup::One(method),
                }));
            }
            // Whichever it is, it is not ours.
            let is_guess = |doubt: &Doubt| {
                matches!(
                    doubt,
                    Doubt::Names(_) | Doubt::Partial(_) | Doubt::ForeignTrait(_)
                )
            };
            let mut found = sure.iter().chain(&search.maybe);
            if !search.can_be_foreign
                && found.all(Method::is_outside)
                && search.because.iter().all(is_guess)
            {
                return Ok(Some(Lookup::Outside));
            }
            let are_listed = !search.because.iter().any(|doubt| {
                matches!(doubt, Doubt::Names(_) | Doubt::Partial(_) | Doubt::Macro(_))
            });
            sure.append(&mut search.maybe);
            let because = std::mem::take(&mut search.because);
            return Ok(Some(match are_listed {
                true => Lookup::OneOf {
                    methods: sure,
                    because,
                },
                false => Lookup::Unknown {
                    methods: sure,
                    because,
                },
            }));
        }
        Ok(None)
    }

    /// Whether our impls say enough of the trait that `doubt` names: it cannot have a method at this place, or it is one
    /// of ours.
    fn settles(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidates: &[Candidate<'a>],
        doubt: &Doubt,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_>,
    ) -> Found<bool> {
        let Doubt::Names(path) = doubt else {
            return Ok(false);
        };
        let mut can_take = None;
        for candidate in candidates {
            let Candidate::Foreign(id, node, TraitKey::Outside { path: of_trait, .. }) = candidate
            else {
                continue;
            };
            if of_trait != path {
                continue;
            }
            // Each impl has the kind of `self` that the trait has.
            let (receiver, _) = self.signature(solver, Home::Impl(*id), node, search.args)?;
            let self_type = &self.def(ImplKey::Own(*id)).self_type;
            can_take = Some(
                search.is_path
                    || match &receiver {
                        Some(Ty::Reference(is_mutable, inner)) if **inner == *self_type => {
                            matches!(own, Ty::Reference(own, _) if own == is_mutable)
                        }
                        Some(_) => true,
                        None => false,
                    },
            );
            if self.fits(solver, candidate, own, by, search)?.is_some() {
                return Ok(true);
            }
        }
        Ok(can_take == Some(false))
    }

    /// The answer if no place has a method for sure.
    fn at_end(&self, mut search: Search<'_>, end: Vec<Doubt>) -> Lookup {
        end.into_iter().for_each(|doubt| search.add(doubt));
        let is_outside = |doubt: &Doubt| {
            matches!(
                doubt,
                Doubt::Names(_) | Doubt::Partial(_) | Doubt::ForeignType(_)
            )
        };
        let Search { maybe, because, .. } = search;
        match (maybe.is_empty(), because.is_empty()) {
            (true, true) if search.has_std_types => Lookup::Outside,
            (true, true) => Lookup::None,
            (true, false) if !search.can_be_foreign && because.iter().all(is_outside) => {
                Lookup::Outside
            }
            _ => Lookup::Unknown {
                methods: maybe,
                because,
            },
        }
    }

    /// Every method `name` that an `x` with these steps can have.
    fn candidates(
        &self,
        site: &CodeSite<'a>,
        solver: &mut Solver<'_, 'a>,
        steps: &[Ty],
        name: &str,
    ) -> Found<Vec<Candidate<'a>>> {
        let mut found = Vec::new();
        let same = self.methods.inherent.get(name).into_iter().flatten();
        for &(id, method) in same {
            if self.places.contains_key(&id) && self.can_use(site, id, method)? {
                found.push(Candidate::Inherent(id, method));
            }
        }
        for step in steps {
            let mut bounds = solver.bounds_about(step)?;
            bounds.extend(
                site.known
                    .iter()
                    .filter(|goal| matches!(goal, Goal::Has(ty, _) if ty == step))
                    .cloned(),
            );
            let mut seen: Vec<TraitRef> = Vec::new();
            for goal in bounds {
                let Goal::Has(ty, of_trait) = goal else {
                    continue;
                };
                if ty == *step
                    && !seen.contains(&of_trait)
                    && let Some(method) = self.trait_method(&of_trait.key, name)
                {
                    seen.push(of_trait.clone());
                    found.push(Candidate::Bound(ty, of_trait, method));
                }
            }
        }
        for key in &site.traits {
            if let Some(method) = self.trait_method(key, name) {
                let params = match key {
                    TraitKey::Own(id) => own_args(&self.links.trait_node(*id)?.generic_params),
                    TraitKey::Std(id) => self.links.known.params_of_trait(*id),
                    TraitKey::Outside { .. } => continue,
                };
                let of_trait = TraitRef {
                    key: key.clone(),
                    args: params
                        .iter()
                        .map(|param| solver.new_var_for(param))
                        .collect(),
                };
                found.push(Candidate::Trait(of_trait, method));
            }
        }
        found.extend(self.foreign_methods(name, |key| match key {
            TraitKey::Outside { path, .. } => site.unread.contains(&Doubt::Names(path.clone())),
            key => site.traits.contains(key),
        }));
        Ok(found)
    }

    /// The methods `name` in impls of traits that are not in the package, for which only the impl says that the trait has
    /// such a method.
    fn foreign_methods(
        &self,
        name: &str,
        is_asked: impl Fn(&TraitKey) -> bool,
    ) -> Vec<Candidate<'a>> {
        let same = self.methods.foreign.get(name).into_iter().flatten();
        let same = same.filter(|(_, _, key)| is_asked(key));
        same.map(|(id, node, key)| Candidate::Foreign(*id, node, key.clone()))
            .collect()
    }

    fn trait_method(&self, key: &TraitKey, name: &str) -> Option<TraitMethod<'a>> {
        match key {
            TraitKey::Own(id) => {
                let same = self.methods.of_traits.get(name)?;
                let (_, node) = same.iter().find(|(own, _)| own == id)?;
                Some(TraitMethod::Own(*id, node))
            }
            TraitKey::Std(id) => Some(TraitMethod::Std(*id, self.links.known.method(*id, name)?)),
            TraitKey::Outside { .. } => None,
        }
    }

    /// Whether the code may name a method of this impl.
    fn can_use(&self, site: &CodeSite<'a>, id: ImplNodeId, method: &MethodNode) -> Found<bool> {
        let (home, _) = self.scopes.of(id.into())?;
        self.scopes
            .is_visible(&method.visibility, home, site.module)
    }

    /// Whether the `self` of the candidate has the type `own`, and what the impl asks holds.
    fn fits(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidate: &Candidate<'a>,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_>,
    ) -> Found<Option<Fit>> {
        let mark = solver.mark();
        let mut found = self.fits_in(solver, candidate, own, by, search)?;
        solver.undo(mark);
        // As in rustc, a condition that waits for a type which the rest of the code decides does not count against it.
        if let Some(fit) = &mut found {
            let is_known = |doubt: &Doubt| !matches!(doubt, Doubt::If(_) | Doubt::Several);
            fit.doubts.retain(is_known);
        }
        Ok(found)
    }

    fn fits_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidate: &Candidate<'a>,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_>,
    ) -> Found<Option<Fit>> {
        match candidate {
            Candidate::Inherent(id, node) | Candidate::Foreign(id, node, _) => {
                let def = self.def(ImplKey::Own(*id));
                let values = solver.with_vars(def);
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(key) => values.get(key).cloned(),
                    Leaf::Var(_) => None,
                };
                let (receiver, output) =
                    self.signature(solver, Home::Impl(*id), node, search.args)?;
                let receiver = match search.is_path {
                    true => &def.self_type,
                    false => match &receiver {
                        Some(receiver) => receiver,
                        None => return Ok(None),
                    },
                };
                let Some(mut doubts) = solver.equate(&receiver.replace(&put), own)? else {
                    return Ok(None);
                };
                let asks = def.asks.iter().map(|goal| goal.replace(&put)).collect();
                match solver.prove(asks)? {
                    Eval::Yes => {}
                    Eval::No => return Ok(None),
                    Eval::Maybe(more) => doubts.extend(more),
                }
                let method = Method {
                    declared: match candidate {
                        Candidate::Foreign(_, _, key) => {
                            Declared::Outside(format!("{}::{}", self.path_of(key), node.name))
                        }
                        _ => Declared::Here(node.id),
                    },
                    runs: Some(node.id),
                    by: by.to_vec(),
                    output: self.closed(solver, &output.replace(&put))?,
                };
                Ok(Some(Fit { method, doubts }))
            }
            Candidate::Bound(subject, of_trait, method) => self.fits_trait(
                solver,
                (subject.clone(), of_trait.clone()),
                *method,
                (own, by),
                search,
                true,
            ),
            Candidate::Trait(of_trait, method) => {
                let subject = Arg::Type(Ty::Param(ParamKey::Object));
                let Arg::Type(subject) = solver.new_var_for(&subject) else {
                    unreachable!("a type gives a type");
                };
                self.fits_trait(
                    solver,
                    (subject, of_trait.clone()),
                    *method,
                    (own, by),
                    search,
                    false,
                )
            }
        }
    }

    fn fits_trait(
        &self,
        solver: &mut Solver<'_, 'a>,
        (subject, of_trait): (Ty, TraitRef),
        method: TraitMethod<'a>,
        (own, by): (&Ty, &[Adjust]),
        search: &Search<'_>,
        is_bound: bool,
    ) -> Found<Option<Fit>> {
        let (receiver, output, declared) = match method {
            TraitMethod::Own(id, node) => {
                let home = Home::Trait(id);
                let (receiver, output) = self.signature(solver, home, node, search.args)?;
                let put = self.links.trait_values(id, &of_trait.args, &subject)?;
                (
                    receiver.map(|receiver| receiver.replace(&put)),
                    output.replace(&put),
                    Declared::Here(node.id),
                )
            }
            TraitMethod::Std(id, at) => {
                let known = self.links.known;
                let (path, receiver, output) = known.method_with(id, at, &of_trait.args, &subject);
                (receiver, output, Declared::Outside(path))
            }
        };
        let receiver = match (search.is_path, receiver) {
            (true, _) => subject.clone(),
            (false, Some(receiver)) => receiver,
            (false, None) => return Ok(None),
        };
        let Some(mut doubts) = solver.equate(&receiver, own)? else {
            return Ok(None);
        };
        let subject = solver.normal(&subject)?;
        let mut runs = None;
        if !is_bound {
            match solver.prove(vec![subject.clone().has(of_trait.clone())])? {
                Eval::Yes => {}
                Eval::No => return Ok(None),
                Eval::Maybe(more) => doubts.extend(more),
            }
            if let Choice::Found {
                by: By::Impl(ImplKey::Own(id)),
                ..
            } = solver.choose(&subject, &of_trait)?
            {
                let name = match method {
                    TraitMethod::Own(_, node) => &node.name[..],
                    TraitMethod::Std(id, at) => self.links.known.method_name(id, at),
                };
                let given = self.links.impl_nodes[&id].methods.iter();
                let mut given = given.filter(|given| given.name == name);
                runs = given.next().map(|given| given.id);
                if let (None, TraitMethod::Own(_, node)) = (runs, method) {
                    runs = node.body.is_some().then_some(node.id);
                }
            }
        }
        let method = Method {
            declared,
            runs,
            by: by.to_vec(),
            output: self.closed(solver, &output)?,
        };
        Ok(Some(Fit { method, doubts }))
    }

    /// The type of `self` and what the method gives, with an unknown for each parameter of the method that `args` does
    /// not give. There is no type of `self` for a function without it.
    fn signature(
        &self,
        solver: &mut Solver<'_, 'a>,
        home: Home,
        node: &'a MethodNode,
        args: &[Arg],
    ) -> Found<(Option<Ty>, Ty)> {
        let signatures = &self.methods.signatures;
        let known = signatures.read().expect("no panic").get(&node.id).cloned();
        let signature = match known {
            Some(known) => known,
            None => {
                let place = self.in_method(home, node)?;
                let receiver = node.parameters.iter().find(|param| param.is_self);
                let receiver = receiver.map(|param| self.links.lower(param.type_id, &place));
                let (output, is_async) = (node.return_type, node.header.is_async);
                let output = self.output_of(node.id.into(), &place, output, is_async)?;
                let signature = Arc::new((receiver.transpose()?, output));
                let mut all = signatures.write().expect("no panic");
                all.insert(node.id, signature.clone());
                signature
            }
        };
        let (receiver, output) = &*signature;
        if node.generic_params.is_empty() {
            return Ok((receiver.clone(), output.clone()));
        }
        let (names, values) = self.arguments(solver, &node.generic_params, args);
        let put = |leaf: Leaf<'_>| ty::put_for(&names, &values, &leaf);
        let receiver = receiver.as_ref().map(|receiver| receiver.replace(&put));
        Ok((receiver, output.replace(&put)))
    }

    /// The parameters in `params`, and what each stands for.
    fn arguments(
        &self,
        solver: &mut Solver<'_, 'a>,
        params: &'a [GenericParamNode],
        args: &[Arg],
    ) -> (Vec<Arg>, Vec<Arg>) {
        let names = own_args(params);
        // `x.collect::<Vec<_>>()`: all or none of them are written.
        let values = names.iter().enumerate();
        let values = values.map(|(at, name)| match args.get(at) {
            Some(arg) => arg.clone(),
            None => solver.new_var_for(name),
        });
        let values = values.collect();
        (names, values)
    }

    fn output_of(
        &self,
        owner: AnyNodeId,
        place: &Place<'a>,
        output: Option<OrdinaryTypeUseId>,
        is_async: bool,
    ) -> Found<Ty> {
        let ty = match output {
            Some(id) => self.links.lower(id, place)?,
            None => Ty::unit(),
        };
        if !is_async {
            return Ok(ty);
        }
        // Some type of which only `Future<Output = ..>` is known
        let future = TraitRef::plain(TraitKey::Std(
            self.links.known.trait_named("future::Future"),
        ));
        let own = Ty::Opaque(OpaqueId::Async(owner), Vec::new());
        let of = AssocOf {
            subject: own.clone(),
            of_trait: future.clone(),
            name: "Output".to_string(),
        };
        let sized = TraitRef::plain(TraitKey::Std(self.links.known.sized()));
        let goals = vec![own.clone().has(future), Goal::Equal(of, ty), own.has(sized)];
        Ok(Ty::Opaque(OpaqueId::Async(owner), goals))
    }

    /// `ty` with everything put in that is known, and nothing left that only this question knows.
    fn closed(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Ty> {
        let ty = solver.normal(ty)?;
        Ok(ty.without_vars())
    }

    /// What the function `Lamp::new` or `Shape::unit` with these arguments gives: `subject` is `Lamp<u8>`, and `args`
    /// are those of the function. What is not known is open.
    pub fn method_output(&self, id: MethodNodeId, subject: Option<&Ty>, args: &[Arg]) -> Found<Ty> {
        let node = self.method_node(id)?;
        let home = self.methods.owners[&id];
        let place = self.in_method(home, node)?;
        let output = self.output_of(
            node.id.into(),
            &place,
            node.return_type,
            node.header.is_async,
        )?;
        let mut solver = Solver::new(self, &[]);
        let (names, values) = self.arguments(&mut solver, &node.generic_params, args);
        let output = output.replace(&|leaf| ty::put_for(&names, &values, &leaf));
        match home {
            Home::Impl(id) => {
                let def = self.def(ImplKey::Own(id));
                let values = solver.with_vars(def);
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(key) => values.get(key).cloned(),
                    Leaf::Var(_) => None,
                };
                if let Some(subject) = subject {
                    // A doubt leaves the parameters open.
                    solver.equate(&def.self_type.replace(&put), subject)?;
                }
                self.closed(&mut solver, &output.replace(&put))
            }
            Home::Trait(id) => {
                let own = own_args(&self.links.trait_node(id)?.generic_params);
                let own: Vec<_> = own.iter().map(|param| solver.new_var_for(param)).collect();
                let subject = subject.cloned().unwrap_or(Ty::Open(None));
                let put = self.links.trait_values(id, &own, &subject)?;
                self.closed(&mut solver, &output.replace(&put))
            }
        }
    }

    /// What `f::<args>()` gives.
    pub fn function_output(&self, id: FunctionNodeId, args: &[Arg]) -> Found<Ty> {
        let node = self.functions.get(&id).copied();
        let node = node.ok_or_else(|| internal(format!("{id} is not in the graph")))?;
        let place = Place::of(&node.generic_params, &node.where_predicates);
        let output = self.output_of(
            node.id.into(),
            &place,
            node.return_type,
            node.header.is_async,
        )?;
        let mut solver = Solver::new(self, &[]);
        let (names, values) = self.arguments(&mut solver, &node.generic_params, args);
        let output = output.replace(&|leaf| ty::put_for(&names, &values, &leaf));
        self.closed(&mut solver, &output)
    }

    /// The type of `x.name` for an `x` of type `ty`. `name` is a number for `x.0`.
    pub fn field(&self, site: &CodeSite<'a>, ty: &Ty, name: &str) -> Found<FieldLookup> {
        let mut solver = Solver::new(self, &site.known);
        let steps = self.steps_in(&mut solver, ty)?;
        for (at, step) in steps.types.iter().enumerate() {
            let found = match step {
                Ty::Tuple(parts) => {
                    let at = name.parse::<usize>().ok();
                    at.and_then(|at| parts.get(at)).cloned()
                }
                Ty::Item(TypeKey::Own(id), args) => {
                    let fields = match self.links.def(*id)? {
                        TypeDefNode::Struct(node) => &node.fields[..],
                        TypeDefNode::Union(node) => &node.fields[..],
                        _ => &[],
                    };
                    let number = name.parse::<usize>().ok();
                    let mut fields = fields.iter().enumerate();
                    let found = fields.find(|(at, field)| match &field.name {
                        Some(own) => own == name,
                        None => Some(*at) == number,
                    });
                    match found {
                        Some((at, field)) => {
                            let (home, _) = self.scopes.of(self.links.def(*id)?.any_id())?;
                            let is_visible =
                                self.scopes
                                    .is_visible(&field.visibility, home, site.module)?;
                            let parts = self.parts_of(*id, args)?;
                            is_visible.then(|| parts[at].clone())
                        }
                        None => None,
                    }
                }
                // The fields of a type of `std` or another package are not known.
                Ty::Item(TypeKey::Std(id), _) if self.links.known.has_fields(*id) => {
                    let path = self.links.known.type_of(*id).path.clone();
                    return Ok(FieldLookup::Unknown(vec![Doubt::Partial(path)]));
                }
                _ => None,
            };
            if let Some(ty) = found {
                let ty = self.closed(&mut solver, &ty)?;
                return Ok(FieldLookup::One {
                    ty,
                    by: vec![Adjust::Deref; at],
                });
            }
        }
        Ok(match steps.end.is_empty() {
            true => FieldLookup::None,
            false => FieldLookup::Unknown(steps.end),
        })
    }
}

//! Which associated type `T::Out`, `Self::Out` or `<T as Tr>::Out` stands for.
//!
//! The rules are those of rustc (`rustc_hir_analysis::hir_ty_lowering`). For `T::Out` it looks for `Out` in the traits
//! that `T` must have, written in `<T: Tr>` or `where T: Tr` of the item or of the impl or trait around it, and in the
//! supertraits of these. In an impl, `Self::Out` is searched for in the trait of the header only. `<T as Tr>::Out` is an
//! item of `Tr` itself, never of a supertrait. More than one candidate is an error in rustc.
//!
//! No types are compared and no impls are searched, so the target is what the trait declares, whatever `T` is. Only for
//! `Self::Out` and `<Self as Tr>::Out` in an impl of `Tr` that gives `Out` is the target what that impl gives.

use std::collections::HashSet;

use crate::{
    error::SynParserError,
    parser::{
        nodes::{
            AssocTypeNode, AssocTypeNodeId, GenericParamOwnerId, OrdinaryTypeUseId,
            SelfScopeOwnerId, TraitNodeId, TraitRefId,
        },
        type_nodes::{
            Bound, GenericArg, GenericArgs, NamedTypeNode, Polarity, Qualifier, SegmentArgs,
        },
        types::{GenericParamKind, TypeNode, WherePredicate},
    },
};

use super::{
    type_resolution_v2::{ResolutionContext, TypeRelationResolver},
    unresolved::Cause,
};

/// An associated type, or why it is not known.
pub(super) type AssocLink = Result<AssocTypeNodeId, Cause>;

/// A trait as written in a bound, and the place that gives its path a meaning.
struct WrittenTrait<'r, 'a> {
    resolver: &'r TypeRelationResolver<'a>,
    context: ResolutionContext,
    id: TraitRefId,
}

impl<'a> TypeRelationResolver<'a> {
    /// The associated type that `node` names. `None` if it has another form, such as `Lamp` or `Vec<T>::Out`.
    pub(super) fn assoc_type(
        &self,
        context: ResolutionContext,
        node: &NamedTypeNode,
    ) -> Result<Option<AssocLink>, SynParserError> {
        let (subject, name) = match (&node.qualifier, &node.path[..]) {
            (None, [subject, name]) => (&subject[..], &name[..]),
            (Some(qualifier), [name]) => match qualifier {
                Qualifier {
                    of_trait: Some(of_trait),
                    self_type,
                } => {
                    let given = self.given_by_impl(context, *self_type, *of_trait, name)?;
                    return match given {
                        Some(id) => Ok(Some(Ok(id))),
                        None => self.assoc_type_of(context, *of_trait, name).map(Some),
                    };
                }
                Qualifier { self_type, .. } => match self.plain_name(*self_type)? {
                    Some(subject) => (subject, &name[..]),
                    None => return Ok(None),
                },
            },
            _ => return Ok(None),
        };

        let mut written = Vec::new();
        let mut declared = None;
        if subject == "Self" {
            match self.self_scope(context.resolution_context_owner) {
                Some(SelfScopeOwnerId::Impl(id)) => {
                    let node = self.impl_node(id)?;
                    let given = named(&node.assoc_types, name);
                    if !given.is_empty() {
                        return Ok(Some(only_one(given, Vec::new())));
                    }
                    let Some(of_trait) = node.trait_type else {
                        return Ok(None);
                    };
                    written.push(self.written_in(context, id.into(), of_trait));
                }
                Some(SelfScopeOwnerId::Trait(id)) => {
                    declared = Some(id);
                    written.extend(self.bounds_on(context, subject)?);
                }
                _ => return Ok(None),
            }
        } else if self.param_named(context, subject).is_some() {
            written.extend(self.bounds_on(context, subject)?);
        } else {
            return Ok(None);
        }
        self.search_traits(declared, written, name).map(Some)
    }

    /// `<Self as Tr>::Out` in `impl Tr for Lamp`: what that impl gives. `None` if the impl is of another trait, or of
    /// the same one with arguments that are written in another way, or if it leaves `Out` to the trait.
    fn given_by_impl(
        &self,
        context: ResolutionContext,
        self_type: OrdinaryTypeUseId,
        of_trait: TraitRefId,
        name: &str,
    ) -> Result<Option<AssocTypeNodeId>, SynParserError> {
        if self.plain_name(self_type)? != Some("Self") {
            return Ok(None);
        }
        let Some(SelfScopeOwnerId::Impl(id)) = self.self_scope(context.resolution_context_owner)
        else {
            return Ok(None);
        };
        let node = self.impl_node(id)?;
        let Some(own) = node.trait_type else {
            return Ok(None);
        };
        let (TypeNode::TraitRef(asked), TypeNode::TraitRef(header)) =
            (self.type_node(of_trait)?, self.type_node(own)?)
        else {
            return Ok(None);
        };
        // Without links, equal paths still mean the same trait: both are written in one module.
        let is_same = match (
            self.linked_trait(context, of_trait)?,
            self.linked_trait(context.within(id.into()), own)?,
        ) {
            (Some(asked), Some(header)) => asked == header,
            (None, None) => asked.path == header.path,
            _ => false,
        };
        if !is_same || !self.are_same_args(&asked.args, &header.args)? {
            return Ok(None);
        }
        Ok(named(&node.assoc_types, name).first().copied())
    }

    /// Whether the arguments of two traits are written in the same way, lifetimes aside. A name means the same in an impl
    /// and in its items: Rust does not let these reuse a type parameter of the impl.
    fn are_same_args(&self, a: &[SegmentArgs], b: &[SegmentArgs]) -> Result<bool, SynParserError> {
        fn written(args: &[SegmentArgs]) -> Vec<&GenericArg> {
            let args = args.iter().flat_map(|of| match &of.args {
                GenericArgs::Angle(args) => args.iter().collect(),
                GenericArgs::Fn { .. } => Vec::new(),
            });
            args.filter(|arg| !matches!(arg, GenericArg::Lifetime(_)))
                .collect()
        }
        let is_fn = |args: &[SegmentArgs]| {
            let mut args = args.iter();
            args.any(|of| matches!(of.args, GenericArgs::Fn { .. }))
        };
        let (own, other) = (written(a), written(b));
        if is_fn(a) || is_fn(b) || own.len() != other.len() {
            return Ok(false);
        }
        for pair in own.into_iter().zip(other) {
            let is_same = match pair {
                (GenericArg::Type(a), GenericArg::Type(b)) => self.is_same_type(*a, *b)?,
                (GenericArg::Const(a), GenericArg::Const(b)) => a == b,
                _ => false,
            };
            if !is_same {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The same for two types. Forms that are rare as the argument of a trait count as different.
    fn is_same_type(
        &self,
        a: OrdinaryTypeUseId,
        b: OrdinaryTypeUseId,
    ) -> Result<bool, SynParserError> {
        Ok(match (self.type_node(a)?, self.type_node(b)?) {
            (TypeNode::Named(a), TypeNode::Named(b)) => {
                a.path == b.path
                    && a.qualifier.is_none()
                    && b.qualifier.is_none()
                    && self.are_same_args(&a.args, &b.args)?
            }
            (TypeNode::Reference(a), TypeNode::Reference(b)) => {
                a.is_mutable == b.is_mutable && self.is_same_type(a.referenced, b.referenced)?
            }
            (TypeNode::Slice(a), TypeNode::Slice(b)) => self.is_same_type(a.element, b.element)?,
            (TypeNode::Tuple(a), TypeNode::Tuple(b)) => {
                let pairs = a.elements.iter().zip(&b.elements);
                let mut is_same = a.elements.len() == b.elements.len();
                for (a, b) in pairs {
                    is_same = is_same && self.is_same_type(*a, *b)?;
                }
                is_same
            }
            _ => false,
        })
    }

    /// `name` in the trait `of_trait` itself.
    fn assoc_type_of(
        &self,
        context: ResolutionContext,
        of_trait: TraitRefId,
        name: &str,
    ) -> Result<AssocLink, SynParserError> {
        Ok(match self.linked_trait(context, of_trait)? {
            Some(id) => only_one(named(&self.index.traits[&id].assoc_types, name), Vec::new()),
            None => Err(Cause::UnlinkedTraits(vec![of_trait])),
        })
    }

    /// `name` in the trait `declared`, in those of `written`, and in all their supertraits.
    fn search_traits<'r>(
        &'r self,
        declared: Option<TraitNodeId>,
        written: Vec<WrittenTrait<'r, 'a>>,
        name: &str,
    ) -> Result<AssocLink, SynParserError> {
        let mut traits: Vec<_> = declared.into_iter().map(|id| (self, id)).collect();
        let mut written = written;
        let (mut found, mut unlinked) = (Vec::new(), Vec::new());
        let mut seen = HashSet::new();
        loop {
            for bound in written.drain(..) {
                match bound.resolver.linked_trait(bound.context, bound.id)? {
                    Some(id) => traits.push((bound.resolver, id)),
                    None => unlinked.push(bound.id),
                }
            }
            let Some((resolver, id)) = traits.pop() else {
                break;
            };
            if seen.insert(id) {
                found.extend(named(&self.index.traits[&id].assoc_types, name));
                written = resolver.supertraits(id)?;
            }
        }
        found.sort_unstable();
        unlinked.sort_unstable();
        unlinked.dedup();
        Ok(only_one(found, unlinked))
    }

    /// `trait Tr: Super where Self: Other`: both are supertraits of `Tr`.
    fn supertraits(&self, id: TraitNodeId) -> Result<Vec<WrittenTrait<'_, 'a>>, SynParserError> {
        // A test can name a trait of the library, whose bounds mean what they mean there.
        let (resolver, context) = self.home_of(id)?;
        let node = self.index.traits[&id];
        let mut written = resolver.bounds_on(context, "Self")?;
        written.extend(resolver.positive(context, id.into(), &node.super_traits));
        Ok(written)
    }

    /// The traits that the item of `context`, and the impl or trait around it, ask of `subject`: a type parameter, or
    /// `Self`.
    fn bounds_on(
        &self,
        context: ResolutionContext,
        subject: &str,
    ) -> Result<Vec<WrittenTrait<'_, 'a>>, SynParserError> {
        let mut found = Vec::new();
        for owner in self.generic_owners(context) {
            let Some(generics) = self.index.generics.get(&owner) else {
                continue;
            };
            for predicate in generics.predicates {
                if let WherePredicate::Type(predicate) = predicate
                    && self.plain_name(predicate.subject)? == Some(subject)
                {
                    found.extend(self.positive(context, owner, &predicate.bounds));
                }
            }
            let mut params = generics.params.iter();
            let declared = params.find_map(|param| match &param.kind {
                GenericParamKind::Type { name, bounds, .. } if name == subject => Some(bounds),
                _ => None,
            });
            if let Some(bounds) = declared {
                found.extend(self.positive(context, owner, bounds));
                // Further out, the name is something else.
                break;
            }
        }
        Ok(found)
    }

    /// The traits of `bounds`, written on `owner`. `?Sized` asks for nothing.
    fn positive<'r>(
        &'r self,
        context: ResolutionContext,
        owner: GenericParamOwnerId,
        bounds: &'r [Bound],
    ) -> impl Iterator<Item = WrittenTrait<'r, 'a>> {
        let bounds = bounds.iter();
        let bounds = bounds.filter(|bound| bound.polarity != Polarity::Maybe);
        bounds.map(move |bound| self.written_in(context, owner, bound.trait_ref))
    }

    fn written_in(
        &self,
        context: ResolutionContext,
        owner: GenericParamOwnerId,
        id: TraitRefId,
    ) -> WrittenTrait<'_, 'a> {
        WrittenTrait {
            resolver: self,
            context: context.within(owner),
            id,
        }
    }

    /// The name, if a type is written as nothing else.
    fn plain_name(&self, id: OrdinaryTypeUseId) -> Result<Option<&'a str>, SynParserError> {
        Ok(match self.type_node(id)? {
            TypeNode::Named(node) if node.qualifier.is_none() => match &node.path[..] {
                [name] => Some(name),
                _ => None,
            },
            _ => None,
        })
    }
}

fn named(types: &[AssocTypeNode], name: &str) -> Vec<AssocTypeNodeId> {
    let types = types.iter().filter(|node| node.name == name);
    types.map(|node| node.id).collect()
}

/// `unlinked` are the traits that could not be searched.
fn only_one(found: Vec<AssocTypeNodeId>, unlinked: Vec<TraitRefId>) -> AssocLink {
    match (&found[..], &unlinked[..]) {
        ([id], _) => Ok(*id),
        ([], []) => Err(Cause::NoAssocType),
        ([], _) => Err(Cause::UnlinkedTraits(unlinked)),
        (_, _) => Err(Cause::Ambiguous(found)),
    }
}

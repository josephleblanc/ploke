//! From types as written to [`Ty`].

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::sync::Arc;

use super::{
    args::{ConstPlace, ConstText, ParamKind, WrittenArg, angle},
    known::Known,
    lives::{Around, Lives},
    ty::{
        Arg, AssocOf, Const, Doubt, Goal, Leaf, OpaqueId, OpenId, ParamKey, TraitKey, TraitRef, Ty,
        TypeKey,
    },
    written::Missing,
};
use crate::{
    error::SynParserError,
    parser::{
        nodes::{
            AnyNodeId, AnyTypeId, AssocTypeNode, AssocTypeNodeId, ConstNodeId, FieldNode,
            FieldNodeId, FunctionNode, GenericParamNodeId, ImplNode, ImplNodeId, MacroCallNodeId,
            MethodNode, OrdinaryTypeDefId, OrdinaryTypeSourceId, OrdinaryTypeTargetId,
            OrdinaryTypeUseId, TraitNode, TraitNodeId, TraitRefId, TypeDefNode,
        },
        type_nodes::{
            AssocValue, Bound, GenericArg, GenericArgs, NamedTypeNode, Polarity, SegmentArgs,
        },
        types::{GenericParamKind, GenericParamNode, TypeNode, WherePredicate},
    },
    resolve::unresolved::{BUILTIN_TYPES, Cause, UnresolvedType},
};

/// Something that has to be worked out for something else. rustc refuses an item that needs itself for that (E0391), so in
/// code that compiles no question is asked again before it is answered.
#[derive(PartialEq)]
enum Question {
    /// What the alias stands for.
    Alias(OrdinaryTypeDefId),
    /// What the impl gives as this associated type.
    Given(ImplNodeId, String),
    /// The default of a parameter.
    Default(GenericParamNodeId),
    /// Which trait of the type has an associated type of this name.
    Assoc(Ty, String),
    /// Which trait above this one has it.
    Above(TraitNodeId, String),
}

/// The questions that are not answered yet, the last one first.
#[derive(Clone, Default)]
pub(super) struct Asked(Option<Arc<(Question, Asked)>>);

impl Asked {
    /// `None` if it is asked already.
    fn with(&self, question: Question) -> Option<Self> {
        let mut next = &self.0;
        while let Some(one) = next {
            if one.0 == question {
                return None;
            }
            next = &one.1.0;
        }
        Some(Self(Some(Arc::new((question, self.clone())))))
    }
}

/// The parameters of an item with what it asks of them.
#[derive(Clone, Copy)]
pub(super) struct Asks<'a> {
    pub(super) params: &'a [GenericParamNode],
    pub(super) predicates: &'a [WherePredicate],
}

/// What the names in a type mean where it is written.
#[derive(Clone)]
pub(super) struct Place<'a> {
    pub(super) self_type: Option<Ty>,
    /// The trait around it, or that of the header of the impl around it: `Self::Out` is looked for there.
    pub(super) of_trait: Option<TraitRef>,
    /// From the inside out: the method, then the impl.
    pub(super) asks: Vec<Asks<'a>>,
    /// Whether `Self` is a type with lifetimes.
    pub(super) has_lives: bool,
    /// For which questions the types here are read.
    pub(super) asked: Asked,
    /// Of [`Links::by_script`], those that a name stands for here.
    are_there: Vec<OrdinaryTypeDefId>,
    /// The attribute macro that gets what is written here. It can make something else of it.
    changed: Option<MacroCallNodeId>,
}

/// A struct, enum or union of [`Links::by_script`], and where a header names it.
pub(super) type IfThere = (OrdinaryTypeDefId, AnyTypeId);

/// The types in a header that can be others in another build.
pub(super) struct OtherBuild {
    pub(super) all: Vec<IfThere>,
    /// Those that can be a type of another package, see [`Links::if_there`].
    pub(super) outside: Vec<IfThere>,
}

impl<'a> Place<'a> {
    pub(super) fn of(params: &'a [GenericParamNode], predicates: &'a [WherePredicate]) -> Self {
        Self {
            self_type: None,
            of_trait: None,
            asks: vec![Asks { params, predicates }],
            has_lives: false,
            asked: Asked::default(),
            are_there: Vec::new(),
            changed: None,
        }
    }

    /// The same place for the code in it, which is read as it is written: the call of the macro is on the item, for
    /// everything in it.
    pub(super) fn from_inside(mut self) -> Self {
        self.changed = None;
        self
    }

    /// The type of whatever is written here, if a macro can change it.
    pub(super) fn made_type(&self) -> Option<Ty> {
        self.changed.map(|call| Ty::Open(Some(OpenId::Macro(call))))
    }

    pub(super) fn params(&self) -> impl Iterator<Item = &'a GenericParamNode> {
        self.asks.iter().flat_map(|asks| asks.params)
    }

    /// The place in a method, where `self` is the impl or trait around it.
    pub(super) fn with(
        &self,
        params: &'a [GenericParamNode],
        predicates: &'a [WherePredicate],
    ) -> Self {
        let mut place = self.clone();
        place.asks.insert(0, Asks { params, predicates });
        place
    }

    fn asked_for(mut self, asked: &Asked) -> Self {
        self.asked = asked.clone();
        self
    }
}

#[derive(Clone, Copy)]
pub(super) enum AssocHome {
    Trait,
    Impl(ImplNodeId),
}

/// The links of one target, and the nodes that they lead to.
pub(super) struct Links<'a> {
    pub(super) types: HashMap<AnyTypeId, &'a TypeNode>,
    pub(super) targets: HashMap<OrdinaryTypeSourceId, OrdinaryTypeTargetId>,
    pub(super) traits: HashMap<AnyTypeId, TraitNodeId>,
    pub(super) unlinked: HashMap<AnyTypeId, UnresolvedType>,
    /// The `const` of the package that stands at each of these places. `None` if it is not one, or if that is not known.
    pub(super) constants: HashMap<ConstPlace, Option<ConstNodeId>>,
    pub(super) defs: HashMap<OrdinaryTypeDefId, &'a TypeDefNode>,
    pub(super) trait_nodes: HashMap<TraitNodeId, &'a TraitNode>,
    pub(super) impl_nodes: HashMap<ImplNodeId, &'a ImplNode>,
    pub(super) assoc_homes: HashMap<AssocTypeNodeId, (AssocHome, &'a str)>,
    /// The package of each type, trait and impl: its place among those that are asked about. The own package is the first.
    pub(super) packages: HashMap<crate::parser::nodes::AnyNodeId, usize>,
    /// Types that only the build script says are there, if nobody knows what it said.
    pub(super) by_script: HashSet<OrdinaryTypeDefId>,
    /// The fields that only one of two builds has.
    pub(super) in_one: HashSet<FieldNodeId>,
    /// What attribute macros get, with all that is in it. rustc hands the macro the tokens of the item and forgets them
    /// (`rustc_expand/src/expand.rs`), so nobody else knows what the item says. Not those
    /// of a macro that is known to keep it: [`MacroCall::keeps_signature`](crate::parser::nodes::MacroCall::keeps_signature).
    pub(super) changed: HashMap<AnyNodeId, MacroCallNodeId>,
    /// Paths in other packages that are used as types.
    pub(super) types_outside: HashSet<Vec<String>>,
    pub(super) known: &'a Known,
}

pub(super) type Lowered<T> = Result<T, SynParserError>;

pub(super) fn internal(error: impl std::fmt::Display) -> SynParserError {
    SynParserError::InternalState(error.to_string())
}

pub(super) fn params_of(node: &TypeDefNode) -> &[GenericParamNode] {
    match node {
        TypeDefNode::Struct(node) => &node.generic_params,
        TypeDefNode::Enum(node) => &node.generic_params,
        TypeDefNode::Union(node) => &node.generic_params,
        TypeDefNode::TypeAlias(node) => &node.generic_params,
    }
}

pub(super) fn predicates_of(node: &TypeDefNode) -> &[WherePredicate] {
    match node {
        TypeDefNode::Struct(node) => &node.where_predicates,
        TypeDefNode::Enum(node) => &node.where_predicates,
        TypeDefNode::Union(node) => &node.where_predicates,
        TypeDefNode::TypeAlias(node) => &node.where_predicates,
    }
}

/// The parameters of an item as its arguments.
pub(super) fn own_args(params: &[GenericParamNode]) -> Vec<Arg> {
    let args = params.iter().filter_map(|param| match param.kind {
        GenericParamKind::Type { .. } => Some(Arg::Type(Ty::Param(ParamKey::Own(param.id)))),
        GenericParamKind::Const { .. } => Some(Arg::Const(Const::Param(ParamKey::Own(param.id)))),
        GenericParamKind::Lifetime { .. } => None,
    });
    args.collect()
}

/// The arguments of something whose parameters are not known.
pub(super) fn of_unknown(args: &[WrittenArg]) -> Vec<Arg> {
    let args = args.iter().map(|arg| arg.for_param(ParamKind::Unknown));
    args.collect()
}

fn has_lifetime(params: &[GenericParamNode]) -> bool {
    let mut kinds = params.iter().map(|param| &param.kind);
    kinds.any(|kind| matches!(kind, GenericParamKind::Lifetime { .. }))
}

fn with_values(params: &[GenericParamNode]) -> impl Iterator<Item = &GenericParamNode> {
    let params = params.iter();
    params.filter(|param| !matches!(param.kind, GenericParamKind::Lifetime { .. }))
}

pub(super) fn by_param(
    params: &[GenericParamNode],
    args: &[Arg],
) -> HashMap<GenericParamNodeId, Arg> {
    let ids = with_values(params).map(|param| param.id);
    ids.zip(args.iter().cloned()).collect()
}

pub(super) fn known_in(known: &HashMap<GenericParamNodeId, Arg>, leaf: Leaf<'_>) -> Option<Arg> {
    match leaf {
        Leaf::Param(ParamKey::Own(id)) => known.get(id).cloned(),
        _ => None,
    }
}

impl<'a> Links<'a> {
    pub(super) fn def(&self, id: OrdinaryTypeDefId) -> Lowered<&'a TypeDefNode> {
        let node = self.defs.get(&id).copied();
        node.ok_or_else(|| internal(format!("{id} is not in the graph")))
    }

    pub(super) fn trait_node(&self, id: TraitNodeId) -> Lowered<&'a TraitNode> {
        let node = self.trait_nodes.get(&id).copied();
        node.ok_or_else(|| internal(format!("{id} is not in the graph")))
    }

    pub(super) fn node(&self, id: impl Into<AnyTypeId>) -> Lowered<&'a TypeNode> {
        let id = id.into();
        let node = self.types.get(&id).copied();
        node.ok_or_else(|| internal(format!("type {id} is not in the graph")))
    }

    /// Whether an `impl Trait` is in this type.
    pub(super) fn has_opaque(&self, id: AnyTypeId) -> bool {
        let Some(node) = self.types.get(&id) else {
            return false;
        };
        let mut inner = node.child_type_ids().into_iter();
        matches!(node, TypeNode::ImplTrait(_)) || inner.any(|id| self.has_opaque(id))
    }

    pub(super) fn in_def(&self, id: OrdinaryTypeDefId) -> Lowered<Place<'a>> {
        let node = self.def(id)?;
        let mut place = Place::of(params_of(node), predicates_of(node));
        if !matches!(node, TypeDefNode::TypeAlias(_)) {
            let key = self.known.key_of_type(id);
            place.self_type = Some(Ty::Item(key, own_args(params_of(node))));
            place.has_lives = has_lifetime(params_of(node));
        }
        place.changed = self.changed.get(&super::node_id(id)).copied();
        Ok(place)
    }

    pub(super) fn in_trait(&self, id: TraitNodeId) -> Lowered<Place<'a>> {
        let node = self.trait_node(id)?;
        let mut place = Place::of(&node.generic_params, &node.where_predicates);
        let key = self.known.key_of_trait(id);
        place.self_type = Some(Ty::Param(ParamKey::SelfOf(Box::new(key.clone()))));
        place.of_trait = Some(TraitRef {
            key,
            args: own_args(&node.generic_params),
            lives: match has_lifetime(&node.generic_params) {
                true => Lives::NONE.with_other(),
                false => Lives::NONE,
            },
        });
        place.changed = self.changed.get(&id.into()).copied();
        Ok(place)
    }

    pub(super) fn in_impl(&self, node: &'a ImplNode) -> Lowered<Place<'a>> {
        self.in_impl_for(node, &Asked::default())
    }

    fn in_impl_for(&self, node: &'a ImplNode, asked: &Asked) -> Lowered<Place<'a>> {
        let place = Place::of(&node.generic_params, &node.where_predicates);
        let mut place = place.asked_for(asked);
        let named = self.by_script_in(node);
        place.are_there = named.iter().map(|(id, _)| *id).collect();
        let self_type = self.lower(node.self_type, &place)?;
        // `impl Add<Self> for Lamp`
        place.self_type = Some(self_type.clone());
        place.has_lives = self.has_lives_in_self(node)?;
        if let Some(of_trait) = node.trait_type {
            let (of_trait, _) = self.lower_trait(of_trait, &self_type, &place, Lives::NONE)?;
            place.of_trait = Some(of_trait);
        }
        let open = self.if_there(node, &place);
        place
            .are_there
            .retain(|id| open.iter().all(|(other, _)| id != other));
        // Not so for the header: what leads to an item of the impl leads to the call of the macro too.
        place.changed = self.changed.get(&node.id.into()).copied();
        Ok(place)
    }

    pub(super) fn in_function(&self, node: &'a FunctionNode) -> Place<'a> {
        let mut place = Place::of(&node.generic_params, &node.where_predicates);
        place.changed = self.changed.get(&node.id.into()).copied();
        place
    }

    /// `home` is the place in the impl or trait around the method.
    pub(super) fn in_method(&self, home: Place<'a>, node: &'a MethodNode) -> Place<'a> {
        self.in_item(
            home.with(&node.generic_params, &node.where_predicates),
            node.id,
        )
    }

    /// `home` is the place in the impl or trait around the item.
    pub(super) fn in_item(&self, home: Place<'a>, id: impl Into<AnyNodeId>) -> Place<'a> {
        let changed = self.changed.get(&id.into()).copied();
        Place { changed, ..home }
    }

    /// The types of [`Self::by_script`] that the header names, not through an alias. A struct with the name is a type of its
    /// own, so whatever is said of this one cannot be wrong where there is another one instead.
    pub(super) fn by_script_in(&self, node: &ImplNode) -> Vec<IfThere> {
        let mut found: Vec<IfThere> = Vec::new();
        if self.by_script.is_empty() {
            return found;
        }
        let mut next = vec![AnyTypeId::from(node.self_type)];
        next.extend(node.trait_type.map(AnyTypeId::from));
        while let Some(any) = next.pop() {
            let Some(node) = self.types.get(&any) else {
                continue;
            };
            next.extend(node.child_type_ids());
            if let TypeNode::Named(node) = node
                && let Some(id) = self.def_at(node.id().into())
                && !matches!(id, OrdinaryTypeDefId::TypeAlias(_))
                && self.by_script.contains(&id)
                && found.iter().all(|(other, _)| *other != id)
            {
                found.push((id, any));
            }
        }
        found
    }

    /// Those of [`Self::by_script_in`] that can be a type of another package with the same name in another build. For a type
    /// that nobody else defines there are the methods of an impl without a trait (E0116), and an impl of a trait of another
    /// package that has no other type of this one in its header (E0117, `orphan_check_impl` in
    /// rustc_hir_analysis/src/coherence/orphan.rs).
    pub(super) fn if_there(&self, node: &ImplNode, header: &Place<'_>) -> Vec<IfThere> {
        let mut named = self.by_script_in(node);
        let is_own = |ty: &Ty| match ty {
            Ty::Item(TypeKey::Own(_), _) => true,
            Ty::Object(goals) => goals.iter().any(|goal| match goal {
                Goal::Has(_, of) => matches!(of.key, TraitKey::Own(_) | TraitKey::Unnamed(_)),
                _ => false,
            }),
            _ => false,
        };
        match (&header.of_trait, &header.self_type) {
            (None, Some(Ty::Item(TypeKey::Own(own), _))) => named.retain(|(id, _)| id != own),
            (Some(of), Some(own))
                if matches!(of.key, TraitKey::Std(_) | TraitKey::Outside { .. }) =>
            {
                let mut count = 0;
                let mut add = |ty: &Ty| {
                    count += usize::from(is_own(ty));
                    false
                };
                own.any(&mut add);
                for arg in &of.args {
                    if let Arg::Type(ty) = arg {
                        ty.any(&mut add);
                    }
                }
                if count == 1 {
                    named.clear();
                }
            }
            _ => {}
        }
        named
    }

    /// The type of `field`. Open for a field that only one build has: the other one can have one with its name and another type, or none.
    pub(super) fn lower_field(&self, field: &FieldNode, place: &Place<'a>) -> Lowered<Ty> {
        match self.in_one.contains(&field.id) {
            true => Ok(Ty::Open(Some(AnyTypeId::from(field.type_id).into()))),
            false => self.lower(field.type_id, place),
        }
    }

    /// The type written as `id` in `place`.
    pub(super) fn lower(&self, id: OrdinaryTypeUseId, place: &Place<'a>) -> Lowered<Ty> {
        if let Some(made) = place.made_type() {
            return Ok(made);
        }
        let any = AnyTypeId::from(id);

        let lower = |id| self.lower(id, place);
        let boxed = |id| lower(id).map(Box::new);
        Ok(match self.node(id)? {
            TypeNode::Named(node) => self.lower_named(any, node, place)?,
            TypeNode::Paren(node) => lower(node.inner)?,
            TypeNode::Reference(node) => Ty::Reference(node.is_mutable, boxed(node.referenced)?),
            TypeNode::RawPointer(node) => Ty::Pointer(node.is_mutable, boxed(node.pointee)?),
            TypeNode::Slice(node) => Ty::Slice(boxed(node.element)?),
            TypeNode::Array(node) => {
                let at = ConstPlace::Argument(any, 0);
                let length = self.const_written(&node.length, at, place).as_length();
                Ty::Array(boxed(node.element)?, length)
            }
            TypeNode::Tuple(node) => {
                let elements = node.elements.iter().map(|id| lower(*id));
                Ty::Tuple(elements.collect::<Lowered<_>>()?)
            }
            TypeNode::Function(node) => {
                let parameters = node.parameters.iter().map(|id| lower(*id));
                Ty::Function {
                    parameters: parameters.collect::<Lowered<_>>()?,
                    output: match node.return_type {
                        Some(id) => boxed(id)?,
                        None => Box::new(Ty::unit()),
                    },
                    is_unsafe: node.is_unsafe,
                    is_variadic: node.is_variadic,
                    // `extern fn()` is `extern "C" fn()`, and `extern "Rust" fn()` is `fn()`.
                    abi: node
                        .abi
                        .clone()
                        .or_else(|| node.is_extern.then(|| "C".to_string()))
                        .filter(|abi| abi.trim_matches('"') != "Rust"),
                    lives: self.lives_of_function(node, place)?,
                }
            }
            TypeNode::Never(_) => Ty::Never,
            TypeNode::TraitObject(node) => {
                let mut goals = Vec::new();
                let own = Ty::Param(ParamKey::Object);
                self.add_bounds(&own, &node.bounds, place, &mut goals)?;
                Ty::Object(goals)
            }
            TypeNode::ImplTrait(node) => {
                let mut goals = Vec::new();
                let own = Ty::Opaque(OpaqueId::Written(any), Vec::new());
                self.add_bounds(&own, &node.bounds, place, &mut goals)?;
                self.add_sized(&own, &node.bounds, &mut goals);
                self.drop_sized(&mut goals);
                Ty::Opaque(OpaqueId::Written(any), goals)
            }
            TypeNode::Inferred(_) | TypeNode::Macro(_) | TypeNode::TraitRef(_) => {
                Ty::Open(Some(any.into()))
            }
        })
    }

    fn lower_named(&self, any: AnyTypeId, node: &NamedTypeNode, place: &Place<'a>) -> Lowered<Ty> {
        if node.path == ["Self"]
            && node.qualifier.is_none()
            && let Some(own) = &place.self_type
        {
            return Ok(own.clone());
        }
        let source = OrdinaryTypeSourceId::from(node.id());
        let is_there = |id| place.are_there.contains(&id);
        if self.is_by_script(source) && !self.def_at(source).is_some_and(is_there) {
            return Ok(Ty::Open(Some(any.into())));
        }
        let item = |id| self.lower_item(node, place, id);
        match self.targets.get(&source) {
            Some(OrdinaryTypeTargetId::GenericParam(id)) => {
                Ok(Ty::Param(ParamKey::Own(GenericParamNodeId::from(*id))))
            }
            Some(OrdinaryTypeTargetId::Struct(id)) => item((*id).into()),
            Some(OrdinaryTypeTargetId::Enum(id)) => item((*id).into()),
            Some(OrdinaryTypeTargetId::Union(id)) => item((*id).into()),
            Some(OrdinaryTypeTargetId::TypeAlias(id)) => {
                let id = OrdinaryTypeDefId::from(*id);
                let TypeDefNode::TypeAlias(def) = self.def(id)? else {
                    return Err(internal(format!("{id} is not a type alias")));
                };
                let Some(asked) = place.asked.with(Question::Alias(id)) else {
                    return Ok(Ty::Open(Some(any.into())));
                };
                let own = self.in_def(id)?;
                let params = &def.generic_params;
                let inside = own.clone().asked_for(&place.asked);
                let args = self.args(any, params, &node.args, place, &inside, None)?;
                let own = own.asked_for(&asked);
                let args = by_param(params, &args);
                let of_alias = self.lower(def.type_id, &own)?;
                Ok(of_alias.replace(&|leaf| known_in(&args, leaf)))
            }
            Some(OrdinaryTypeTargetId::AssocType(id)) => {
                let (home, name) = self.assoc_homes[id];
                match home {
                    AssocHome::Impl(id) => self.lower_given(any, id, name, place),
                    AssocHome::Trait => self.lower_assoc(any, node, place),
                }
            }
            None if self.traits.contains_key(&any) => {
                // `Box<Shape>` for `Box<dyn Shape>`, before edition 2021
                let object = Ty::Param(ParamKey::Object);
                let lives = self.lives_of_args(&node.args, place)?;
                let args = self.trait_args(any, &node.args, &object, place, lives)?;
                let (of_trait, more) = args;
                let mut goals = vec![object.has(of_trait)];
                goals.extend(more);
                Ok(Ty::Object(goals))
            }
            None => self.lower_unlinked(any, node, place),
        }
    }

    /// The type of the package that the name leads to.
    pub(super) fn def_at(&self, source: OrdinaryTypeSourceId) -> Option<OrdinaryTypeDefId> {
        Some(match self.targets.get(&source)? {
            OrdinaryTypeTargetId::Struct(id) => (*id).into(),
            OrdinaryTypeTargetId::Enum(id) => (*id).into(),
            OrdinaryTypeTargetId::Union(id) => (*id).into(),
            OrdinaryTypeTargetId::TypeAlias(id) => (*id).into(),
            OrdinaryTypeTargetId::GenericParam(_) | OrdinaryTypeTargetId::AssocType(_) => {
                return None;
            }
        })
    }

    /// Whether the name leads to one of [`Self::by_script`]. There can be another type with this name.
    pub(super) fn is_by_script(&self, source: OrdinaryTypeSourceId) -> bool {
        let id = self.def_at(source);
        id.is_some_and(|id| self.by_script.contains(&id))
    }

    /// `Lamp<u8>` for the item `Lamp`, which is no alias.
    fn lower_item(
        &self,
        node: &NamedTypeNode,
        place: &Place<'a>,
        id: OrdinaryTypeDefId,
    ) -> Lowered<Ty> {
        let any = AnyTypeId::from(OrdinaryTypeUseId::from(node.id()));
        let params = params_of(self.def(id)?);
        let own = self.in_def(id)?.asked_for(&place.asked);
        let args = self.args(any, params, &node.args, place, &own, None)?;
        Ok(Ty::Item(self.known.key_of_type(id), args))
    }

    pub(super) fn is_by_script_at(&self, id: Option<OpenId>) -> bool {
        let Some(OpenId::Written(id)) = id else {
            return false;
        };
        match self.types.get(&id) {
            Some(TypeNode::Named(node)) => self.is_by_script(node.id().into()),
            _ => false,
        }
    }

    /// `Self::Out` in an impl that gives `Out`.
    fn lower_given(
        &self,
        any: AnyTypeId,
        id: ImplNodeId,
        name: &str,
        place: &Place<'a>,
    ) -> Lowered<Ty> {
        let node = self.impl_nodes[&id];
        let given = node.assoc_types.iter().find(|given| given.name == name);
        let asked = place.asked.with(Question::Given(id, name.to_string()));
        match (given, asked) {
            (
                Some(AssocTypeNode {
                    id: of,
                    type_id: Some(id),
                    ..
                }),
                Some(asked),
            ) => self.lower(*id, &self.in_item(self.in_impl_for(node, &asked)?, *of)),
            _ => Ok(Ty::Open(Some(any.into()))),
        }
    }

    /// The built-in type that the name leads to. `None` if it is another type, or can be one.
    fn built_in_at(&self, any: AnyTypeId, node: &NamedTypeNode) -> Option<Ty> {
        let missed = self.unlinked.get(&any)?;
        let is_built_in = match (&missed.cause, &missed.outside[..]) {
            (Cause::Builtin, _) => true,
            // Its own path alone is left: no other package has a type of this name.
            (Cause::MaybeBuiltin, [_]) => true,
            _ => false,
        };
        let name = node.path.last().map(String::as_str);
        let name = BUILTIN_TYPES.into_iter().find(|own| Some(*own) == name);
        is_built_in.then(|| name.map_or(Ty::Open(Some(any.into())), Ty::Builtin))
    }

    fn lower_unlinked(
        &self,
        any: AnyTypeId,
        node: &NamedTypeNode,
        place: &Place<'a>,
    ) -> Lowered<Ty> {
        if node.qualifier.is_some() || node.path.len() == 2 {
            let found = self.lower_assoc(any, node, place)?;
            if !matches!(found, Ty::Open(_)) {
                return Ok(found);
            }
        }
        let Some(missed) = self.unlinked.get(&any) else {
            return Ok(Ty::Open(Some(any.into())));
        };
        if let Some(ty) = self.built_in_at(any, node) {
            return Ok(ty);
        }
        // What nobody has read comes before the other package.
        if let Cause::MaybeFromMacro { .. } = missed.cause {
            return Ok(Ty::Open(Some(any.into())));
        }
        let [path] = &missed.outside[..] else {
            return Ok(Ty::Open(Some(any.into())));
        };
        if node.qualifier.is_some() {
            return Ok(Ty::Open(Some(any.into())));
        }
        let args = self.written_args(any, &node.args, place)?;
        if let Some(known) = self.known.type_at(path) {
            return Ok(known.with(&args).unwrap_or(Ty::Open(Some(any.into()))));
        }
        Ok(Ty::Outside {
            path: path.clone(),
            args: of_unknown(&args),
        })
    }

    /// `T::Out` or `<T as Shape>::Out`.
    fn lower_assoc(&self, any: AnyTypeId, node: &NamedTypeNode, place: &Place<'a>) -> Lowered<Ty> {
        let open = Ok(Ty::Open(Some(any.into())));
        // `T::Out<'a>` is as good as `T::Out`, as lifetimes are left out everywhere.
        let has_values = node.args.iter().any(|of| match &of.args {
            GenericArgs::Angle(args) => args
                .iter()
                .any(|arg| !matches!(arg, GenericArg::Lifetime(_))),
            GenericArgs::Fn { .. } => true,
        });
        if has_values {
            return open;
        }
        let (subject, of_trait, name) = match (&node.qualifier, &node.path[..]) {
            (Some(qualifier), [name]) => {
                let subject = self.lower(qualifier.self_type, place)?;
                (subject, qualifier.of_trait, name)
            }
            (None, [subject, name]) if subject == "Self" => match &place.self_type {
                Some(own) => (own.clone(), None, name),
                None => return open,
            },
            (None, [subject, name]) => {
                let mut params = place.params();
                let param = params.find(|param| match &param.kind {
                    GenericParamKind::Type { name, .. } => name == subject,
                    _ => false,
                });
                match param {
                    Some(param) => (Ty::Param(ParamKey::Own(param.id)), None, name),
                    None => return open,
                }
            }
            _ => return open,
        };
        let of_trait = match of_trait {
            Some(id) => {
                let (of_trait, _) = self.lower_trait(id, &subject, place, Lives::NONE)?;
                match self.declares(&of_trait.key, name)? {
                    Some(false) => return open,
                    // For a trait of another package, only that one can know.
                    Some(true) | None => Some(of_trait),
                }
            }
            None => {
                let is_self = node.path[0] == "Self";
                self.asked_with(place, (&subject, is_self), name)?
            }
        };
        Ok(match of_trait {
            Some(of_trait) => Ty::Assoc(Box::new(AssocOf {
                subject,
                of_trait,
                name: name.clone(),
            })),
            None => Ty::Open(Some(any.into())),
        })
    }

    /// The trait with the associated type `name` that the items around `place` ask of `subject`.
    /// `is_self`: it is written `Self`. Only then the trait of the impl counts: in `impl<I: Iterator> IntoIterator for I`,
    /// `I::Item` is that of `Iterator`.
    pub(super) fn asked_with(
        &self,
        place: &Place<'a>,
        (subject, is_self): (&Ty, bool),
        name: &str,
    ) -> Lowered<Option<TraitRef>> {
        let question = Question::Assoc(subject.clone(), name.to_string());
        let Some(asked) = place.asked.with(question) else {
            return Ok(None);
        };
        let place = &place.clone().asked_for(&asked);
        if is_self
            && place.self_type.as_ref() == Some(subject)
            && let Some(own) = &place.of_trait
        {
            let found = self.declaring(own, subject, name, &asked)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        for asks in &place.asks {
            for param in asks.params {
                if let GenericParamKind::Type { bounds, .. } = &param.kind
                    && *subject == Ty::Param(ParamKey::Own(param.id))
                {
                    let found = self.declaring_among(bounds, subject, name, place)?;
                    if found.is_some() {
                        return Ok(found);
                    }
                }
            }
            for predicate in asks.predicates {
                if let WherePredicate::Type(predicate) = predicate
                    && self.is_about(predicate.subject, subject, place)?
                {
                    let found = self.declaring_among(&predicate.bounds, subject, name, place)?;
                    if found.is_some() {
                        return Ok(found);
                    }
                }
            }
        }
        Ok(None)
    }

    /// Whether `T` or `Self` at the start of a `where` line is just `subject`, as `is_param_bound` of rustc. `T::Out: Shape`
    /// and `Lamp<T::Out>: Shape` say nothing of `T`, and would lead back to the question.
    fn is_about(&self, id: OrdinaryTypeUseId, subject: &Ty, place: &Place<'a>) -> Lowered<bool> {
        let TypeNode::Named(node) = self.node(id)? else {
            return Ok(false);
        };
        if node.qualifier.is_some() || node.path.len() != 1 {
            return Ok(false);
        }
        if node.path[0] == "Self" {
            return Ok(place.self_type.as_ref() == Some(subject));
        }
        let source = OrdinaryTypeSourceId::from(node.id());
        Ok(match self.targets.get(&source) {
            Some(OrdinaryTypeTargetId::GenericParam(id)) => {
                *subject == Ty::Param(ParamKey::Own(GenericParamNodeId::from(*id)))
            }
            _ => false,
        })
    }

    /// The one of `bounds` or above them that has the associated type `name`. Only a bound that can have it is read, as rustc
    /// does it (`trait_may_define_assoc_item`): `T: Iterator + Shape<T::Item>` is no circle.
    fn declaring_among(
        &self,
        bounds: &[Bound],
        subject: &Ty,
        name: &str,
        place: &Place<'a>,
    ) -> Lowered<Option<TraitRef>> {
        for bound in bounds.iter().filter(|of| of.polarity != Polarity::Maybe) {
            let key = self.key_of(bound.trait_ref.into());
            if !self.can_declare(&key, name, &mut HashSet::new())? {
                continue;
            }
            let lives = self.lives_of_bound(Around::default(), bound, place)?;
            let (of_trait, _) = self.lower_trait(bound.trait_ref, subject, place, lives)?;
            let found = self.declaring(&of_trait, subject, name, &place.asked)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// Whether the trait or one above it has an associated type `name`.
    fn can_declare(
        &self,
        key: &TraitKey,
        name: &str,
        seen: &mut HashSet<TraitNodeId>,
    ) -> Lowered<bool> {
        let id = match key {
            TraitKey::Own(id) => *id,
            TraitKey::Std(id) => return Ok(self.known.can_declare(*id, name)),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => return Ok(false),
        };
        if !seen.insert(id) {
            return Ok(false);
        }
        if self.declares(key, name)? == Some(true) {
            return Ok(true);
        }
        for bound in self.bounds_above(id)? {
            if self.can_declare(&self.key_of(bound.trait_ref.into()), name, seen)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The supertraits of a trait as they are written, also those after `where Self:`.
    fn bounds_above(&self, id: TraitNodeId) -> Lowered<Vec<&'a Bound>> {
        let node = self.trait_node(id)?;
        let mut bounds: Vec<_> = node.super_traits.iter().collect();
        for predicate in &node.where_predicates {
            if let WherePredicate::Type(predicate) = predicate
                && let TypeNode::Named(own) = self.node(predicate.subject)?
                && own.qualifier.is_none()
                && own.path == ["Self"]
            {
                bounds.extend(&predicate.bounds);
            }
        }
        bounds.retain(|of| of.polarity != Polarity::Maybe);
        Ok(bounds)
    }

    /// Whether the trait itself has an associated type `name`. `None` if that is not known.
    pub(super) fn declares(&self, key: &TraitKey, name: &str) -> Lowered<Option<bool>> {
        Ok(match key {
            TraitKey::Own(id) => {
                let node = self.trait_node(*id)?;
                Some(node.assoc_types.iter().any(|own| own.name == name))
            }
            TraitKey::Std(id) => Some(self.known.declares(*id, name)),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => None,
        })
    }

    /// `of_trait` or the supertrait of it that has the associated type `name`.
    pub(super) fn declaring(
        &self,
        of_trait: &TraitRef,
        subject: &Ty,
        name: &str,
        asked: &Asked,
    ) -> Lowered<Option<TraitRef>> {
        if self.declares(&of_trait.key, name)? == Some(true) {
            return Ok(Some(of_trait.clone()));
        }
        let id = match &of_trait.key {
            TraitKey::Own(id) => *id,
            TraitKey::Std(_) => return Ok(self.known.declaring(of_trait, subject, name)),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => return Ok(None),
        };
        let Some(asked) = asked.with(Question::Above(id, name.to_string())) else {
            return Ok(None);
        };
        let place = self.in_trait(id)?.asked_for(&asked);
        let own = place.self_type.clone().expect("a trait has a `Self`");
        let bounds: Vec<_> = self.bounds_above(id)?.into_iter().cloned().collect();
        let found = self.declaring_among(&bounds, &own, name, &place)?;
        let put = self.trait_values(id, &of_trait.args, subject)?;
        Ok(found.map(|found| found.replace(&put)))
    }

    /// What `subject: of_trait` says besides: `Self` in the bounds of the trait is `subject`.
    pub(super) fn supertraits(&self, of_trait: &TraitRef, subject: &Ty) -> Lowered<Vec<Goal>> {
        let id = match &of_trait.key {
            TraitKey::Own(id) => *id,
            TraitKey::Std(id) => return Ok(self.known.supertraits(*id, of_trait, subject)),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => return Ok(Vec::new()),
        };
        let place = self.in_trait(id)?;
        if let Some(call) = place.changed {
            return Ok(vec![Goal::Unknown(Doubt::Macro(call))]);
        }
        let own = place.self_type.clone().expect("a trait has a `Self`");
        let mut goals = Vec::new();
        for bound in self.bounds_above(id)? {
            let params = &self.trait_node(id)?.generic_params;
            let lives = self.lives_above(of_trait.lives, params, bound, &place)?;
            self.add_bound(&own, bound, &place, lives, &mut goals)?;
        }
        let put = self.trait_values(id, &of_trait.args, subject)?;
        Ok(goals.iter().map(|goal| goal.replace(&put)).collect())
    }

    /// What the parameters of the trait `id` and its `Self` stand for.
    pub(super) fn trait_values(
        &self,
        id: TraitNodeId,
        args: &[Arg],
        subject: &Ty,
    ) -> Lowered<impl Fn(Leaf<'_>) -> Option<Arg> + use<>> {
        let args = by_param(&self.trait_node(id)?.generic_params, args);
        let subject = subject.clone();
        let own = self.known.key_of_trait(id);
        Ok(move |leaf: Leaf<'_>| match leaf {
            Leaf::Param(ParamKey::SelfOf(key)) if **key == own => Some(Arg::Type(subject.clone())),
            leaf => known_in(&args, leaf),
        })
    }

    /// What the trait `id` promises of its associated type `name`, for `subject`.
    pub(super) fn assoc_bounds(&self, of: &AssocOf) -> Lowered<Vec<Goal>> {
        let id = match &of.of_trait.key {
            TraitKey::Own(id) => *id,
            TraitKey::Std(id) => return Ok(self.known.assoc_bounds(*id, of)),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => return Ok(Vec::new()),
        };
        let whole = Ty::Assoc(Box::new(of.clone()));
        let goals = self.bounds_of_assoc(id, &of.name)?;
        let put = self.trait_values(id, &of.of_trait.args, &of.subject)?;
        let put = |leaf: Leaf<'_>| match leaf {
            Leaf::Param(ParamKey::Object) => Some(Arg::Type(whole.clone())),
            leaf => put(leaf),
        };
        Ok(goals.iter().map(|goal| goal.replace(&put)).collect())
    }

    /// The same as the trait says it, about [`ParamKey::Object`].
    pub(super) fn bounds_of_assoc(&self, id: TraitNodeId, name: &str) -> Lowered<Vec<Goal>> {
        let node = self.trait_node(id)?;
        let place = self.in_trait(id)?;
        let own = node.assoc_types.iter().find(|own| own.name == name);
        let place = match own {
            Some(own) => self.in_item(place, own.id),
            None => place,
        };
        if let Some(call) = place.changed {
            return Ok(vec![Goal::Unknown(Doubt::Macro(call))]);
        }
        let marker = Ty::Param(ParamKey::Object);
        let bounds = node.associated_type_bounds.iter();
        let bounds = bounds.filter(|bound| bound.associated_type_name == name);
        let bounds: Vec<_> = bounds.map(|bound| bound.bound.clone()).collect();
        let mut goals = Vec::new();
        self.add_bounds(&marker, &bounds, &place, &mut goals)?;
        self.add_sized(&marker, &bounds, &mut goals);
        self.drop_sized(&mut goals);
        Ok(goals)
    }

    /// The trait written as `id`, asked of `subject`, and what its arguments ask besides, such as `Item = u8`.
    pub(super) fn lower_trait(
        &self,
        id: TraitRefId,
        subject: &Ty,
        place: &Place<'a>,
        lives: Lives,
    ) -> Lowered<(TraitRef, Vec<Goal>)> {
        let any = AnyTypeId::from(id);
        let TypeNode::TraitRef(node) = self.node(any)? else {
            return Err(internal(format!("{any} is not a trait reference")));
        };
        self.trait_args(any, &node.args, subject, place, lives)
    }

    /// The trait that is written as `any`.
    fn key_of(&self, any: AnyTypeId) -> TraitKey {
        if let Some(id) = self.traits.get(&any) {
            return self.known.key_of_trait(*id);
        }
        let missed = self.unlinked.get(&any);
        let missed = missed.filter(|own| !matches!(own.cause, Cause::MaybeFromMacro { .. }));
        let Some([path]) = missed.map(|missed| &missed.outside[..]) else {
            return TraitKey::Unnamed(Some(any));
        };
        match self.known.trait_at(path) {
            Some(id) => self.known.trait_key(id),
            None => TraitKey::Outside { path: path.clone() },
        }
    }

    fn trait_args(
        &self,
        any: AnyTypeId,

        written: &[SegmentArgs],
        subject: &Ty,
        place: &Place<'a>,
        lives: Lives,
    ) -> Lowered<(TraitRef, Vec<Goal>)> {
        let key = self.key_of(any);
        let mut args = self.written_args(any, written, place)?;
        let mut output = None;
        for of in written {
            if let GenericArgs::Fn { inputs, output: to } = &of.args {
                let inputs = inputs.iter().map(|id| self.lower(*id, place));
                let inputs = Ty::Tuple(inputs.collect::<Lowered<_>>()?);
                args = vec![WrittenArg::of_type(inputs, any.into())];
                output = Some(match to {
                    Some(id) => self.lower(*id, place)?,
                    None => Ty::unit(),
                });
            }
        }
        let args = match &key {
            TraitKey::Own(id) => {
                let params = &self.trait_node(*id)?.generic_params;
                let inside = self.in_trait(*id)?.asked_for(&place.asked);
                let (any, subject) = (Some(any), Some(subject));
                self.with_missing(any, params, &args, &inside, subject, Missing::Default)?
            }
            TraitKey::Std(id) => self.known.trait_args(*id, &args, subject),
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => of_unknown(&args),
        };

        let of_trait = TraitRef { key, args, lives };
        let mut more = Vec::new();
        let equal = |name: &str, ty: Ty, more: &mut Vec<Goal>| -> Lowered<()> {
            let found = self.declaring(&of_trait, subject, name, &place.asked)?;
            more.push(match found {
                Some(of_trait) => Goal::Equal(
                    AssocOf {
                        subject: subject.clone(),
                        of_trait,
                        name: name.to_string(),
                    },
                    ty,
                ),
                None => Goal::Unknown(Doubt::Type(Some(any.into()))),
            });
            Ok(())
        };
        if let Some(output) = output {
            equal("Output", output, &mut more)?;
        }
        for (_, arg) in angle(written) {
            let GenericArg::Assoc {
                name,
                own_args,
                value,
            } = arg
            else {
                continue;
            };
            let is_plain = own_args
                .as_ref()
                .is_none_or(|args| args.split(',').all(|arg| arg.contains('\'')));
            match value {
                AssocValue::Type(id) if is_plain => {
                    equal(name, self.lower(*id, place)?, &mut more)?;
                }
                AssocValue::Bounds(id) if is_plain => {
                    let found = self.declaring(&of_trait, subject, name, &place.asked)?;
                    let TypeNode::ImplTrait(node) = self.node(OrdinaryTypeUseId::from(*id))? else {
                        return Err(internal(format!("the bounds of {any} are not bounds")));
                    };
                    match found {
                        Some(of_trait) => {
                            let whole = Ty::Assoc(Box::new(AssocOf {
                                subject: subject.clone(),
                                of_trait,
                                name: name.clone(),
                            }));
                            self.add_bounds(&whole, &node.bounds, place, &mut more)?;
                        }
                        None => more.push(Goal::Unknown(Doubt::Type(Some(any.into())))),
                    }
                }
                _ => more.push(Goal::Unknown(Doubt::Type(Some(any.into())))),
            }
        }
        Ok((of_trait, more))
    }

    pub(super) fn add_bounds(
        &self,
        subject: &Ty,
        bounds: &[Bound],
        place: &Place<'a>,
        goals: &mut Vec<Goal>,
    ) -> Lowered<()> {
        self.add_bounds_after(Around::default(), subject, bounds, place, goals)
    }

    /// The bounds after `for<'a> &'a T`.
    fn add_bounds_after(
        &self,
        around: Around<'_>,
        subject: &Ty,
        bounds: &[Bound],
        place: &Place<'a>,
        goals: &mut Vec<Goal>,
    ) -> Lowered<()> {
        for bound in bounds.iter().filter(|of| of.polarity != Polarity::Maybe) {
            let lives = self.lives_of_bound(around, bound, place)?;
            self.add_bound(subject, bound, place, lives, goals)?;
        }
        Ok(())
    }

    fn add_bound(
        &self,
        subject: &Ty,
        bound: &Bound,
        place: &Place<'a>,
        lives: Lives,
        goals: &mut Vec<Goal>,
    ) -> Lowered<()> {
        let (of_trait, more) = self.lower_trait(bound.trait_ref, subject, place, lives)?;
        goals.push(subject.clone().has(of_trait));
        goals.extend(more);
        Ok(())
    }

    /// Every parameter and associated type is `Sized`, unless `?Sized` takes that away.
    pub(super) fn add_sized(&self, subject: &Ty, bounds: &[Bound], goals: &mut Vec<Goal>) {
        if bounds.iter().all(|of| of.polarity != Polarity::Maybe) {
            let sized = TraitKey::Std(self.known.sized());
            goals.push(subject.clone().has(TraitRef::plain(sized)));
        }
    }

    /// `T: PointeeSized` takes the implied `Sized` away as `?Sized` does, and so does `T: MetaSized`.
    fn drop_sized(&self, goals: &mut Vec<Goal>) {
        let is_wider = |key: &TraitKey| match key {
            TraitKey::Own(id) => self.trait_nodes.get(id).is_some_and(|node| {
                let mut names = node.attributes.iter().filter(|own| own.name == "lang");
                names.any(|own| {
                    let name = own.value.as_deref().unwrap_or_default();
                    matches!(name.trim_matches('"'), "pointee_sized" | "meta_sized")
                })
            }),
            TraitKey::Std(id) => {
                let path = self.known.trait_of(*id).std_path();
                matches!(path, "marker::PointeeSized" | "marker::MetaSized")
            }
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => false,
        };
        let wide = goals.iter().filter_map(|goal| match goal {
            Goal::Has(ty, of) if is_wider(&of.key) => Some(ty.clone()),
            _ => None,
        });
        let wide: Vec<Ty> = wide.collect();
        if wide.is_empty() {
            return;
        }
        let sized = TraitKey::Std(self.known.sized());
        goals.retain(|goal| match goal {
            Goal::Has(ty, of) => of.key != sized || !wide.contains(ty),
            _ => true,
        });
    }

    /// Everything that the items around `place` ask.
    pub(super) fn asked_in(&self, place: &Place<'a>) -> Lowered<Vec<Goal>> {
        if let Some(call) = place.changed {
            return Ok(vec![Goal::Unknown(Doubt::Macro(call))]);
        }
        let mut goals = Vec::new();
        for asks in &place.asks {
            goals.extend(self.asked_by(asks, place)?);
        }
        Ok(goals)
    }

    /// What one of these items asks.
    pub(super) fn asked_by(&self, asks: &Asks<'a>, place: &Place<'a>) -> Lowered<Vec<Goal>> {
        let mut goals = Vec::new();
        for param in asks.params {
            let GenericParamKind::Type { bounds, .. } = &param.kind else {
                continue;
            };
            let subject = Ty::Param(ParamKey::Own(param.id));
            self.add_bounds(&subject, bounds, place, &mut goals)?;
            let predicates = asks.predicates.iter().filter_map(|asked| match asked {
                WherePredicate::Type(asked) => Some(asked),
                WherePredicate::Lifetime { .. } => None,
            });
            let mut all = bounds.clone();
            for asked in predicates {
                let has_maybe = asked.bounds.iter().any(|of| of.polarity == Polarity::Maybe);
                if has_maybe && self.lower(asked.subject, place)? == subject {
                    all.extend(asked.bounds.iter().cloned());
                }
            }
            self.add_sized(&subject, &all, &mut goals);
        }
        for predicate in asks.predicates {
            if let WherePredicate::Type(predicate) = predicate {
                let subject = self.lower(predicate.subject, place)?;
                let around = Around {
                    names: &predicate.for_lifetimes,
                    subject: Some(predicate.subject),
                };
                self.add_bounds_after(around, &subject, &predicate.bounds, place, &mut goals)?;
            }
        }
        self.drop_sized(&mut goals);
        Ok(goals)
    }

    /// The type of a const parameter, if it is written as a built-in one.
    fn type_of_const(&self, id: OrdinaryTypeUseId) -> Lowered<Option<&'static str>> {
        let TypeNode::Named(node) = self.node(id)? else {
            return Ok(None);
        };
        let has_link = self.targets.contains_key(&node.id().into());
        let found = match has_link || node.qualifier.is_some() {
            true => None,
            false => self.built_in_at(id.into(), node),
        };
        Ok(match found {
            Some(Ty::Builtin(name)) => Some(name),
            _ => None,
        })
    }

    /// What each of these parameters takes, but the lifetimes.
    pub(super) fn kinds_of(&self, params: &[GenericParamNode]) -> Lowered<Vec<ParamKind>> {
        let kinds = params.iter().filter_map(|param| match &param.kind {
            GenericParamKind::Type { .. } => Some(Ok(ParamKind::Type)),
            GenericParamKind::Const { type_id, .. } => {
                Some(self.type_of_const(*type_id).map(ParamKind::Const))
            }
            GenericParamKind::Lifetime { .. } => None,
        });
        kinds.collect()
    }

    /// The constant that `path` is at `at`, which is in `place`. Between its parameters and the item itself no block can stand.
    fn const_at(&self, path: &[String], at: ConstPlace, place: &Place<'_>) -> Const {
        let is_own = |param: &&GenericParamNode| match &param.kind {
            GenericParamKind::Const { name, .. } => path == [name.as_str()],
            GenericParamKind::Type { .. } | GenericParamKind::Lifetime { .. } => false,
        };
        if let Some(param) = place.params().find(is_own) {
            return Const::Param(ParamKey::Own(param.id));
        }
        match self.constants.get(&at) {
            Some(Some(id)) => Const::Item(*id),
            Some(None) | None => Const::Open(Some(OpenId::Const(at))),
        }
    }

    /// What is written there. Nobody asks for that of a default.
    pub(super) fn const_text(&self, at: ConstPlace) -> Option<String> {
        let (id, asked) = match at {
            ConstPlace::Word(id) => (id, None),
            ConstPlace::Argument(id, number) => (id, Some(number)),
            ConstPlace::Default(_) => return None,
        };
        let args = match self.types.get(&id)? {
            TypeNode::Named(node) if asked.is_none() => return Some(node.path.join("::")),
            TypeNode::Array(node) => return Some(node.length.clone()),
            TypeNode::Named(node) => &node.args,
            TypeNode::TraitRef(node) => &node.args,
            _ => return None,
        };
        let mut args = angle(args).filter(|(number, _)| Some(*number) == asked);
        args.find_map(|(_, arg)| match arg {
            GenericArg::Const(text) => Some(text.clone()),
            _ => None,
        })
    }

    /// What is written as `text` at `at`, which can only be a constant.
    fn const_written(&self, text: &str, at: ConstPlace, place: &Place<'_>) -> WrittenArg {
        let named = |path: &[String]| Ok::<_, Infallible>(self.const_at(path, at, place));
        let Ok(written) = WrittenArg::of_text(ConstText::read(text), OpenId::Const(at), named);
        written
    }

    /// The default of a const parameter that is written as `text`, as `inside` its item.
    pub(super) fn const_default(
        &self,
        param: &GenericParamNode,
        text: &str,
        inside: &Place<'_>,
    ) -> Lowered<Const> {
        let written = self.const_written(text, ConstPlace::Default(param.id), inside);
        Ok(match &param.kind {
            GenericParamKind::Const { type_id, .. } => {
                written.as_const(self.type_of_const(*type_id)?)
            }
            GenericParamKind::Type { .. } | GenericParamKind::Lifetime { .. } => {
                written.as_const(None)
            }
        })
    }

    /// The arguments in `args`, which are those of `any`, as they are written in `place`. Without lifetimes and `Item = u8`.
    fn written_args(
        &self,
        any: AnyTypeId,
        args: &[SegmentArgs],
        place: &Place<'a>,
    ) -> Lowered<Vec<WrittenArg>> {
        let mut written = Vec::new();
        for (number, arg) in angle(args) {
            written.push(match arg {
                GenericArg::Type(id) => self.written_arg(*id, place)?,
                GenericArg::Const(text) => {
                    self.const_written(text, ConstPlace::Argument(any, number), place)
                }
                GenericArg::Lifetime(_) | GenericArg::Assoc { .. } => continue,
            });
        }
        Ok(written)
    }

    /// The argument with the node `id`. It looks like a type.
    fn written_arg(&self, id: OrdinaryTypeUseId, place: &Place<'a>) -> Lowered<WrittenArg> {
        let any = AnyTypeId::from(id);
        let at = ConstPlace::Word(any);
        let ty = self.lower(id, place)?;
        let mut node = self.node(id)?;
        // With a link it is a type, and so is a path of two words (`visit_generic_arg`, `rustc_resolve/src/late.rs`).
        if let TypeNode::Named(own) = node
            && self.unlinked.contains_key(&any)
            && own.qualifier.is_none()
            && own.path.len() == 1
            && own.args.is_empty()
        {
            let value = self.const_at(&own.path, at, place);
            return Ok(WrittenArg::path(ty, value, OpenId::Const(at)));
        }
        while let TypeNode::Paren(own) = node {
            node = self.node(own.inner)?;
        }
        Ok(match node {
            TypeNode::Inferred(_) => WrittenArg::hole(ty, OpenId::Const(at)),
            _ => WrittenArg::of_type(ty, OpenId::Const(at)),
        })
    }

    /// An argument for each of `params` but the lifetimes. `any` is the type or trait that has them, `inside` the place
    /// of their defaults, and `subject` what `Self` is in these.
    fn args(
        &self,
        any: AnyTypeId,
        params: &'a [GenericParamNode],
        written: &[SegmentArgs],
        place: &Place<'a>,
        inside: &Place<'a>,
        subject: Option<&Ty>,
    ) -> Lowered<Vec<Arg>> {
        let written = self.written_args(any, written, place)?;
        self.with_missing(
            Some(any),
            params,
            &written,
            inside,
            subject,
            Missing::Default,
        )
    }

    /// `written`, and what `missing` says for the parameters after them.
    pub(super) fn with_missing(
        &self,
        any: Option<AnyTypeId>,
        params: &'a [GenericParamNode],
        written: &[WrittenArg],
        inside: &Place<'a>,
        subject: Option<&Ty>,
        missing: Missing,
    ) -> Lowered<Vec<Arg>> {
        let missing = missing.after(written.len());
        let mut written = written.iter();
        let mut known = HashMap::new();
        let mut args = Vec::new();
        for (param, kind) in with_values(params).zip(self.kinds_of(params)?) {
            let put = |leaf: Leaf<'_>| match leaf {
                Leaf::Param(ParamKey::SelfOf(_)) => subject.cloned().map(Arg::Type),
                leaf => known_in(&known, leaf),
            };
            let given = match written.next() {
                Some(arg) => Some(arg.for_param(kind)),
                None if missing == Missing::Open => match kind {
                    ParamKind::Const(_) => Some(Arg::Const(Const::Open(None))),
                    ParamKind::Type | ParamKind::Unknown => None,
                },
                None => match &param.kind {
                    GenericParamKind::Type {
                        default: Some(id), ..
                    } => match inside.asked.with(Question::Default(param.id)) {
                        // `struct Lamp<T, U = Vec<T>>`, `trait Add<Rhs = Self>`
                        Some(asked) => {
                            let default = self.lower(*id, &inside.clone().asked_for(&asked))?;
                            Some(Arg::Type(default.replace(&put)))
                        }
                        None => None,
                    },
                    // `struct Lamp<const N: usize, const M: usize = N>`
                    GenericParamKind::Const {
                        default: Some(text),
                        ..
                    } => {
                        let default = self.const_default(param, text, inside)?;
                        Some(Arg::Const(default.replace(&put)))
                    }
                    GenericParamKind::Type { default: None, .. }
                    | GenericParamKind::Const { default: None, .. }
                    | GenericParamKind::Lifetime { .. } => None,
                },
            };
            // rustc refuses too few arguments.
            let arg = given.unwrap_or_else(|| match kind {
                ParamKind::Const(_) => Arg::Const(Const::Open(Some(OpenId::Const(
                    ConstPlace::Default(param.id),
                )))),
                ParamKind::Type | ParamKind::Unknown => Arg::Type(Ty::Open(any.map(Into::into))),
            });
            known.insert(param.id, arg.clone());
            args.push(arg);
        }
        Ok(args)
    }
}

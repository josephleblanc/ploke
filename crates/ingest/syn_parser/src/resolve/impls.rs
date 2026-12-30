//! Which impls of a package apply to a type: a prototype of the first step of `design-trait-resolution.md`. Nothing uses
//! it yet.
//!
//! The header of each impl is compared with the type, as rustc does it: the parameters of the impl stand for any type,
//! and those of the type too, so that `impl Tr for Lamp<u8>` is found for `Lamp<T>`, with "only for `T` = `u8`". Bounds
//! are not solved. They are handed back as conditions.
//!
//! Where the source does not say what a type is, the answer names that place as a doubt. A type of another package is
//! never taken for one of this package. Lifetimes are not compared.

use std::collections::HashMap;

use itertools::Itertools;

use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{
            AnyTypeId, GenericParamNodeId, ImplNode, ImplNodeId, OrdinaryTypeDefId,
            OrdinaryTypeSourceId, OrdinaryTypeTargetId, OrdinaryTypeUseId, TraitNodeId, TraitRefId,
            TypeDefNode, TypeGenericParamNodeId,
        },
        relations::TypeRelation,
        type_nodes::{Bound, GenericArg, GenericArgs, Polarity, SegmentArgs},
        types::{GenericParamKind, GenericParamNode, TypeNode, WherePredicate},
    },
};

use super::{
    type_resolution_v2::TypeRelationReport,
    unresolved::{Cause, UnresolvedTypeSource},
};

/// An alias of an alias, and so on. rustc refuses one that leads to itself.
const MAX_ALIASES: usize = 64;

/// A type with its names looked up and its aliases replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    /// A struct, enum or union, with an argument for each parameter but the lifetimes.
    Item(OrdinaryTypeDefId, Vec<Arg>),
    Param(TypeGenericParamNodeId),
    Builtin(String),
    /// A type of another package. Its name says little: it can be an alias, or renamed by an import.
    Outside {
        id: AnyTypeId,
        path: Vec<String>,
        args: Vec<Arg>,
    },
    Reference(bool, Box<Ty>),
    Pointer(bool, Box<Ty>),
    Slice(Box<Ty>),
    Array(Box<Ty>, Const),
    Tuple(Vec<Ty>),
    Function {
        parameters: Vec<Ty>,
        output: Box<Ty>,
        is_unsafe: bool,
        abi: Option<String>,
    },
    Never,
    /// `dyn Shape + Send`, by the first trait.
    Object {
        id: AnyTypeId,
        of_trait: Option<TraitNodeId>,
    },
    /// The source does not say what it is: `T::Out`, a macro call, or a name without a link.
    Open(AnyTypeId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    Type(Ty),
    Const(Const),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Const {
    Param(GenericParamNodeId),
    /// A number, a name or an expression.
    Written(String),
}

/// `T: Shape`, on the impl.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub subject: Ty,
    pub bound: TraitRefId,
}

/// An impl that applies to a type, if its `conditions` hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applying {
    pub imple: ImplNodeId,
    /// `impl<T> Shape for T`.
    pub is_blanket: bool,
    /// What parameters of the asked type have to be, such as `T` = `u8`.
    pub only_for: Vec<(GenericParamNodeId, Arg)>,
    pub conditions: Vec<Condition>,
    /// The impl applies only if these are types, or constants, that fit. The source does not say.
    pub doubts: Vec<Doubt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Doubt {
    Type(AnyTypeId),
    Consts(Const, Const),
}

struct Header {
    imple: ImplNodeId,
    self_type: Ty,
    conditions: Vec<Condition>,
}

/// The impls of one target of a package, by what their headers are about.
pub struct PackageImpls<'a> {
    types: HashMap<AnyTypeId, &'a TypeNode>,
    targets: HashMap<OrdinaryTypeSourceId, OrdinaryTypeTargetId>,
    traits: HashMap<AnyTypeId, TraitNodeId>,
    causes: HashMap<OrdinaryTypeSourceId, &'a Cause>,
    defs: HashMap<OrdinaryTypeDefId, &'a TypeDefNode>,
    headers: Vec<Header>,
    of_item: HashMap<OrdinaryTypeDefId, Vec<usize>>,
    /// Those that can be about any type: `impl<T> Shape for T`.
    of_any: Vec<usize>,
}

/// What the names in a type mean where it is written.
struct Place<'p> {
    self_type: Option<&'p Ty>,
    params: &'p [GenericParamNode],
}

impl<'a> PackageImpls<'a> {
    /// `report` has the links of one target. Impls that are not in that target are left out.
    pub fn new(
        graph: &'a ParsedCodeGraph,
        report: &'a TypeRelationReport,
        is_in_target: impl Fn(ImplNodeId) -> bool,
    ) -> Result<Self, SynParserError> {
        let mut index = Self {
            types: graph.type_graph().iter().map(|n| (n.id(), n)).collect(),
            targets: HashMap::new(),
            traits: HashMap::new(),
            causes: HashMap::new(),
            defs: graph
                .defined_types()
                .iter()
                .map(|n| (def_id(n), n))
                .collect(),
            headers: Vec::new(),
            of_item: HashMap::new(),
            of_any: Vec::new(),
        };
        for relation in &report.relations {
            match *relation {
                TypeRelation::Ordinary { source, target } => {
                    index.targets.insert(source, target);
                }
                TypeRelation::Trait { source, target } => {
                    let target = TraitNodeId::try_from(target).map_err(internal)?;
                    index.traits.insert(source.into(), target);
                }
            }
        }
        for missed in &report.unresolved {
            if let UnresolvedTypeSource::Ordinary(source) = missed.source {
                index.causes.insert(source, &missed.cause);
            }
        }
        for node in graph.impls().iter().filter(|node| is_in_target(node.id)) {
            let header = index.header(node)?;
            let place = index.headers.len();
            match &header.self_type {
                Ty::Item(id, _) => index.of_item.entry(*id).or_default().push(place),
                Ty::Param(_) | Ty::Open(_) => index.of_any.push(place),
                _ => {}
            }
            index.headers.push(header);
        }
        Ok(index)
    }

    pub fn len(&self) -> usize {
        self.headers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    /// `Lamp<T, N>` for the item `Lamp`.
    pub fn type_of(&self, id: OrdinaryTypeDefId) -> Result<Ty, SynParserError> {
        let node = self.def(id)?;
        let args = own_args(params_of(node));
        match node {
            TypeDefNode::TypeAlias(node) => {
                let place = Place {
                    self_type: None,
                    params: &node.generic_params,
                };
                self.lower(node.type_id, &place, 0)
            }
            _ => Ok(Ty::Item(id, args)),
        }
    }

    /// The impls that apply to `asked`, in the order of the graph.
    pub fn applying_to(&self, asked: &Ty) -> Vec<Applying> {
        let mut places: Vec<usize> = match asked {
            Ty::Item(id, _) => {
                let own = self.of_item.get(id).into_iter().flatten();
                own.chain(&self.of_any).copied().collect()
            }
            _ => (0..self.headers.len()).collect(),
        };
        places.sort_unstable();
        let headers = places.into_iter().map(|place| &self.headers[place]);
        headers
            .filter_map(|header| {
                let mut found = Bindings::default();
                if !found.unify(&header.self_type, asked) {
                    return None;
                }
                let mut params = Vec::new();
                params_in(asked, &mut params);
                let params = params.into_iter().unique();
                let only_for = params.filter_map(|id| {
                    let value = found.values.get(&id)?;
                    Some((
                        id,
                        match value {
                            Arg::Type(ty) => Arg::Type(found.replace(ty)),
                            Arg::Const(value) => Arg::Const(found.known_const(value)),
                        },
                    ))
                });
                let conditions = header.conditions.iter().map(|condition| Condition {
                    subject: found.replace(&condition.subject),
                    bound: condition.bound,
                });
                Some(Applying {
                    imple: header.imple,
                    is_blanket: matches!(header.self_type, Ty::Param(_)),
                    only_for: only_for.collect(),
                    conditions: conditions.collect(),
                    doubts: found.doubts.clone(),
                })
            })
            .collect()
    }

    fn header(&self, node: &ImplNode) -> Result<Header, SynParserError> {
        let mut place = Place {
            self_type: None,
            params: &node.generic_params,
        };
        let self_type = self.lower(node.self_type, &place, 0)?;
        place.self_type = Some(&self_type);
        let mut conditions = Vec::new();
        let mut add = |subject: &Ty, bounds: &[Bound]| {
            let bounds = bounds.iter().filter(|of| of.polarity != Polarity::Maybe);
            conditions.extend(bounds.map(|of| Condition {
                subject: subject.clone(),
                bound: of.trait_ref,
            }));
        };
        for param in &node.generic_params {
            if let GenericParamKind::Type { bounds, .. } = &param.kind {
                add(&Ty::Param(type_param(param)?), bounds);
            }
        }
        for predicate in &node.where_predicates {
            if let WherePredicate::Type(predicate) = predicate {
                add(
                    &self.lower(predicate.subject, &place, 0)?,
                    &predicate.bounds,
                );
            }
        }
        Ok(Header {
            imple: node.id,
            self_type,
            conditions,
        })
    }

    fn def(&self, id: OrdinaryTypeDefId) -> Result<&'a TypeDefNode, SynParserError> {
        let node = self.defs.get(&id).copied();
        node.ok_or_else(|| SynParserError::InternalState(format!("{id} is not in the graph")))
    }

    /// The type written as `id` in `place`.
    fn lower(
        &self,
        id: OrdinaryTypeUseId,
        place: &Place<'_>,
        aliases: usize,
    ) -> Result<Ty, SynParserError> {
        let any = AnyTypeId::from(id);
        let node = self.types.get(&any).ok_or_else(|| {
            SynParserError::InternalState(format!("type {any} is not in the graph"))
        })?;
        let lower = |id| self.lower(id, place, aliases);
        let boxed = |id| lower(id).map(Box::new);
        Ok(match node {
            TypeNode::Named(node) => {
                let source = OrdinaryTypeSourceId::from(node.id());
                if node.path == ["Self"]
                    && let Some(own) = place.self_type
                {
                    return Ok(own.clone());
                }
                let Some(target) = self.targets.get(&source) else {
                    return Ok(match self.causes.get(&source) {
                        Some(Cause::Builtin) => Ty::Builtin(node.path.join("::")),
                        Some(Cause::OtherCrate(_)) => Ty::Outside {
                            id: any,
                            path: node.path.clone(),
                            args: self.outside_args(&node.args, place, aliases)?,
                        },
                        _ => Ty::Open(any),
                    });
                };
                match *target {
                    OrdinaryTypeTargetId::GenericParam(id) => Ty::Param(id),
                    OrdinaryTypeTargetId::AssocType(_) => Ty::Open(any),
                    OrdinaryTypeTargetId::TypeAlias(alias) => {
                        let TypeDefNode::TypeAlias(def) = self.def(alias.into())? else {
                            return Err(internal(format!("{alias} is not a type alias")));
                        };
                        if aliases == MAX_ALIASES {
                            return Err(internal(format!(
                                "{alias} leads through too many aliases"
                            )));
                        }
                        let params = &def.generic_params;
                        let args = self.args(any, params, &node.args, place, aliases)?;
                        let inner = Place {
                            self_type: None,
                            params,
                        };
                        let of_alias = self.lower(def.type_id, &inner, aliases + 1)?;
                        let args = of_params(params, args);
                        rebuild(&of_alias, &|id| args.get(&id).cloned())
                    }
                    OrdinaryTypeTargetId::Struct(id) => {
                        self.item(any, id.into(), &node.args, place, aliases)?
                    }
                    OrdinaryTypeTargetId::Enum(id) => {
                        self.item(any, id.into(), &node.args, place, aliases)?
                    }
                    OrdinaryTypeTargetId::Union(id) => {
                        self.item(any, id.into(), &node.args, place, aliases)?
                    }
                }
            }
            TypeNode::Paren(node) => lower(node.inner)?,
            TypeNode::Reference(node) => Ty::Reference(node.is_mutable, boxed(node.referenced)?),
            TypeNode::RawPointer(node) => Ty::Pointer(node.is_mutable, boxed(node.pointee)?),
            TypeNode::Slice(node) => Ty::Slice(boxed(node.element)?),
            TypeNode::Array(node) => {
                let length = const_named(&node.length, place);
                Ty::Array(boxed(node.element)?, length)
            }
            TypeNode::Tuple(node) => {
                let elements = node.elements.iter().map(|id| lower(*id));
                Ty::Tuple(elements.collect::<Result<_, _>>()?)
            }
            TypeNode::Function(node) => {
                let parameters = node.parameters.iter().map(|id| lower(*id));
                Ty::Function {
                    parameters: parameters.collect::<Result<_, _>>()?,
                    output: match node.return_type {
                        Some(id) => boxed(id)?,
                        None => Box::new(Ty::Tuple(Vec::new())),
                    },
                    is_unsafe: node.is_unsafe,
                    // `extern fn()` is `extern "C" fn()`.
                    abi: node
                        .abi
                        .clone()
                        .or_else(|| node.is_extern.then(|| "C".to_string())),
                }
            }
            TypeNode::Never(_) => Ty::Never,
            TypeNode::TraitObject(node) => {
                let first = node.bounds.first();
                Ty::Object {
                    id: any,
                    of_trait: first
                        .and_then(|of| self.traits.get(&of.trait_ref.into()))
                        .copied(),
                }
            }
            TypeNode::ImplTrait(_)
            | TypeNode::Inferred(_)
            | TypeNode::Macro(_)
            | TypeNode::TraitRef(_) => Ty::Open(any),
        })
    }

    fn item(
        &self,
        any: AnyTypeId,
        id: OrdinaryTypeDefId,
        args: &[SegmentArgs],
        place: &Place<'_>,
        aliases: usize,
    ) -> Result<Ty, SynParserError> {
        let params = params_of(self.def(id)?);
        Ok(Ty::Item(id, self.args(any, params, args, place, aliases)?))
    }

    /// An argument for each of `params` but the lifetimes. `any` is the type that has them.
    fn args(
        &self,
        any: AnyTypeId,
        params: &[GenericParamNode],
        written: &[SegmentArgs],
        place: &Place<'_>,
        aliases: usize,
    ) -> Result<Vec<Arg>, SynParserError> {
        let mut written =
            angle(written).filter(|arg| matches!(arg, GenericArg::Type(_) | GenericArg::Const(_)));
        let mut known = HashMap::new();
        let mut args = Vec::new();
        for param in params {
            let arg = match (&param.kind, written.next()) {
                (GenericParamKind::Lifetime { .. }, _) => continue,
                (GenericParamKind::Type { .. }, Some(GenericArg::Type(id))) => {
                    Arg::Type(self.lower(*id, place, aliases)?)
                }
                (GenericParamKind::Const { .. }, Some(GenericArg::Type(id))) => {
                    Arg::Const(match self.types.get(&AnyTypeId::from(*id)) {
                        Some(TypeNode::Named(node)) => const_named(&node.path.join("::"), place),
                        _ => return Err(internal(format!("{any} has a type for a constant"))),
                    })
                }
                (GenericParamKind::Const { .. }, Some(GenericArg::Const(text))) => {
                    Arg::Const(const_named(text, place))
                }
                (
                    GenericParamKind::Type {
                        default: Some(id), ..
                    },
                    None,
                ) => {
                    // `struct Lamp<T, U = Vec<T>>`
                    let own = Place {
                        self_type: None,
                        params,
                    };
                    let default = self.lower(*id, &own, aliases)?;
                    Arg::Type(rebuild(&default, &|id| known.get(&id).cloned()))
                }
                (
                    GenericParamKind::Const {
                        default: Some(text),
                        ..
                    },
                    None,
                ) => Arg::Const(Const::Written(text.clone())),
                // rustc refuses these: too few arguments, or one of the wrong kind.
                (GenericParamKind::Type { .. } | GenericParamKind::Const { .. }, _) => {
                    Arg::Type(Ty::Open(any))
                }
            };
            known.insert(param.id, arg.clone());
            args.push(arg);
        }
        Ok(args)
    }

    fn outside_args(
        &self,
        written: &[SegmentArgs],
        place: &Place<'_>,
        aliases: usize,
    ) -> Result<Vec<Arg>, SynParserError> {
        let args = angle(written).filter_map(|arg| match arg {
            GenericArg::Type(id) => {
                let source = AnyTypeId::from(*id);
                if let Some(TypeNode::Named(node)) = self.types.get(&source)
                    && let [name] = &node.path[..]
                    && let found @ Const::Param(_) = const_named(name, place)
                {
                    return Some(Ok(Arg::Const(found)));
                }
                Some(self.lower(*id, place, aliases).map(Arg::Type))
            }
            GenericArg::Const(text) => Some(Ok(Arg::Const(const_named(text, place)))),
            GenericArg::Lifetime(_) | GenericArg::Assoc { .. } => None,
        });
        args.collect()
    }
}

/// What the parameters of an impl and of the asked type stand for.
#[derive(Default)]
struct Bindings {
    values: HashMap<GenericParamNodeId, Arg>,
    doubts: Vec<Doubt>,
}

impl Bindings {
    /// Makes `a` and `b` equal. `false` if they can never be.
    fn unify(&mut self, a: &Ty, b: &Ty) -> bool {
        let (a, b) = (self.known(a), self.known(b));
        match (&a, &b) {
            (Ty::Param(a), Ty::Param(b)) if a == b => true,
            (Ty::Param(id), other) | (other, Ty::Param(id)) => {
                let id = GenericParamNodeId::from(*id);
                let mut inside = Vec::new();
                params_in(&self.replace(other), &mut inside);
                if inside.contains(&id) {
                    return false;
                }
                self.values.insert(id, Arg::Type(other.clone()));
                true
            }
            (Ty::Open(id), _) | (_, Ty::Open(id)) => self.doubt(Doubt::Type(*id)),
            (Ty::Item(a, own), Ty::Item(b, other)) => a == b && self.unify_args(own, other),
            (Ty::Item(..), Ty::Outside { .. }) | (Ty::Outside { .. }, Ty::Item(..)) => false,
            (
                Ty::Outside {
                    path: a, args: own, ..
                },
                Ty::Outside {
                    path: b,
                    args: other,
                    ..
                },
            ) if a == b && own.len() == other.len() => self.unify_args(own, other),
            (Ty::Outside { id, .. }, _) | (_, Ty::Outside { id, .. }) => {
                self.doubt(Doubt::Type(*id))
            }
            (Ty::Builtin(a), Ty::Builtin(b)) => a == b,
            (Ty::Reference(a, own), Ty::Reference(b, other))
            | (Ty::Pointer(a, own), Ty::Pointer(b, other)) => a == b && self.unify(own, other),
            (Ty::Slice(a), Ty::Slice(b)) => self.unify(a, b),
            (Ty::Array(a, own), Ty::Array(b, other)) => {
                self.unify_consts(own, other) && self.unify(a, b)
            }
            (Ty::Tuple(a), Ty::Tuple(b)) => self.unify_all(a, b),
            (
                Ty::Function {
                    parameters: a,
                    output: own,
                    is_unsafe,
                    abi,
                },
                Ty::Function {
                    parameters: b,
                    output: other,
                    is_unsafe: b_unsafe,
                    abi: b_abi,
                },
            ) => {
                is_unsafe == b_unsafe
                    && abi == b_abi
                    && self.unify_all(a, b)
                    && self.unify(own, other)
            }
            (Ty::Never, Ty::Never) => true,
            (Ty::Object { id, of_trait: a }, Ty::Object { of_trait: b, .. }) => match (a, b) {
                (Some(a), Some(b)) if a != b => false,
                // The arguments and further traits of the two are not compared.
                _ => self.doubt(Doubt::Type(*id)),
            },
            _ => false,
        }
    }

    fn unify_all(&mut self, a: &[Ty], b: &[Ty]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.unify(a, b))
    }

    fn unify_args(&mut self, a: &[Arg], b: &[Arg]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| match (a, b) {
                (Arg::Type(a), Arg::Type(b)) => self.unify(a, b),
                (Arg::Const(a), Arg::Const(b)) => self.unify_consts(a, b),
                (Arg::Type(Ty::Open(id)), _) | (_, Arg::Type(Ty::Open(id))) => {
                    self.doubt(Doubt::Type(*id))
                }
                _ => false,
            })
    }

    fn unify_consts(&mut self, a: &Const, b: &Const) -> bool {
        let (a, b) = (self.known_const(a), self.known_const(b));
        match (&a, &b) {
            (a, b) if a == b => true,
            (Const::Param(id), other) | (other, Const::Param(id)) => {
                self.values.insert(*id, Arg::Const(other.clone()));
                true
            }
            (Const::Written(own), Const::Written(other)) => {
                match (own.parse::<u128>(), other.parse::<u128>()) {
                    (Ok(own), Ok(other)) => own == other,
                    _ => self.doubt(Doubt::Consts(a.clone(), b.clone())),
                }
            }
        }
    }

    fn doubt(&mut self, doubt: Doubt) -> bool {
        if !self.doubts.contains(&doubt) {
            self.doubts.push(doubt);
        }
        true
    }

    /// `ty`, or what is known of it if it is a parameter.
    fn known(&self, ty: &Ty) -> Ty {
        let mut ty = ty;
        while let Ty::Param(id) = ty
            && let Some(Arg::Type(value)) = self.values.get(&(*id).into())
        {
            ty = value;
        }
        ty.clone()
    }

    fn known_const(&self, value: &Const) -> Const {
        let mut value = value;
        while let Const::Param(id) = value
            && let Some(Arg::Const(known)) = self.values.get(id)
        {
            value = known;
        }
        value.clone()
    }

    /// `ty` with everything put in that is known of its parameters.
    fn replace(&self, ty: &Ty) -> Ty {
        rebuild(ty, &|id| match self.values.get(&id)? {
            Arg::Type(ty) => Some(Arg::Type(self.replace(ty))),
            Arg::Const(value) => Some(Arg::Const(self.known_const(value))),
        })
    }
}

/// `ty` with `value_of` in place of its parameters. What is put in is not looked at again.
fn rebuild(ty: &Ty, value_of: &dyn Fn(GenericParamNodeId) -> Option<Arg>) -> Ty {
    let boxed = |ty: &Ty| Box::new(rebuild(ty, value_of));
    let all = |types: &[Ty]| types.iter().map(|ty| rebuild(ty, value_of)).collect();
    let args = |args: &[Arg]| args.iter().map(|arg| rebuild_arg(arg, value_of)).collect();
    match ty {
        Ty::Param(id) => match value_of((*id).into()) {
            Some(Arg::Type(known)) => known,
            _ => ty.clone(),
        },
        Ty::Item(id, own) => Ty::Item(*id, args(own)),
        Ty::Outside {
            id,
            path,
            args: own,
        } => Ty::Outside {
            id: *id,
            path: path.clone(),
            args: args(own),
        },
        Ty::Reference(is_mutable, inner) => Ty::Reference(*is_mutable, boxed(inner)),
        Ty::Pointer(is_mutable, inner) => Ty::Pointer(*is_mutable, boxed(inner)),
        Ty::Slice(inner) => Ty::Slice(boxed(inner)),
        Ty::Array(inner, length) => Ty::Array(boxed(inner), rebuild_const(length, value_of)),
        Ty::Tuple(parts) => Ty::Tuple(all(parts)),
        Ty::Function {
            parameters,
            output,
            is_unsafe,
            abi,
        } => Ty::Function {
            parameters: all(parameters),
            output: boxed(output),
            is_unsafe: *is_unsafe,
            abi: abi.clone(),
        },
        Ty::Builtin(_) | Ty::Never | Ty::Object { .. } | Ty::Open(_) => ty.clone(),
    }
}

fn rebuild_arg(arg: &Arg, value_of: &dyn Fn(GenericParamNodeId) -> Option<Arg>) -> Arg {
    match arg {
        Arg::Type(ty) => Arg::Type(rebuild(ty, value_of)),
        Arg::Const(value) => Arg::Const(rebuild_const(value, value_of)),
    }
}

fn rebuild_const(value: &Const, value_of: &dyn Fn(GenericParamNodeId) -> Option<Arg>) -> Const {
    match value {
        Const::Param(id) => match value_of(*id) {
            Some(Arg::Const(known)) => known,
            _ => value.clone(),
        },
        Const::Written(_) => value.clone(),
    }
}

/// Every parameter that `ty` names.
fn params_in(ty: &Ty, found: &mut Vec<GenericParamNodeId>) {
    fn in_const(value: &Const, found: &mut Vec<GenericParamNodeId>) {
        if let Const::Param(id) = value {
            found.push(*id);
        }
    }
    match ty {
        Ty::Param(id) => found.push((*id).into()),
        Ty::Item(_, args) | Ty::Outside { args, .. } => {
            for arg in args {
                match arg {
                    Arg::Type(ty) => params_in(ty, found),
                    Arg::Const(value) => in_const(value, found),
                }
            }
        }
        Ty::Reference(_, inner) | Ty::Pointer(_, inner) | Ty::Slice(inner) => {
            params_in(inner, found);
        }
        Ty::Array(inner, length) => {
            params_in(inner, found);
            in_const(length, found);
        }
        Ty::Tuple(parts) => parts.iter().for_each(|ty| params_in(ty, found)),
        Ty::Function {
            parameters, output, ..
        } => {
            parameters.iter().for_each(|ty| params_in(ty, found));
            params_in(output, found);
        }
        Ty::Builtin(_) | Ty::Never | Ty::Object { .. } | Ty::Open(_) => {}
    }
}

fn internal(error: impl std::fmt::Display) -> SynParserError {
    SynParserError::InternalState(error.to_string())
}

fn def_id(node: &TypeDefNode) -> OrdinaryTypeDefId {
    match node {
        TypeDefNode::Struct(node) => node.id.into(),
        TypeDefNode::Enum(node) => node.id.into(),
        TypeDefNode::Union(node) => node.id.into(),
        TypeDefNode::TypeAlias(node) => node.id.into(),
    }
}

fn params_of(node: &TypeDefNode) -> &[GenericParamNode] {
    match node {
        TypeDefNode::Struct(node) => &node.generic_params,
        TypeDefNode::Enum(node) => &node.generic_params,
        TypeDefNode::Union(node) => &node.generic_params,
        TypeDefNode::TypeAlias(node) => &node.generic_params,
    }
}

fn type_param(param: &GenericParamNode) -> Result<TypeGenericParamNodeId, SynParserError> {
    TypeGenericParamNodeId::try_refine(param.id, &param.kind).map_err(internal)
}

/// The parameters of an item as its arguments.
fn own_args(params: &[GenericParamNode]) -> Vec<Arg> {
    let args = params.iter().filter_map(|param| match param.kind {
        GenericParamKind::Type { .. } => type_param(param).ok().map(Ty::Param).map(Arg::Type),
        GenericParamKind::Const { .. } => Some(Arg::Const(Const::Param(param.id))),
        GenericParamKind::Lifetime { .. } => None,
    });
    args.collect()
}

fn of_params(params: &[GenericParamNode], args: Vec<Arg>) -> HashMap<GenericParamNodeId, Arg> {
    let params = params.iter();
    let params = params.filter(|param| !matches!(param.kind, GenericParamKind::Lifetime { .. }));
    params.map(|param| param.id).zip(args).collect()
}

fn angle(args: &[SegmentArgs]) -> impl Iterator<Item = &GenericArg> {
    args.iter().flat_map(|of| match &of.args {
        GenericArgs::Angle(args) => &args[..],
        GenericArgs::Fn { .. } => &[],
    })
}

/// The constant written as `text`: a parameter of the item, or else what is written.
fn const_named(text: &str, place: &Place<'_>) -> Const {
    let mut params = place.params.iter();
    let found = params
        .find(|param| matches!(&param.kind, GenericParamKind::Const { name, .. } if name == text));
    match found {
        Some(param) => Const::Param(param.id),
        None => Const::Written(text.to_string()),
    }
}

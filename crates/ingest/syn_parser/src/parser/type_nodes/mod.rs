//! Typed structural nodes for the type graph.
//!
//! This module is the type-graph analogue of [`crate::parser::nodes`]. The structs here are what a type of
//! each kind says. A node is a [`SyntaxNode`]: such a payload, the scope whose names it sees, and the ID
//! computed from both. The erased [`TypeNode`] enum is only a sum over already typed nodes, not the place
//! where structural membership is proven.
//!
//! Every field of a payload is part of the ID. After adding one, pin the new IDs in
//! `visitor/type_id_tests.rs`; databases have to be made again.

mod encoding;

pub use crate::parser::nodes::{SyntaxNode, TypeSyntax};
pub use encoding::{Encoder, TypeEncoding};

use crate::parser::nodes::AnyTypeId;
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use serde::{Deserialize, Serialize};
use syn_parser_macros::TypeEncoding;
use thiserror::Error;

/// Erased structural type node.
///
/// Each variant contains a typed node whose `id` already proves membership in
/// that structural type class. Use this enum only at boundaries that need to
/// store or iterate over all structural type nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TypeNode {
    Named(SyntaxNode<NamedType>),
    Reference(SyntaxNode<ReferenceType>),
    Slice(SyntaxNode<SliceType>),
    Array(SyntaxNode<ArrayType>),
    Tuple(SyntaxNode<TupleType>),
    Function(SyntaxNode<FunctionType>),
    Never(SyntaxNode<NeverType>),
    Inferred(SyntaxNode<InferredType>),
    RawPointer(SyntaxNode<RawPointerType>),
    TraitObject(SyntaxNode<TraitObjectType>),
    ImplTrait(SyntaxNode<ImplTraitType>),
    TraitBound(SyntaxNode<TraitBoundType>),
    Paren(SyntaxNode<ParenType>),
    Macro(SyntaxNode<MacroType>),
}

impl TypeNode {
    #[inline]
    pub fn id(&self) -> AnyTypeId {
        match self {
            Self::Named(node) => node.id().into(),
            Self::Reference(node) => node.id().into(),
            Self::Slice(node) => node.id().into(),
            Self::Array(node) => node.id().into(),
            Self::Tuple(node) => node.id().into(),
            Self::Function(node) => node.id().into(),
            Self::Never(node) => node.id().into(),
            Self::Inferred(node) => node.id().into(),
            Self::RawPointer(node) => node.id().into(),
            Self::TraitObject(node) => node.id().into(),
            Self::ImplTrait(node) => node.id().into(),
            Self::TraitBound(node) => node.id().into(),
            Self::Paren(node) => node.id().into(),
            Self::Macro(node) => node.id().into(),
        }
    }

    pub fn child_type_ids(&self) -> ChildTypeIds<'_> {
        match self {
            Self::Named(node) => {
                ChildTypeIds::named(node.qualified_self, node.qualified_trait, &node.arguments)
            }
            Self::Reference(node) => ChildTypeIds::single_ordinary(node.referenced),
            Self::Slice(node) => ChildTypeIds::single_ordinary(node.element),
            Self::Array(node) => ChildTypeIds::single_ordinary(node.element),
            Self::Tuple(node) => ChildTypeIds::ordinary_slice(&node.elements),
            Self::Function(node) => ChildTypeIds::function(&node.parameters, node.return_type),
            Self::Never(_) | Self::Inferred(_) | Self::Macro(_) => ChildTypeIds::empty(),
            Self::RawPointer(node) => ChildTypeIds::single_ordinary(node.pointee),
            Self::TraitObject(node) => ChildTypeIds::trait_slice(&node.bounds),
            Self::ImplTrait(node) => ChildTypeIds::trait_slice(&node.bounds),
            Self::TraitBound(node) => ChildTypeIds::ordinary_slice(&node.arguments),
            Self::Paren(node) => ChildTypeIds::single_ordinary(node.inner),
        }
    }
}

/// Iterator over child type IDs widened to the type-graph vertex umbrella.
///
/// Typed type-node payloads keep the narrow family proven by each syntactic
/// position. This iterator is the explicit traversal boundary where those
/// families widen into `AnyTypeId`.
pub enum ChildTypeIds<'a> {
    Empty,
    SingleOrdinary(Option<OrdinaryTypeUseId>),
    Named {
        qualified_self: Option<OrdinaryTypeUseId>,
        qualified_trait: Option<TraitTypeUseId>,
        arguments: &'a [OrdinaryTypeUseId],
        index: usize,
    },
    OrdinarySlice {
        ids: &'a [OrdinaryTypeUseId],
        index: usize,
    },
    TraitSlice {
        ids: &'a [TraitTypeUseId],
        index: usize,
    },
    Function {
        parameters: &'a [OrdinaryTypeUseId],
        index: usize,
        return_type: Option<OrdinaryTypeUseId>,
    },
}

impl<'a> ChildTypeIds<'a> {
    #[inline]
    fn empty() -> Self {
        Self::Empty
    }

    #[inline]
    fn single_ordinary(id: OrdinaryTypeUseId) -> Self {
        Self::SingleOrdinary(Some(id))
    }

    #[inline]
    fn named(
        qualified_self: Option<OrdinaryTypeUseId>,
        qualified_trait: Option<TraitTypeUseId>,
        arguments: &'a [OrdinaryTypeUseId],
    ) -> Self {
        Self::Named {
            qualified_self,
            qualified_trait,
            arguments,
            index: 0,
        }
    }

    #[inline]
    fn ordinary_slice(ids: &'a [OrdinaryTypeUseId]) -> Self {
        Self::OrdinarySlice { ids, index: 0 }
    }

    #[inline]
    fn trait_slice(ids: &'a [TraitTypeUseId]) -> Self {
        Self::TraitSlice { ids, index: 0 }
    }

    #[inline]
    fn function(
        parameters: &'a [OrdinaryTypeUseId],
        return_type: Option<OrdinaryTypeUseId>,
    ) -> Self {
        Self::Function {
            parameters,
            index: 0,
            return_type,
        }
    }
}

impl Iterator for ChildTypeIds<'_> {
    type Item = AnyTypeId;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Empty => None,
            Self::SingleOrdinary(id) => id.take().map(AnyTypeId::from),
            Self::Named {
                qualified_self,
                qualified_trait,
                arguments,
                index,
            } => {
                if let Some(id) = qualified_self.take() {
                    return Some(id.into());
                }
                if let Some(id) = qualified_trait.take() {
                    return Some(id.into());
                }
                let id = arguments.get(*index).copied()?;
                *index += 1;
                Some(id.into())
            }
            Self::OrdinarySlice { ids, index } => {
                let id = ids.get(*index).copied()?;
                *index += 1;
                Some(id.into())
            }
            Self::TraitSlice { ids, index } => {
                let id = ids.get(*index).copied()?;
                *index += 1;
                Some(id.into())
            }
            Self::Function {
                parameters,
                index,
                return_type,
            } => {
                if let Some(id) = parameters.get(*index).copied() {
                    *index += 1;
                    Some(id.into())
                } else {
                    return_type.take().map(AnyTypeId::from)
                }
            }
        }
    }
}

macro_rules! impl_type_node_from {
    ($Syntax:ty, $Variant:ident) => {
        impl From<SyntaxNode<$Syntax>> for TypeNode {
            #[inline]
            fn from(node: SyntaxNode<$Syntax>) -> Self {
                Self::$Variant(node)
            }
        }
    };
}

/// Named type syntax, such as `Foo`, `crate::m::Foo`, or `<T as Trait>::Assoc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct NamedType {
    pub path: Vec<String>,
    pub is_fully_qualified: bool,
    pub qualified_self: Option<OrdinaryTypeUseId>,
    pub qualified_trait: Option<TraitTypeUseId>,
    pub arguments: Vec<OrdinaryTypeUseId>,
}

impl_type_node_from!(NamedType, Named);

/// Reference type syntax, such as `&T` or `&'a mut T`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ReferenceType {
    pub lifetime: Option<String>,
    pub is_mutable: bool,
    pub referenced: OrdinaryTypeUseId,
}

impl_type_node_from!(ReferenceType, Reference);

/// Slice type syntax, such as `[T]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct SliceType {
    pub element: OrdinaryTypeUseId,
}

impl_type_node_from!(SliceType, Slice);

/// Array type syntax, such as `[T; N]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ArrayType {
    pub element: OrdinaryTypeUseId,
    pub size: Option<String>,
}

impl_type_node_from!(ArrayType, Array);

/// Tuple type syntax, such as `(A, B)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TupleType {
    pub elements: Vec<OrdinaryTypeUseId>,
}

impl_type_node_from!(TupleType, Tuple);

/// Function pointer type syntax, such as `unsafe extern "C" fn(A) -> B`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct FunctionType {
    pub parameters: Vec<OrdinaryTypeUseId>,
    pub return_type: Option<OrdinaryTypeUseId>,
    pub is_unsafe: bool,
    pub is_extern: bool,
    pub abi: Option<String>,
}

impl_type_node_from!(FunctionType, Function);

/// Never type syntax, `!`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct NeverType;

impl_type_node_from!(NeverType, Never);

/// Inferred type syntax, `_`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct InferredType;

impl_type_node_from!(InferredType, Inferred);

/// Raw pointer type syntax, such as `*const T` or `*mut T`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct RawPointerType {
    pub is_mutable: bool,
    pub pointee: OrdinaryTypeUseId,
}

impl_type_node_from!(RawPointerType, RawPointer);

/// Trait object syntax, such as `dyn Display + Send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TraitObjectType {
    pub dyn_token: bool,
    pub bounds: Vec<TraitTypeUseId>,
}

impl_type_node_from!(TraitObjectType, TraitObject);

/// `impl Trait` type syntax.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ImplTraitType {
    pub bounds: Vec<TraitTypeUseId>,
}

impl_type_node_from!(ImplTraitType, ImplTrait);

/// Trait-bound type syntax, such as `Display` in `T: Display`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TraitBoundType {
    pub path: Vec<String>,
    pub is_fully_qualified: bool,
    pub arguments: Vec<OrdinaryTypeUseId>,
}

impl_type_node_from!(TraitBoundType, TraitBound);

/// Parenthesized type syntax, such as `(T)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ParenType {
    pub inner: OrdinaryTypeUseId,
}

impl_type_node_from!(ParenType, Paren);

/// Macro type syntax.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct MacroType {
    pub name: String,
    pub tokens: String,
}

impl_type_node_from!(MacroType, Macro);

/// Two nodes with one ID that say different things.
///
/// The ID covers everything a node says, so only a fault in [`TypeEncoding`] or a collision of SHA-1 leads
/// here. No source is at fault.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("two different types have the ID {}: {first:?} and {second:?}", first.id())]
pub struct TypeConflict {
    pub first: TypeNode,
    pub second: TypeNode,
}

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
mod path;

pub use crate::parser::nodes::{SyntaxNode, TypeSyntax};
pub use encoding::{Encoder, TypeEncoding};
pub use path::{
    Bound, ConstText, GenericArg, LifetimeName, PathPart, PathSegment, QualifiedSelf,
    SegmentArguments, TypePath,
};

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

    /// Calls `visit` for each type directly inside this one, with its kind and place, in the order of the source.
    ///
    /// The place is empty where the kind can occur only once. In a path it is that of
    /// [`TypePath::visit_arguments`], and elsewhere the index in the list.
    pub fn visit_children(
        &self,
        mut visit: impl FnMut(TypeContainmentKind, &[usize], ChildTypeId),
    ) {
        use ChildTypeId::{Ordinary, Trait};
        use TypeContainmentKind as Kind;
        match self {
            Self::Named(node) => {
                if let Some(QualifiedSelf {
                    self_type,
                    trait_ref,
                }) = &node.qualified
                {
                    visit(Kind::QualifiedSelf, &[], Ordinary(*self_type));
                    if let Some(id) = trait_ref {
                        visit(Kind::QualifiedTrait, &[], Trait((*id).into()));
                    }
                }
                visit_path(&node.path, visit);
            }
            Self::Reference(node) => visit(Kind::Referenced, &[], Ordinary(node.referenced)),
            Self::Slice(node) => visit(Kind::Element, &[], Ordinary(node.element)),
            Self::Array(node) => visit(Kind::Element, &[], Ordinary(node.element)),
            Self::Tuple(node) => {
                for (index, id) in node.elements.iter().enumerate() {
                    visit(Kind::Element, &[index], Ordinary(*id));
                }
            }
            Self::Function(node) => {
                for (index, id) in node.parameters.iter().enumerate() {
                    visit(Kind::FunctionParam, &[index], Ordinary(*id));
                }
                if let Some(id) = node.return_type {
                    visit(Kind::FunctionReturn, &[], Ordinary(id));
                }
            }
            Self::Never(_) | Self::Inferred(_) | Self::Macro(_) => {}
            Self::RawPointer(node) => visit(Kind::Pointee, &[], Ordinary(node.pointee)),
            Self::TraitObject(node) => visit_bounds(&node.bounds, visit),
            Self::ImplTrait(node) => visit_bounds(&node.bounds, visit),
            Self::TraitBound(node) => visit_path(&node.path, visit),
            Self::Paren(node) => visit(Kind::Inner, &[], Ordinary(node.inner)),
        }
    }

    pub fn child_type_ids(&self) -> Vec<AnyTypeId> {
        let mut ids = Vec::new();
        self.visit_children(|_, _, id| ids.push(id.into()));
        ids
    }
}

fn visit_bounds(
    bounds: &[TraitTypeUseId],
    mut visit: impl FnMut(TypeContainmentKind, &[usize], ChildTypeId),
) {
    for (index, id) in bounds.iter().enumerate() {
        visit(
            TypeContainmentKind::TraitBound,
            &[index],
            ChildTypeId::Trait(*id),
        );
    }
}

fn visit_path(path: &TypePath, mut visit: impl FnMut(TypeContainmentKind, &[usize], ChildTypeId)) {
    path.visit_arguments(&mut |place, part| {
        if let PathPart::Child(kind, id) = part {
            visit(kind, place, id);
        }
    });
}

/// A type inside another one, with the family that its position gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildTypeId {
    Ordinary(OrdinaryTypeUseId),
    Trait(TraitTypeUseId),
}

impl From<ChildTypeId> for AnyTypeId {
    fn from(id: ChildTypeId) -> Self {
        match id {
            ChildTypeId::Ordinary(id) => id.into(),
            ChildTypeId::Trait(id) => id.into(),
        }
    }
}

macro_rules! containment_kinds {
    ($($(#[$doc:meta])* $Kind:ident),+ $(,)?) => {
        /// What a type inside another one is to it: the `kind` of a `type_contains` row.
        ///
        /// The transform writes it and `ploke-db` reads it, both by this one list.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum TypeContainmentKind {
            $($(#[$doc])* $Kind),+
        }

        impl TypeContainmentKind {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$Kind => stringify!($Kind)),+
                }
            }

            /// The kind with this name, if there is one.
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($Kind) => Some(Self::$Kind),)+
                    _ => None,
                }
            }
        }
    };
}

containment_kinds! {
    Argument,
    /// `A` in `Fn(A) -> B`.
    ParenInput,
    /// `B` in `Fn(A) -> B`.
    ParenOutput,
    /// `T` in `Iterator<Item = T>`.
    AssocType,
    /// `Tr` in `Iterator<Item: Tr>`.
    AssocBound,
    Element,
    Referenced,
    Pointee,
    TraitBound,
    QualifiedSelf,
    QualifiedTrait,
    Inner,
    FunctionParam,
    FunctionReturn,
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
    /// After a qualifier, only what comes after it: `Out` in `<T as Tr>::Out`.
    pub path: TypePath,
    pub qualified: Option<QualifiedSelf>,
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
    pub path: TypePath,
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

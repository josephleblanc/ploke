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
    Bound, Captured, ConstText, GenericArg, LifetimeName, PathSegment, QualifiedSelf,
    SegmentArguments, TypePart, TypePath,
};

use crate::parser::nodes::AnyTypeId;
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use derive_test_helpers::ExpectedData;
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

    /// Calls `visit` for each part of this type that has a place, in the order of the source.
    ///
    /// The place is empty for a type of which there can be only one. In a path it is that of
    /// [`TypePath::visit_arguments`], and elsewhere the index in the list.
    pub fn visit_parts<'a>(&'a self, visit: &mut impl FnMut(&[usize], TypePart<'a>)) {
        use ChildTypeId::{Ordinary, Trait};
        use TypeContainmentKind as Kind;
        let child = |kind, id: OrdinaryTypeUseId| TypePart::Child(kind, Ordinary(id));
        let mut bounds = |bounds: &'a [Bound]| {
            path::visit_bounds(bounds, Kind::TraitBound, 0, &mut Vec::new(), visit);
        };
        match self {
            Self::Named(node) => {
                if let Some(QualifiedSelf {
                    self_type,
                    trait_ref,
                }) = &node.qualified
                {
                    visit(&[], child(Kind::QualifiedSelf, *self_type));
                    if let Some(id) = trait_ref {
                        let id = Trait((*id).into());
                        visit(&[], TypePart::Child(Kind::QualifiedTrait, id));
                    }
                }
                node.path.visit_arguments(visit);
            }
            Self::Reference(node) => visit(&[], child(Kind::Referenced, node.referenced)),
            Self::Slice(node) => visit(&[], child(Kind::Element, node.element)),
            Self::Array(node) => visit(&[], child(Kind::Element, node.element)),
            Self::Tuple(node) => {
                for (index, id) in node.elements.iter().enumerate() {
                    visit(&[index], child(Kind::Element, *id));
                }
            }
            Self::Function(node) => {
                for (index, FnPtrParam { name, ty }) in node.parameters.iter().enumerate() {
                    if let Some(name) = name {
                        visit(&[index], TypePart::ParamName(name));
                    }
                    visit(&[index], child(Kind::FunctionParam, *ty));
                }
                if let Some(Variadic { name }) = &node.variadic {
                    visit(
                        &[node.parameters.len()],
                        TypePart::Variadic(name.as_deref()),
                    );
                }
                if let Some(id) = node.return_type {
                    visit(&[], child(Kind::FunctionReturn, id));
                }
            }
            Self::Never(_) | Self::Inferred(_) | Self::Macro(_) => {}
            Self::RawPointer(node) => visit(&[], child(Kind::Pointee, node.pointee)),
            Self::TraitObject(node) => bounds(&node.bounds),
            Self::ImplTrait(node) => bounds(&node.bounds),
            Self::TraitBound(node) => node.path.visit_arguments(visit),
            Self::Paren(node) => visit(&[], child(Kind::Inner, node.inner)),
        }
    }

    /// The types directly inside this one.
    pub fn children(&self) -> Vec<ChildTypeId> {
        let mut children = Vec::new();
        self.visit_parts(&mut |_, part| {
            if let TypePart::Child(_, id) = part {
                children.push(id);
            }
        });
        children
    }

    pub fn child_type_ids(&self) -> Vec<AnyTypeId> {
        self.children().into_iter().map(AnyTypeId::from).collect()
    }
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
    pub length: ConstText,
}

impl_type_node_from!(ArrayType, Array);

/// Tuple type syntax, such as `(A, B)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TupleType {
    pub elements: Vec<OrdinaryTypeUseId>,
}

impl_type_node_from!(TupleType, Tuple);

/// Function pointer type syntax, such as `for<'a> unsafe extern "C" fn(a: &'a A, ...) -> B`.
///
/// The names and the binder are kept, as `rustc` does in its HIR. For its type checker they do not matter:
/// `fn(a: u8)`, `fn(b: u8)` and `fn(u8)` are one type there, and three nodes here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct FunctionType {
    pub binder: Vec<LifetimeName>,
    pub is_unsafe: bool,
    pub abi: Abi,
    pub parameters: Vec<FnPtrParam>,
    pub variadic: Option<Variadic>,
    pub return_type: Option<OrdinaryTypeUseId>,
}

impl_type_node_from!(FunctionType, Function);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub enum Abi {
    Rust,
    /// `extern` alone, which means `extern "C"`.
    ExternDefault,
    Named(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct FnPtrParam {
    /// Also `_`.
    pub name: Option<String>,
    pub ty: OrdinaryTypeUseId,
}

/// The `...` of `fn(u8, ...)` or `fn(u8, rest: ...)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding, ExpectedData)]
pub struct Variadic {
    pub name: Option<String>,
}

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
    pub bounds: Vec<Bound>,
}

impl_type_node_from!(TraitObjectType, TraitObject);

/// `impl Trait` type syntax.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ImplTraitType {
    pub bounds: Vec<Bound>,
}

impl_type_node_from!(ImplTraitType, ImplTrait);

/// Trait-bound type syntax, such as `Display` in `T: Display`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TraitBoundType {
    /// `(Tr)`
    pub is_paren: bool,
    /// `~const Tr`
    pub is_tilde_const: bool,
    /// `?Sized`
    pub is_maybe: bool,
    /// `'a` in `for<'a> Tr<'a>`. An empty `for<>` is left out.
    pub binder: Vec<LifetimeName>,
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
    pub brackets: MacroBrackets,
    /// What is in the brackets.
    pub tokens: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub enum MacroBrackets {
    /// `m!(..)`
    Paren,
    /// `m!{..}`
    Brace,
    /// `m![..]`
    Bracket,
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

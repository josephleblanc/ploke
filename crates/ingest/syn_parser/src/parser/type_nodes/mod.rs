//! The types of the type graph, as written in the source.
//!
//! Each kind of type has a struct with its content, such as [`NamedType`]. The node, such as [`NamedTypeNode`], is that
//! content with the ID made from it. Only [`TypeNodeOf`] makes IDs, so an ID always belongs to its kind and its content.

use crate::parser::nodes::{
    AnyTypeId, ArrayTypeId, FunctionTypeId, ImplTraitTypeId, InferredTypeId, MacroTypeId,
    NamedTypeId, NeverTypeId, ParenTypeId, RawPointerTypeId, ReferenceTypeId, SliceTypeId,
    TraitBoundTypeId, TraitObjectTypeId, TupleTypeId, TypeNodeOf, TypeShape, WritePart,
};
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use ploke_core::TypeIdInput;
use serde::{Deserialize, Serialize};

/// Defines the content of each kind of type and [`TypeNode`], the sum of them.
///
/// The macro writes every field into the ID, in the order given here, so a new field cannot be forgotten there.
/// The number is the kind in the ID: the compiler refuses one that is used twice. Never reuse the number of a kind that
/// was removed.
macro_rules! type_shapes {
    ($(
        $(#[$doc:meta])*
        $Variant:ident = $tag:literal, $Node:ident, $Id:ident,
        struct $Shape:ident { $($(#[$about:meta])* $field:ident: $Type:ty,)* }
    )+) => {
        #[repr(u8)]
        enum Tag {
            $($Variant = $tag,)+
        }

        $(
            $(#[$doc])*
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            pub struct $Shape {
                $($(#[$about])* pub $field: $Type,)*
            }

            pub type $Node = TypeNodeOf<$Shape>;

            impl TypeShape for $Shape {
                type Id = $Id;

                const TAG: u8 = Tag::$Variant as u8;

                fn write(&self, _out: &mut TypeIdInput) {
                    let Self { $($field,)* } = self;
                    $($field.write_part(_out);)*
                }
            }

            impl From<$Node> for TypeNode {
                fn from(node: $Node) -> Self {
                    Self::$Variant(node)
                }
            }
        )+

        /// Any type of the type graph.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub enum TypeNode {
            $($Variant($Node),)+
        }

        impl TypeNode {
            pub fn id(&self) -> AnyTypeId {
                match self {
                    $(Self::$Variant(node) => node.id().into(),)+
                }
            }
        }
    };
}

type_shapes! {
    /// `Foo`, `crate::m::Foo`, or `<T as Trait>::Assoc`.
    Named = 1, NamedTypeNode, NamedTypeId,
    struct NamedType {
        path: Vec<String>,
        is_fully_qualified: bool,
        qualified_self: Option<OrdinaryTypeUseId>,
        qualified_trait: Option<TraitTypeUseId>,
        arguments: Vec<OrdinaryTypeUseId>,
    }

    /// `&T` or `&'a mut T`.
    Reference = 2, ReferenceTypeNode, ReferenceTypeId,
    struct ReferenceType {
        lifetime: Option<String>,
        is_mutable: bool,
        referenced: OrdinaryTypeUseId,
    }

    /// `[T]`.
    Slice = 3, SliceTypeNode, SliceTypeId,
    struct SliceType {
        element: OrdinaryTypeUseId,
    }

    /// `[T; N]`.
    Array = 4, ArrayTypeNode, ArrayTypeId,
    struct ArrayType {
        element: OrdinaryTypeUseId,
        size: Option<String>,
    }

    /// `(A, B)`.
    Tuple = 5, TupleTypeNode, TupleTypeId,
    struct TupleType {
        elements: Vec<OrdinaryTypeUseId>,
    }

    /// `unsafe extern "C" fn(A) -> B`.
    Function = 6, FunctionTypeNode, FunctionTypeId,
    struct FunctionType {
        parameters: Vec<OrdinaryTypeUseId>,
        return_type: Option<OrdinaryTypeUseId>,
        is_unsafe: bool,
        is_extern: bool,
        abi: Option<String>,
    }

    /// `!`.
    Never = 7, NeverTypeNode, NeverTypeId,
    struct NeverType {}

    /// `_`.
    Inferred = 8, InferredTypeNode, InferredTypeId,
    struct InferredType {}

    /// `*const T` or `*mut T`.
    RawPointer = 9, RawPointerTypeNode, RawPointerTypeId,
    struct RawPointerType {
        is_mutable: bool,
        pointee: OrdinaryTypeUseId,
    }

    /// `dyn Display + Send`.
    TraitObject = 10, TraitObjectTypeNode, TraitObjectTypeId,
    struct TraitObjectType {
        dyn_token: bool,
        bounds: Vec<TraitTypeUseId>,
    }

    /// `impl Display + Send`.
    ImplTrait = 11, ImplTraitTypeNode, ImplTraitTypeId,
    struct ImplTraitType {
        bounds: Vec<TraitTypeUseId>,
    }

    /// `Display` in `T: Display`.
    TraitBound = 12, TraitBoundTypeNode, TraitBoundTypeId,
    struct TraitBoundType {
        path: Vec<String>,
        is_fully_qualified: bool,
        arguments: Vec<OrdinaryTypeUseId>,
    }

    /// `(T)`.
    Paren = 13, ParenTypeNode, ParenTypeId,
    struct ParenType {
        inner: OrdinaryTypeUseId,
    }

    /// `name!(tokens)` in the place of a type.
    Macro = 14, MacroTypeNode, MacroTypeId,
    struct MacroType {
        name: String,
        tokens: String,
    }
}

impl TypeNode {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::nodes::TypePlace;
    use ploke_core::{IdTrait, NodeId, PackagePath};
    use std::path::Path;
    use uuid::Uuid;

    fn node<S: TypeShape>(shape: S) -> TypeNodeOf<S> {
        let place = TypePlace {
            crate_namespace: Uuid::nil(),
            file: &PackagePath::new(Path::new("/p"), Path::new("/p/src/lib.rs")).unwrap(),
            owner: NodeId::Synthetic(Uuid::nil()),
        };
        TypeNodeOf::new(shape, &place)
    }

    #[test]
    fn erased_type_node_projects_refined_id() {
        let named = node(NamedType {
            path: vec!["Example".into()],
            is_fully_qualified: false,
            qualified_self: None,
            qualified_trait: None,
            arguments: Vec::new(),
        });
        let id = named.id();

        assert_eq!(TypeNode::from(named).id(), AnyTypeId::from(id));
    }

    /// If this fails, stored types no longer match newly parsed ones. Change the number in `TypeIdInput` if that is
    /// meant, so that no old ID can come up again for something else.
    #[test]
    fn ids_stay_the_same() {
        let never = node(NeverType {}).id();
        let array = node(ArrayType {
            element: never.into(),
            size: Some("3".into()),
        });
        assert_eq!(
            never.uuid().to_string(),
            "cc10e1c1-954d-5822-879f-059bea65e7e0"
        );
        assert_eq!(
            array.id().uuid().to_string(),
            "f8807afc-ec73-5192-adf5-41a15e66aa38"
        );
    }
}

//! The type node, and the IDs of the kinds of type nodes.
//!
//! These IDs play the same role for the type graph that `FunctionNodeId`, `StructNodeId`, and related
//! typed node IDs play for the node graph: they let later code express admissible source kinds at the
//! type level instead of relying on conventions over a bare `TypeId`.
//!
//! An ID is computed from the finished payload, by [`SyntaxNode::new`] and nowhere else. So an ID has the
//! kind of its payload, and what the payload says is what the ID stands for.

use super::{AnyTypeId, TypeScopeId};
use crate::parser::type_nodes::{
    ArrayType, Encoder, FunctionType, ImplTraitType, InferredType, MacroType, NamedType, NeverType,
    ParenType, RawPointerType, ReferenceType, SliceType, TraitBoundType, TraitObjectType,
    TupleType, TypeEncoding,
};
use ploke_core::{IdTrait, TypeId};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::ops::Deref;
use uuid::Uuid;

pub(in crate::parser) trait StructuralTypeId:
    Copy + fmt::Debug + std::hash::Hash + Eq + Ord + Serialize + for<'a> Deserialize<'a> + Send + Sync
{
    fn base_id(self) -> TypeId;

    fn uuid(self) -> uuid::Uuid {
        self.base_id().uuid()
    }
}

/// The hash of a payload in its scope. Only [`SyntaxNode::new`] makes one, and an ID needs one.
pub struct SyntaxHash(Uuid);

/// The ID of one kind of type node.
pub trait FromSyntaxHash {
    fn from_hash(hash: SyntaxHash) -> Self;
}

mod sealed {
    pub trait Sealed {}
}

/// What a type node of one kind says, such as the element of a slice. Implemented for the payloads in
/// `type_nodes`, each next to its ID below.
pub trait TypeSyntax:
    TypeEncoding + fmt::Debug + Clone + Eq + Serialize + DeserializeOwned + sealed::Sealed
{
    /// Part of what is hashed.
    const KIND: &'static str;
    type Id: Copy
        + fmt::Debug
        + fmt::Display
        + Eq
        + Serialize
        + DeserializeOwned
        + Into<AnyTypeId>
        + FromSyntaxHash;
}

/// One written type in one naming scope. Reads as its payload: `node.element`.
///
/// The fields cannot be changed, since the ID stands for all of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyntaxNode<S: TypeSyntax> {
    id: S::Id,
    scope: TypeScopeId,
    syntax: S,
}

impl<S: TypeSyntax> SyntaxNode<S> {
    pub(in crate::parser) fn new(scope: TypeScopeId, syntax: S) -> Self {
        let mut encoder = Encoder::new(scope.base_id().uuid(), S::KIND);
        syntax.encode(&mut encoder);
        Self {
            id: S::Id::from_hash(SyntaxHash(encoder.finish())),
            scope,
            syntax,
        }
    }

    #[inline]
    pub fn id(&self) -> S::Id {
        self.id
    }

    /// The item whose names the type sees.
    #[inline]
    pub fn scope(&self) -> TypeScopeId {
        self.scope
    }

    /// A node that says something else than its ID, as if two payloads had the same hash.
    #[cfg(test)]
    pub(in crate::parser) fn with_wrong_syntax(&self, syntax: S) -> Self {
        Self {
            syntax,
            ..self.clone()
        }
    }
}

impl<S: TypeSyntax> Deref for SyntaxNode<S> {
    type Target = S;

    #[inline]
    fn deref(&self) -> &S {
        &self.syntax
    }
}

/// Computes the ID again, so that a stored node cannot bring one that its payload does not have.
impl<'de, S: TypeSyntax> Deserialize<'de> for SyntaxNode<S> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename = "SyntaxNode", bound = "")]
        struct Stored<S: TypeSyntax> {
            id: S::Id,
            scope: TypeScopeId,
            syntax: S,
        }

        let stored = Stored::<S>::deserialize(deserializer)?;
        let node = Self::new(stored.scope, stored.syntax);
        if node.id != stored.id {
            return Err(D::Error::custom(format_args!(
                "the stored type node {} has the content of {}",
                stored.id, node.id
            )));
        }
        Ok(node)
    }
}

macro_rules! define_type_id {
    ($Name:ident, $Syntax:ident, $kind:literal) => {
        #[doc = concat!("The ID of a [`", stringify!($Syntax), "`].")]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord,
        )]
        pub struct $Name(TypeId);

        impl sealed::Sealed for $Syntax {}

        impl TypeSyntax for $Syntax {
            const KIND: &'static str = $kind;
            type Id = $Name;
        }

        impl FromSyntaxHash for $Name {
            #[inline]
            fn from_hash(hash: SyntaxHash) -> Self {
                Self(TypeId::Synthetic(hash.0))
            }
        }

        impl TypeEncoding for $Name {
            fn encode(&self, encoder: &mut Encoder) {
                self.0.uuid().encode(encoder);
            }
        }

        impl StructuralTypeId for $Name {
            #[inline]
            fn base_id(self) -> TypeId {
                self.0
            }
        }

        impl IdTrait for $Name {
            #[inline]
            fn uuid(&self) -> uuid::Uuid {
                self.0.uuid()
            }

            #[inline]
            fn is_resolved(&self) -> bool {
                self.0.is_resolved()
            }

            #[inline]
            fn is_synthetic(&self) -> bool {
                self.0.is_synthetic()
            }
        }

        impl super::ToCozoUuid for $Name {
            #[inline]
            fn to_cozo_uuid(self) -> cozo::DataValue {
                cozo::DataValue::Uuid(cozo::UuidWrapper(self.uuid()))
            }
        }

        impl fmt::Display for $Name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($Name), self.0)
            }
        }
    };
}

// The text is hashed: changing one changes the IDs of that kind.
define_type_id!(NamedTypeId, NamedType, "Named");
define_type_id!(ReferenceTypeId, ReferenceType, "Reference");
define_type_id!(SliceTypeId, SliceType, "Slice");
define_type_id!(ArrayTypeId, ArrayType, "Array");
define_type_id!(TupleTypeId, TupleType, "Tuple");
define_type_id!(FunctionTypeId, FunctionType, "Function");
define_type_id!(NeverTypeId, NeverType, "Never");
define_type_id!(InferredTypeId, InferredType, "Inferred");
define_type_id!(RawPointerTypeId, RawPointerType, "RawPointer");
define_type_id!(TraitObjectTypeId, TraitObjectType, "TraitObject");
define_type_id!(ImplTraitTypeId, ImplTraitType, "ImplTrait");
define_type_id!(TraitBoundTypeId, TraitBoundType, "TraitBound");
define_type_id!(ParenTypeId, ParenType, "Paren");
define_type_id!(MacroTypeId, MacroType, "Macro");

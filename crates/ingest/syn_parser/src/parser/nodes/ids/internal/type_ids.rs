//! Refined structural wrappers over [`TypeId`].
//!
//! These wrappers play the same role for the type graph that `FunctionNodeId`,
//! `StructNodeId`, and related typed node IDs play for the node graph: they
//! let later code express admissible source kinds at the type level instead of
//! relying on conventions over a bare `TypeId`.

use ploke_core::{IdTrait, TypeId};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Only [`super::TypeNodeOf`] can use this: nothing outside of `internal` can name it.
pub(super) mod made {
    use ploke_core::TypeId;

    pub trait FromTypeId: Copy {
        fn from_type_id(id: TypeId) -> Self;
    }
}

pub(in crate::parser) trait StructuralTypeId:
    Copy + fmt::Debug + std::hash::Hash + Eq + Ord + Serialize + for<'a> Deserialize<'a> + Send + Sync
{
    fn base_id(self) -> TypeId;

    fn uuid(self) -> uuid::Uuid {
        self.base_id().uuid()
    }
}

macro_rules! define_structural_type_id {
    ($Name:ident, $Variant:ident) => {
        #[doc = concat!("ID of a [`", stringify!($Variant), "`](crate::parser::type_nodes::TypeNode::", stringify!($Variant), ").")]
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord,
        )]
        pub struct $Name(TypeId);

        impl $Name {
            #[inline]
            pub fn kind_name() -> &'static str {
                stringify!($Name)
            }
        }

        impl made::FromTypeId for $Name {
            #[inline]
            fn from_type_id(id: TypeId) -> Self {
                Self(id)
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

define_structural_type_id!(NamedTypeId, Named);
define_structural_type_id!(ReferenceTypeId, Reference);
define_structural_type_id!(SliceTypeId, Slice);
define_structural_type_id!(ArrayTypeId, Array);
define_structural_type_id!(TupleTypeId, Tuple);
define_structural_type_id!(FunctionTypeId, Function);
define_structural_type_id!(NeverTypeId, Never);
define_structural_type_id!(InferredTypeId, Inferred);
define_structural_type_id!(RawPointerTypeId, RawPointer);
define_structural_type_id!(TraitObjectTypeId, TraitObject);
define_structural_type_id!(ImplTraitTypeId, ImplTrait);
define_structural_type_id!(TraitBoundTypeId, TraitBound);
define_structural_type_id!(ParenTypeId, Paren);
define_structural_type_id!(MacroTypeId, Macro);

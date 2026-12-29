//! Types as written, and the only way to make an ID for one.
//!
//! A [`TypeShape`] is the content of one kind of type. A [`TypeNodeOf`] is that content with the ID made from it, so an
//! ID always belongs to its kind of type, and nothing has to check that later.

use std::ops::Deref;

use ploke_core::{NodeId, PackagePath, TypeId, TypeIdInput};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AnyTypeId;
use super::type_ids::made::FromTypeId;

/// The content of one kind of type.
pub trait TypeShape {
    type Id: FromTypeId + Into<AnyTypeId>;

    /// The number of this kind in the bytes of an ID. Never use a number again for another kind.
    const TAG: u8;

    /// Writes every field. Take `self` apart without `..`, so that a new field does not compile until it is written.
    fn write(&self, out: &mut TypeIdInput);
}

/// Where a type is written. Equal types in the same place are one type.
pub(in crate::parser) struct TypePlace<'a> {
    pub crate_namespace: Uuid,
    pub file: &'a PackagePath,
    pub owner: NodeId,
}

/// A type with its ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(
    serialize = "S: Serialize, S::Id: Serialize",
    deserialize = "S: Deserialize<'de>, S::Id: Deserialize<'de>"
))]
pub struct TypeNodeOf<S: TypeShape> {
    id: S::Id,
    shape: S,
}

impl<S: TypeShape> TypeNodeOf<S> {
    pub(in crate::parser) fn new(shape: S, place: &TypePlace<'_>) -> Self {
        let mut input = TypeIdInput::new(place.crate_namespace, place.file, place.owner, S::TAG);
        shape.write(&mut input);
        let id = S::Id::from_type_id(input.finish());
        Self { id, shape }
    }

    pub fn id(&self) -> S::Id {
        self.id
    }

    /// To take the content apart. Single fields can be read from the node itself.
    pub fn shape(&self) -> &S {
        &self.shape
    }
}

impl<S: TypeShape> Deref for TypeNodeOf<S> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.shape
    }
}

/// Parts of a shape, each written so that where one ends and the next starts cannot be mistaken.
pub(in crate::parser) trait WritePart {
    fn write_part(&self, out: &mut TypeIdInput);
}

impl WritePart for bool {
    fn write_part(&self, out: &mut TypeIdInput) {
        out.flag(*self);
    }
}

impl WritePart for String {
    fn write_part(&self, out: &mut TypeIdInput) {
        out.text(self);
    }
}

impl WritePart for TypeId {
    fn write_part(&self, out: &mut TypeIdInput) {
        out.child(*self);
    }
}

impl<T: WritePart> WritePart for Option<T> {
    fn write_part(&self, out: &mut TypeIdInput) {
        out.flag(self.is_some());
        if let Some(part) = self {
            part.write_part(out);
        }
    }
}

impl<T: WritePart> WritePart for Vec<T> {
    fn write_part(&self, out: &mut TypeIdInput) {
        out.count(self.len());
        self.iter().for_each(|part| part.write_part(out));
    }
}

macro_rules! write_type_ids {
    ($($Id:ty),+) => {
        $(impl WritePart for $Id {
            fn write_part(&self, out: &mut TypeIdInput) {
                super::type_ids::StructuralTypeId::base_id(*self).write_part(out);
            }
        })+
    };
}

write_type_ids!(super::OrdinaryTypeUseId, super::TraitTypeSourceId);

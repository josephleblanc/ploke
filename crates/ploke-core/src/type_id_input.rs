use uuid::Uuid;

use crate::{IdTrait, NodeId, PROJECT_NAMESPACE_UUID, PackagePath, TypeId};

/// The bytes that the ID of a type is made from. This is the only recipe for type IDs.
///
/// Each part is written with its length or from a fixed number of bytes, so two different contents never give the same
/// bytes. `std::hash::Hash` is not used: Rust does not promise that a derived `Hash` stays the same.
///
/// An ID that changes makes stored types unusable until they are indexed again. A change of the recipe needs a new number
/// in [`Self::RECIPE`].
pub struct TypeIdInput(Vec<u8>);

impl TypeIdInput {
    const RECIPE: &'static [u8] = b"ploke-type-id:2";

    /// `owner` is the item, or part of an item, around the type: the same name can mean something else in another one.
    /// `tag` is the number of the kind of type.
    pub fn new(crate_namespace: Uuid, file: &PackagePath, owner: NodeId, tag: u8) -> Self {
        let mut input = Self(Self::RECIPE.to_vec());
        input.0.extend(crate_namespace.as_bytes());
        input.bytes(&file.id_bytes());
        input.0.extend(owner.uuid().as_bytes());
        input.0.push(tag);
        input
    }

    pub fn flag(&mut self, value: bool) {
        self.0.push(value.into());
    }

    /// Written before the parts of a list.
    pub fn count(&mut self, count: usize) {
        let count = u32::try_from(count).expect("source text is shorter than 4 GiB");
        self.0.extend(count.to_le_bytes());
    }

    pub fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    /// A type that this one contains.
    pub fn child(&mut self, id: TypeId) {
        self.0.extend(id.uuid().as_bytes());
    }

    pub fn finish(self) -> TypeId {
        TypeId::Synthetic(Uuid::new_v5(&PROJECT_NAMESPACE_UUID, &self.0))
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.count(bytes.len());
        self.0.extend(bytes);
    }
}

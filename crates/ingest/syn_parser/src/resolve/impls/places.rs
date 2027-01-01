//! What decides which place of a variable a closure takes: `bodies/types/captures.rs`.

use super::{
    ty::{Ty, TypeKey},
    *,
};
use crate::parser::expand::edition_of;
use crate::parser::nodes::Attribute;
use crate::resolve::unresolved::BUILTIN_TYPES;
use ploke_mbe::Edition;

type Found<T> = Result<T, SynParserError>;

/// A type as far as places in a value of it count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    /// `*x` is a place in `x`, and no call.
    Box,
    /// Who reads or changes a field needs `unsafe`.
    Union,
    /// A `&` to a field can have a wrong address.
    Packed,
    /// An enum with more than one variant, or one where another package can add some. Who takes it apart reads which it is.
    Variants,
    /// Any other struct or enum.
    Plain,
}

impl Impls<'_> {
    /// Whether a closure takes only the part of a variable that it uses (RFC 2229).
    pub fn has_precise_captures(&self) -> bool {
        edition_of(self.scopes.edition()) >= Edition::E2021
    }

    /// `None` if `ty` is no struct, enum or union, or nobody has read it.
    pub fn place_kind(&self, ty: &Ty) -> Found<Option<PlaceKind>> {
        Ok(Some(match ty {
            Ty::Item(TypeKey::Own(id), _) => match self.links.def(*id)? {
                TypeDefNode::Union(_) => PlaceKind::Union,
                TypeDefNode::Enum(node) if node.variants.len() > 1 => PlaceKind::Variants,
                TypeDefNode::Struct(node) if is_packed(&node.attributes) => PlaceKind::Packed,
                TypeDefNode::Enum(_) | TypeDefNode::Struct(_) => PlaceKind::Plain,
                TypeDefNode::TypeAlias(_) => return Ok(None),
            },
            Ty::Item(TypeKey::Std(id), _) => match self.links.known.type_of(*id) {
                of if of.std_path() == "boxed::Box" => PlaceKind::Box,
                of if of.is_union => PlaceKind::Union,
                _ if !self.links.known.is_whole() => return Ok(None),
                of if of.is_struct() => PlaceKind::Plain,
                // Whether it has `#[non_exhaustive]` is not in the record.
                of if of.has_one_variant() => return Ok(None),
                _ => PlaceKind::Variants,
            },
            _ => return Ok(None),
        }))
    }
}

/// The type of the number that says which variant an enum has (`ReprOptions::discr_type` of rustc).
pub(super) fn discriminant_of(attributes: &[Attribute]) -> &'static str {
    let of_form = attributes.iter().filter(|own| own.name == "repr");
    let mut args = of_form.flat_map(|own| &own.args);
    let number = args.find_map(|arg| BUILTIN_TYPES.into_iter().find(|name| name == arg));
    number.unwrap_or("isize")
}

fn is_packed(attributes: &[Attribute]) -> bool {
    let mut of_form = attributes.iter().filter(|own| own.name == "repr");
    of_form.any(|own| own.args.iter().any(|arg| arg.starts_with("packed")))
}

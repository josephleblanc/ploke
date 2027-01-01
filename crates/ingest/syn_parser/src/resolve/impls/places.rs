//! What decides which place of a variable a closure takes: `bodies/types/captures.rs`.

use super::{
    known::StdItem,
    methods::{AssocNode, Home},
    ty::{Goal, Ty, TypeKey},
    values::fields_of_node,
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

/// What is known of the lifetime of a `&` where it is declared, or where a value has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Life {
    Static,
    /// Made at this place, so no other one is the same.
    New,
    /// One of the function around or of the caller, which is no `'static`.
    Given,
    /// Which of the two, the record of another package does not say.
    StaticOrNew,
    Unknown,
}

impl Life {
    /// Whether a `&T` with this lifetime is one with that of `from` for rustc, where both are compared as they are written.
    pub fn is_same(self, from: Self) -> Option<bool> {
        match (self, from) {
            (Self::Static, Self::Static) => Some(true),
            (Self::New, _) => Some(false),
            // That of a `let` can go to a type that is not written: `swap(&mut x, x)`.
            (Self::Static | Self::StaticOrNew | Self::Given, Self::New) => Some(false),
            (Self::Static | Self::StaticOrNew, Self::Given) => Some(false),
            (Self::Given, Self::Static) => Some(false),
            (Self::Given, Self::Given | Self::StaticOrNew) => None,
            (Self::Static, Self::StaticOrNew) => None,
            (Self::StaticOrNew, Self::Static | Self::StaticOrNew) => None,
            (Self::Unknown, _) | (_, Self::Unknown) => None,
        }
    }
}

impl CodeSite<'_> {
    /// Whether a bound here can be about a type that is no type parameter: `where &'a Lamp: PartialEq<&'a u8>`.
    pub fn has_bounds_of_types(&self) -> bool {
        let is_of_param = |goal: &Goal| match goal {
            Goal::Has(subject, _) => matches!(subject, Ty::Param(_)),
            _ => false,
        };
        !self.known().iter().all(is_of_param)
    }
}

impl Impls<'_> {
    /// The lifetime that is written for a type, if that is a `&`.
    fn life_written(&self, id: OrdinaryTypeUseId, unnamed: Life) -> Found<Life> {
        Ok(match self.links.node(id)? {
            TypeNode::Reference(node) => match node.lifetime.as_deref() {
                Some("static") => Life::Static,
                None | Some("_") => unnamed,
                Some(_) => Life::Given,
            },
            _ => Life::Unknown,
        })
    }

    /// Whether a lifetime can stand in `ty`. The records do not say which types have one.
    pub fn can_have_lifetime(&self, ty: &Ty) -> Found<bool> {
        let mut fault = None;
        let found = ty.any(&mut |part| match part {
            Ty::Builtin(_)
            | Ty::Never
            | Ty::Pointer(..)
            | Ty::Slice(_)
            | Ty::Array(..)
            | Ty::Tuple(_) => false,
            Ty::Item(TypeKey::Own(id), _) => match self.links.def(*id) {
                Ok(node) => lives::lifetimes_in(params_of(node)).next().is_some(),
                Err(why) => {
                    fault = Some(why);
                    true
                }
            },
            Ty::Item(TypeKey::Std(_), _)
            | Ty::Outside { .. }
            | Ty::Reference(..)
            | Ty::Function { .. }
            | Ty::Object(_)
            | Ty::Opaque(..)
            | Ty::Param(_)
            | Ty::Var(_)
            | Ty::Code(_)
            | Ty::Assoc(_)
            | Ty::Open(_) => true,
        });
        match fault {
            Some(why) => Err(why),
            None => Ok(found),
        }
    }

    /// That of a parameter in the code of the function. A `self` is the first one.
    pub fn life_in_param(&self, of: SchemeOf, at: usize) -> Found<Life> {
        let (params, is_async) = match of {
            SchemeOf::Function(id) => {
                let node = self.function_node(id)?;
                (&node.parameters, node.header.is_async)
            }
            SchemeOf::Assoc(id) => match self.item_node(id)?.1 {
                AssocNode::Method(node) => (&node.parameters, node.header.is_async),
                AssocNode::Const(_) => return Ok(Life::Unknown),
            },
            SchemeOf::Std(_) => return Ok(Life::Unknown),
        };
        match params.get(at) {
            // `async fn glow(x: &u8) {}` has a `let x = x;` in its future.
            Some(_) if is_async => Ok(Life::New),
            Some(param) => self.life_written(param.type_id, Life::Given),
            None => Ok(Life::Unknown),
        }
    }

    /// That of a parameter where the function is called and no lifetime is written. Those of the function and of its impl are
    /// new ones there. For a trait the caller can have them: `T: Shape<'a>`.
    pub fn life_of_param(&self, of: SchemeOf, at: usize) -> Found<Life> {
        let (params, own) = match of {
            SchemeOf::Function(id) => {
                let node = self.function_node(id)?;
                (&node.parameters, None)
            }
            SchemeOf::Assoc(id) => match self.item_node(id)? {
                // What the trait declares counts, and not what the impl has.
                (Home::Impl(of), _) if self.def(ImplKey::Own(of)).of_trait.is_some() => {
                    return Ok(Life::Unknown);
                }
                (Home::Impl(_), AssocNode::Method(node)) => (&node.parameters, None),
                (Home::Trait(_), AssocNode::Method(node)) => {
                    (&node.parameters, Some(&node.generic_params))
                }
                (_, AssocNode::Const(_)) => return Ok(Life::Unknown),
            },
            SchemeOf::Std(item) => return Ok(self.life_of_recorded(item, at)),
        };
        let Some(param) = params.get(at) else {
            return Ok(Life::Unknown);
        };
        Ok(match self.life_written(param.type_id, Life::New)? {
            Life::Given => {
                let TypeNode::Reference(node) = self.links.node(param.type_id)? else {
                    unreachable!("it has a lifetime");
                };
                let is_own = own.is_none_or(|params| {
                    let mut names = lives::lifetimes_in(params);
                    names.any(|name| Some(name) == node.lifetime.as_ref())
                });
                match is_own {
                    true => Life::New,
                    false => Life::Unknown,
                }
            }
            life => life,
        })
    }

    /// The records have no lifetimes.
    fn life_of_recorded(&self, item: StdItem, at: usize) -> Life {
        let known = self.links.known;
        match item {
            StdItem::Function(_) => {}
            StdItem::OfImpl(of, _) if known.impl_of(of).of_trait.is_none() => {}
            _ => return Life::Unknown,
        }
        let given = known.signature_of(item);
        let inputs = given.inputs.unwrap_or_default();
        match given.receiver.into_iter().chain(inputs).nth(at) {
            Some(Ty::Reference(..)) => Life::StaticOrNew,
            _ => Life::Unknown,
        }
    }

    /// That of a field, by its name or number. One that is a parameter of the struct is [`Life::Given`].
    pub fn life_of_field(&self, (of, variant): (&Ty, Option<&str>), name: &str) -> Found<Life> {
        let Ty::Item(TypeKey::Own(id), _) = of else {
            return Ok(Life::Unknown);
        };
        let Some(fields) = fields_of_node(self.links.def(*id)?, variant) else {
            return Ok(Life::Unknown);
        };
        let number = name.parse().ok();
        let mut fields = fields.iter().enumerate();
        let field = fields.find(|(at, field)| match &field.name {
            Some(own) => own == name,
            None => Some(*at) == number,
        });
        match field {
            Some((_, field)) => self.life_written(field.type_id, Life::Unknown),
            None => Ok(Life::Unknown),
        }
    }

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

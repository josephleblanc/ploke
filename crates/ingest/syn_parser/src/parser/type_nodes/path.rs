//! Paths in types, with the arguments of each segment.

use crate::parser::nodes::NamedTypeId;
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use serde::{Deserialize, Serialize};
use syn_parser_macros::TypeEncoding;

use super::{ChildTypeId, TypeContainmentKind};

/// The `T` or `T as Tr` in `<T as Tr>::Out`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct QualifiedSelf {
    pub self_type: OrdinaryTypeUseId,
    pub trait_ref: Option<NamedTypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct TypePath {
    /// Whether it starts with `::`.
    pub global: bool,
    pub segments: Vec<PathSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct PathSegment {
    pub name: String,
    pub arguments: SegmentArguments,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub enum SegmentArguments {
    None,
    /// `<'a, T, 3, Item = U>`
    Angle(Vec<GenericArg>),
    /// `(A, B) -> C` of `Fn` and the like.
    Paren {
        inputs: Vec<OrdinaryTypeUseId>,
        output: Option<OrdinaryTypeUseId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub enum GenericArg {
    Lifetime(LifetimeName),
    /// Also a const parameter: `N` in `A<N>` has the form of a type.
    Type(OrdinaryTypeUseId),
    Const(ConstText),
    /// `Item = T`
    AssocType {
        name: String,
        arguments: Vec<GenericArg>,
        ty: OrdinaryTypeUseId,
    },
    /// `N = 3`
    AssocConst {
        name: String,
        arguments: Vec<GenericArg>,
        value: ConstText,
    },
    /// `Item: Tr`
    AssocBound {
        name: String,
        arguments: Vec<GenericArg>,
        bounds: Vec<Bound>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub enum Bound {
    Trait(TraitTypeUseId),
    Lifetime(LifetimeName),
}

/// Without the `'`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct LifetimeName(pub String);

/// The tokens of a const expression, as `proc_macro2` prints them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TypeEncoding)]
pub struct ConstText(pub String);

/// One part of the arguments of a path. See [`TypePath::visit_arguments`].
#[derive(Debug, Clone, Copy)]
pub enum PathPart<'a> {
    /// A segment that has arguments.
    Segment(&'a SegmentArguments),
    Child(TypeContainmentKind, ChildTypeId),
    Lifetime(&'a LifetimeName),
    Const(&'a ConstText),
    /// The type comes next, as a [`Self::Child`] in the same place.
    AssocType(&'a str),
    AssocConst(&'a str, &'a ConstText),
    /// The bounds come after the arguments of the type.
    AssocBound(&'a str),
    LifetimeBound(&'a LifetimeName),
}

impl TypePath {
    /// The names of the segments. A leading `::` gives an empty one, as in the path of an import.
    pub fn names(&self) -> Vec<&str> {
        let global = self.global.then_some("");
        let names = self.segments.iter().map(|segment| segment.name.as_str());
        global.into_iter().chain(names).collect()
    }

    /// Calls `visit` for each part of the arguments, in the order of the source.
    ///
    /// The place of a part is the index of its segment and that of the argument. What belongs to an associated
    /// type has a longer one: first its own arguments are counted, then its bounds. No two parts have the
    /// same place, except a [`PathPart::AssocType`] and its type.
    pub fn visit_arguments<'a>(&'a self, visit: &mut impl FnMut(&[usize], PathPart<'a>)) {
        let mut place = Vec::new();
        for (index, segment) in self.segments.iter().enumerate() {
            place.push(index);
            match &segment.arguments {
                SegmentArguments::None => {}
                SegmentArguments::Angle(arguments) => {
                    visit(&place, PathPart::Segment(&segment.arguments));
                    visit_list(arguments, 0, &mut place, visit);
                }
                SegmentArguments::Paren { inputs, output } => {
                    visit(&place, PathPart::Segment(&segment.arguments));
                    let kind = TypeContainmentKind::ParenInput;
                    let inputs = inputs.iter().map(|id| (kind, *id));
                    let output = output.map(|id| (TypeContainmentKind::ParenOutput, id));
                    for (index, (kind, id)) in inputs.chain(output).enumerate() {
                        place.push(index);
                        visit(&place, PathPart::Child(kind, ChildTypeId::Ordinary(id)));
                        place.pop();
                    }
                }
            }
            place.pop();
        }
    }
}

/// A part that has a place in a list.
trait Part {
    fn visit<'a>(&'a self, place: &mut Vec<usize>, visit: &mut impl FnMut(&[usize], PathPart<'a>));
}

fn visit_list<'a>(
    parts: &'a [impl Part],
    first: usize,
    place: &mut Vec<usize>,
    visit: &mut impl FnMut(&[usize], PathPart<'a>),
) {
    for (index, part) in parts.iter().enumerate() {
        place.push(first + index);
        part.visit(place, visit);
        place.pop();
    }
}

impl Part for GenericArg {
    fn visit<'a>(&'a self, place: &mut Vec<usize>, visit: &mut impl FnMut(&[usize], PathPart<'a>)) {
        let child =
            |kind, id: &OrdinaryTypeUseId| PathPart::Child(kind, ChildTypeId::Ordinary(*id));
        match self {
            Self::Lifetime(name) => visit(place, PathPart::Lifetime(name)),
            Self::Type(id) => visit(place, child(TypeContainmentKind::Argument, id)),
            Self::Const(text) => visit(place, PathPart::Const(text)),
            Self::AssocType {
                name,
                arguments,
                ty,
            } => {
                visit(place, PathPart::AssocType(name));
                visit(place, child(TypeContainmentKind::AssocType, ty));
                visit_list(arguments, 0, place, visit);
            }
            Self::AssocConst {
                name,
                arguments,
                value,
            } => {
                visit(place, PathPart::AssocConst(name, value));
                visit_list(arguments, 0, place, visit);
            }
            Self::AssocBound {
                name,
                arguments,
                bounds,
            } => {
                visit(place, PathPart::AssocBound(name));
                visit_list(arguments, 0, place, visit);
                visit_list(bounds, arguments.len(), place, visit);
            }
        }
    }
}

impl Part for Bound {
    fn visit<'a>(&'a self, place: &mut Vec<usize>, visit: &mut impl FnMut(&[usize], PathPart<'a>)) {
        match self {
            Self::Trait(id) => {
                let kind = TypeContainmentKind::AssocBound;
                visit(place, PathPart::Child(kind, ChildTypeId::Trait(*id)));
            }
            Self::Lifetime(name) => visit(place, PathPart::LifetimeBound(name)),
        }
    }
}

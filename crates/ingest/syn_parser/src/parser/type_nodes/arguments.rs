//! The generic arguments in the path of a type or trait.

use crate::parser::nodes::{AnyTypeId, ImplTraitTypeId, WritePart};
use crate::parser::type_slots::OrdinaryTypeUseId;
use ploke_core::TypeIdInput;
use serde::{Deserialize, Serialize};

/// The arguments of one segment of a path. A segment without arguments has none of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentArgs {
    /// The place of the segment in the path of the node.
    pub segment: usize,
    pub args: GenericArgs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GenericArgs {
    /// `<'a, T, 3, Item = u8>`
    Angle(Vec<GenericArg>),
    /// `(A, B) -> C`, as in `Fn(A, B) -> C`.
    Fn {
        inputs: Vec<OrdinaryTypeUseId>,
        output: Option<OrdinaryTypeUseId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GenericArg {
    Lifetime(String),
    /// Also a constant that is written as a plain name: `A<N>` does not say whether `N` is a type.
    Type(OrdinaryTypeUseId),
    /// The value as written.
    Const(String),
    /// `Item = u8`, `N = 3` or `Item: Display`.
    Assoc {
        name: String,
        /// `<'a>` in `Item<'a> = u8`, as written.
        own_args: Option<String>,
        value: AssocValue,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssocValue {
    Type(OrdinaryTypeUseId),
    Const(String),
    /// `Item: Display` says that `Item` is some type with that bound, which is what `impl Display` says.
    Bounds(ImplTraitTypeId),
}

impl GenericArg {
    pub fn type_id(&self) -> Option<OrdinaryTypeUseId> {
        match self {
            Self::Type(id) => Some(*id),
            Self::Assoc { value, .. } => match value {
                AssocValue::Type(id) => Some(*id),
                AssocValue::Bounds(id) => Some((*id).into()),
                AssocValue::Const(_) => None,
            },
            Self::Lifetime(_) | Self::Const(_) => None,
        }
    }
}

/// Every type in the arguments, in the order they are written.
pub fn types_in(args: &[SegmentArgs]) -> impl DoubleEndedIterator<Item = OrdinaryTypeUseId> {
    args.iter().flat_map(|of| match &of.args {
        GenericArgs::Angle(args) => args
            .iter()
            .filter_map(GenericArg::type_id)
            .collect::<Vec<_>>(),
        GenericArgs::Fn { inputs, output } => inputs.iter().copied().chain(*output).collect(),
    })
}

pub(super) fn any_types_in(args: &[SegmentArgs]) -> impl Iterator<Item = AnyTypeId> {
    types_in(args).map(AnyTypeId::from)
}

// The numbers go into IDs, like the numbers of the kinds of types.

impl WritePart for SegmentArgs {
    fn write_part(&self, out: &mut TypeIdInput) {
        let Self { segment, args } = self;
        out.count(*segment);
        match args {
            GenericArgs::Angle(args) => {
                out.count(0);
                args.write_part(out);
            }
            GenericArgs::Fn { inputs, output } => {
                out.count(1);
                inputs.write_part(out);
                output.write_part(out);
            }
        }
    }
}

impl WritePart for GenericArg {
    fn write_part(&self, out: &mut TypeIdInput) {
        match self {
            Self::Lifetime(name) => {
                out.count(0);
                name.write_part(out);
            }
            Self::Type(id) => {
                out.count(1);
                id.write_part(out);
            }
            Self::Const(value) => {
                out.count(2);
                value.write_part(out);
            }
            Self::Assoc {
                name,
                own_args,
                value,
            } => {
                out.count(3);
                name.write_part(out);
                own_args.write_part(out);
                value.write_part(out);
            }
        }
    }
}

impl WritePart for AssocValue {
    fn write_part(&self, out: &mut TypeIdInput) {
        match self {
            Self::Type(id) => {
                out.count(0);
                id.write_part(out);
            }
            Self::Const(value) => {
                out.count(1);
                value.write_part(out);
            }
            Self::Bounds(id) => {
                out.count(2);
                OrdinaryTypeUseId::from(*id).write_part(out);
            }
        }
    }
}

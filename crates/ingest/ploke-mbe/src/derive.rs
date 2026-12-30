//! The derives that rustc has built in: the impl that each makes for a struct, an enum or a union.
//!
//! The measure is `compiler/rustc_builtin_macros/src/deriving` of rustc 1.101. Other derives are macros of a package,
//! which only running them can expand. Left out, since only the compiler has a use for them: the impls of
//! `StructuralPartialEq` and `TrivialClone`, the hidden method of `Eq`, and `#[inline]` and the like.

mod body;
mod make;
pub(crate) mod read;
mod search;

use std::ops::Range;

pub use body::{Around, COMPARED, ComparedRustc};

use crate::error::DeriveFault;
use crate::modelled::ModelledDerive;
use body::Variant;

/// A derive that this crate expands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinDerive {
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
}

impl BuiltinDerive {
    /// By its name in `std` and `core`. In a file, that name may mean the macro of another package.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Clone" => Self::Clone,
            "Copy" => Self::Copy,
            "Debug" => Self::Debug,
            "Default" => Self::Default,
            "Eq" => Self::Eq,
            "Hash" => Self::Hash,
            "Ord" => Self::Ord,
            "PartialEq" => Self::PartialEq,
            "PartialOrd" => Self::PartialOrd,
            _ => return None,
        })
    }
}

/// What a derive can be on.
#[derive(Clone, Copy)]
pub enum DeriveInput<'a> {
    Struct(&'a syn::ItemStruct),
    Enum(&'a syn::ItemEnum),
    Union(&'a syn::ItemUnion),
}

impl<'a> DeriveInput<'a> {
    pub fn attributes(self) -> &'a [syn::Attribute] {
        match self {
            Self::Struct(item) => &item.attrs,
            Self::Enum(item) => &item.attrs,
            Self::Union(item) => &item.attrs,
        }
    }

    /// The names of the parameters that an impl of a derive can have, lifetimes too: those of the item, and those that
    /// a derive adds. Each impl has its own.
    pub fn names_of_params(self) -> Vec<String> {
        let generics = match self {
            Self::Struct(item) => &item.generics,
            Self::Enum(item) => &item.generics,
            Self::Union(item) => &item.generics,
        };
        let own = generics.params.iter().map(|param| match param {
            syn::GenericParam::Lifetime(param) => param.lifetime.to_string(),
            syn::GenericParam::Type(param) => param.ident.to_string(),
            syn::GenericParam::Const(param) => param.ident.to_string(),
        });
        let added = [make::HASHER].into_iter().chain(ModelledDerive::PARAMS);
        own.chain(added.map(str::to_string)).collect()
    }
}

/// One entry of a `#[derive(..)]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivePath {
    /// Its names. The first one is empty for `::name`.
    pub names: Vec<String>,
    /// Its place in the text of the item.
    pub bytes: Range<usize>,
    /// Which of the attributes of the item has it.
    pub attribute: usize,
}

/// A struct, enum or union, as far as a derive needs it. The parts of it are texts, so it can go to another thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeriveItem {
    data: Data,
    name: String,
    params: Vec<Param>,
    predicates: Vec<String>,
    /// The types in the fields that begin with a type parameter, or why they cannot be found.
    projections: Result<Vec<Projection>, DeriveError>,
    /// The place of `#[repr(packed)]`.
    packed: Option<usize>,
    /// The first `#[default]` that is not on a variant. `derive(Default)` refuses the item for it.
    misplaced: Option<DeriveError>,
}

/// Why a derive makes no impl. rustc refuses it too, except where [`DeriveFault`] says otherwise. It checks more
/// later, once it knows the types: that all fields of a `Copy` type are `Copy`, for example.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
#[error("{fault}")]
pub struct DeriveError {
    /// The first byte of what is wrong in the text of the item. `None` for the derive itself.
    pub at: Option<usize>,
    pub fault: DeriveFault,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Data {
    /// With the name of the struct.
    Struct(Variant),
    Enum {
        variants: Vec<Variant>,
        /// The variant with `#[default]`, or why there is not one.
        default: Result<String, DeriveError>,
    },
    Union,
}

/// A generic parameter, without its attributes and its default.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Param {
    Lifetime { name: String, bounds: Vec<String> },
    Type { name: String, bounds: Vec<String> },
    Const { name: String, ty: String },
}

/// A type such as `T::Item` in a field.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Projection {
    /// Those of each `for<..>` around it, needed or not.
    lifetimes: Vec<String>,
    ty: String,
}

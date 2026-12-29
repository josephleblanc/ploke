//! One file for each kind of node.
//!
//! Finished are structs, enums, unions, impls, methods, and associated consts and types: every value is written by hand
//! from the source, and the tests `a_change_of_any_value_of_..._is_reported` of `syn_parser` change each of them.
//! [`parts`] writes the fields, variants, parameters and generic parameters of all kinds.

mod assoc_consts;
mod assoc_types;
mod consts;
mod enums;
mod functions;
mod impls;
mod imports;
mod macros;
mod methods;
mod modules;
pub mod parts;
mod statics;
mod structs;
mod traits;
mod type_aliases;
mod unions;

use ploke_core::ItemKind;

pub use assoc_consts::ASSOC_CONSTS;
pub use assoc_types::ASSOC_TYPES;
pub use consts::CONSTS;
pub use enums::ENUMS;
pub use functions::FUNCTIONS;
pub use impls::IMPLS;
pub use imports::IMPORTS;
pub use macros::MACROS;
pub use methods::METHODS;
pub use modules::MODULES;
pub use statics::STATICS;
pub use structs::STRUCTS;
pub use traits::TRAITS;
pub use type_aliases::TYPE_ALIASES;
pub use unions::UNIONS;

use crate::table::AnyTable;

/// The table with the nodes of this kind, or why there is none.
pub fn table_of(kind: ItemKind) -> Result<&'static dyn AnyTable, &'static str> {
    Ok(match kind {
        ItemKind::Function => &*FUNCTIONS,
        ItemKind::Method => &*METHODS,
        ItemKind::AssocConst => &*ASSOC_CONSTS,
        ItemKind::AssocType => &*ASSOC_TYPES,
        ItemKind::Struct => &*STRUCTS,
        ItemKind::Enum => &*ENUMS,
        ItemKind::Union => &*UNIONS,
        ItemKind::TypeAlias => &*TYPE_ALIASES,
        ItemKind::Trait => &*TRAITS,
        ItemKind::Impl => &*IMPLS,
        ItemKind::Module => &*MODULES,
        ItemKind::Const => &*CONSTS,
        ItemKind::Static => &*STATICS,
        ItemKind::Macro => &*MACROS,
        ItemKind::Import | ItemKind::ExternCrate => &*IMPORTS,
        ItemKind::Field => return Err("in the row of its struct, union or variant"),
        ItemKind::Variant => return Err("in the row of its enum"),
        ItemKind::GenericParam => return Err("in the row of the item that declares it"),
    })
}

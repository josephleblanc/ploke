//! Expands calls of `macro_rules!` macros: from the tokens of a call to the tokens it makes.
//!
//! This crate knows tokens and rules, not files, names or packages.

mod derive;
mod error;
mod expression;
mod follow;
mod fragment;
mod known;
mod matching;
mod modelled;
mod recorded;
mod rules;
mod standard;
mod structural;
mod tokens;
mod transcribe;

pub use derive::{
    Around, BuiltinDerive, ComparedRustc, DeriveError, DeriveInput, DeriveItem, DerivePath,
};
pub use error::{DefinitionError, DeriveFault, ExpandError};
pub use fragment::{Edition, Fragment, is_reserved};
pub use known::{KnownMacro, is_same_with};
pub use modelled::{ModelledDerive, PathsOfDerive};
pub use recorded::{RecordError, RecordFault, RecordedCall, key_of};
pub use rules::{Rules, Toolchain};
pub use standard::{
    Built, BuiltValue, Builtin, InnerCalls, STANDARD_RELEASE, StandardCrate, StandardMacro,
    StandardRules,
};
pub use structural::{MbeError, StructuralItem, collect_structural_items, parse_expanded_items};
pub use tokens::{
    Bracket, Context, Mark, Origin, PackageIndex, Piece, Restated, Token, TokenKind, Tokens,
};

#[cfg(test)]
mod tests {
    use quote::quote;

    use crate::{StructuralItem, collect_structural_items, parse_expanded_items};

    #[test]
    fn extracts_structural_items_from_file_body() {
        let items = parse_expanded_items(quote! {
            mod inner;
            pub use crate::inner::Thing;
            extern crate alloc;
            struct NotStructural;
        })
        .expect("file body should parse");

        let structural = collect_structural_items(&items);
        assert_eq!(
            structural,
            vec![
                StructuralItem::Module {
                    name: "inner".into()
                },
                StructuralItem::Use {
                    path: "crate :: inner :: Thing".into()
                },
                StructuralItem::ExternCrate {
                    name: "alloc".into()
                },
                StructuralItem::Other {
                    kind: "struct".into()
                },
            ]
        );
    }
}

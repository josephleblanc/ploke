//! What the code of a built-in derive follows from beside its item: the compiler, and the other derives.

use ploke_mbe::{Around, BuiltinDerive, ComparedRustc, DeriveError, DeriveItem};

use super::names::Elsewhere;
use crate::parser::nodes::DerivedCode;

/// The derives in the same `#[derive(..)]` as one, and in those above it.
#[derive(Default)]
pub(super) struct Beside {
    /// Those of `std`.
    known: Vec<BuiltinDerive>,
    /// Whether one of the others can be of `std` too.
    has_unknown: bool,
}

impl Beside {
    /// For each derive of an item. `attributes` says in which attribute it stands.
    pub(super) fn of_each(
        meant: &[Result<BuiltinDerive, Elsewhere>],
        attributes: &[usize],
    ) -> Vec<Self> {
        let of = |own: &usize| {
            let mut beside = Self::default();
            let near = meant.iter().zip(attributes).filter(|(_, at)| *at <= own);
            for (derive, _) in near {
                match derive {
                    Ok(derive) => beside.known.push(*derive),
                    Err(Elsewhere::Procedural { .. }) => {}
                    Err(_) => beside.has_unknown = true,
                }
            }
            beside
        };
        attributes.iter().map(of).collect()
    }

    /// The impl. Its code is that of rustc if it is known.
    pub(super) fn expand(
        &self,
        item: &DeriveItem,
        derive: BuiltinDerive,
        compiler: Option<ComparedRustc>,
    ) -> Result<(String, DerivedCode), DeriveError> {
        let without_code = |why| Ok((item.expand(derive, None)?, why));
        let Some(compiler) = compiler else {
            return without_code(DerivedCode::OtherCompiler);
        };
        let expand = |known: &[_]| item.expand(derive, Some(Around { compiler, known }));
        let made = expand(&self.known)?;
        if self.has_unknown && made != expand(&[BuiltinDerive::Copy, BuiltinDerive::Ord])? {
            return without_code(DerivedCode::OtherDerive);
        }
        let code = match derive {
            BuiltinDerive::Debug => DerivedCode::HandsOver,
            _ => DerivedCode::Known,
        };
        Ok((made, code))
    }
}

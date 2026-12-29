//! A trait after `:`, `dyn` or `impl`.

use crate::parser::nodes::WritePart;
use crate::parser::type_slots::TraitTypeUseId;
use ploke_core::TypeIdInput;
use serde::{Deserialize, Serialize};

/// `syn` cannot parse the `!` of a negative bound, which is not stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Polarity {
    Positive,
    /// `?Sized`, which takes a requirement away.
    Maybe,
}

impl Polarity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Positive => "Positive",
            Self::Maybe => "Maybe",
        }
    }
}

/// `for<'a> Fn(&'a u8)` or `?Sized`. The trait is the same node with and without what is in front of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound {
    pub polarity: Polarity,
    pub for_lifetimes: Vec<String>,
    pub trait_ref: TraitTypeUseId,
}

impl WritePart for Bound {
    fn write_part(&self, out: &mut TypeIdInput) {
        let Self {
            polarity,
            for_lifetimes,
            trait_ref,
        } = self;
        polarity.as_str().to_string().write_part(out);
        for_lifetimes.write_part(out);
        trait_ref.write_part(out);
    }
}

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

/// `for<'a> Fn(&'a u8)`, `?Sized` or `~const Default`. The trait is the same node with and without what is in front of it.
///
/// Parentheses around a bound are not kept. They change nothing, and rustc drops them too when it lowers its syntax tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound {
    /// `~const Default`: a const function needs this only of a caller that is const. Not stable.
    pub is_tilde_const: bool,
    pub polarity: Polarity,
    pub for_lifetimes: Vec<String>,
    pub trait_ref: TraitTypeUseId,
}

impl WritePart for Bound {
    fn write_part(&self, out: &mut TypeIdInput) {
        let Self {
            is_tilde_const,
            polarity,
            for_lifetimes,
            trait_ref,
        } = self;
        // One text for both, so that a bound without `~const` has the ID it had before `~const` was read.
        let front = if *is_tilde_const { "~const " } else { "" };
        format!("{front}{}", polarity.as_str()).write_part(out);
        for_lifetimes.write_part(out);
        trait_ref.write_part(out);
    }
}

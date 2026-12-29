//! Declarative macros and built-in derives without rustc: tokens that know where they were written, the rules of
//! `macro_rules!`, their expansion, the impls of derives, and the way to `syn` and back.

mod bridge;
mod derive;
mod error;
mod expand;
mod follow;
mod fragment;
mod in_call;
mod ir;
mod matcher;
mod piece;
mod read;
mod spans;
mod starts;
mod structural;
mod token;
mod transcribe;

pub use bridge::{BridgeError, parse_tokens, part_tokens, token_range};
pub use derive::{BuiltinDerive, DeriveItem, DeriveOutcome, DerivePath, Derived, DerivedImpl};
pub use error::{
    DeriveError, DeriveFault, ExpandError, ExpandFault, MbeError, Miss, OutputFault, RuleError,
    RuleFault,
};
pub use expand::{Depth, Expansion};
pub use in_call::{AddedAttribute, InCall, NotInCall};
pub use ir::{
    ConcatPart, DeclarativeMacro, Edition, FragmentKind, Group, Lexeme, MatchOp, MetaExpression,
    Repeat, RepeatCount, Rule, RuleKind, TemplateOp,
};
pub use matcher::Matcher;
pub use piece::{LexError, Piece};
pub use structural::{StructuralItem, collect_structural_items, parse_expanded_items};
pub use token::{Bracket, CrateName, Origin, PieceId, Spacing, Token, TokenKind};

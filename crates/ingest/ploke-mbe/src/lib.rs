//! Declarative macros without rustc: tokens that know where they were written, the rules of `macro_rules!`, and the
//! way to `syn` and back.

mod bridge;
mod error;
mod in_call;
mod ir;
mod piece;
mod read;
mod spans;
mod structural;
mod token;

pub use bridge::{BridgeError, parse_tokens, token_range};
pub use error::{MbeError, RuleError, RuleFault};
pub use in_call::{AddedAttribute, InCall, NotInCall};
pub use ir::{
    ConcatPart, DeclarativeMacro, Edition, FragmentKind, Group, Lexeme, MatchOp, MetaExpression,
    Repeat, RepeatCount, Rule, RuleKind, TemplateOp,
};
pub use piece::{LexError, Piece};
pub use structural::{StructuralItem, collect_structural_items, parse_expanded_items};
pub use token::{Bracket, Origin, PieceId, Spacing, Token, TokenKind};

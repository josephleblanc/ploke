//! `cfg_select!`: the first arm whose condition holds.
//!
//! rustc has it built in. As there, `_` is an arm that always holds, an arm without braces is an expression with a comma
//! after it, and it is an error if no arm holds.

use std::ops::Range;

use ploke_mbe::Tokens;
use proc_macro2::{TokenStream, TokenTree};
use syn::Token;
use syn::parse::{ParseStream, Parser as _};
use syn::spanned::Spanned as _;

use super::Builds;

use crate::parser::nodes::CallGap;
use crate::parser::visitor::ActiveCfg;

struct Arm {
    /// `None` for `_`.
    condition: Option<String>,
    /// What stands for the call, by its bytes.
    body: Range<usize>,
}

/// What the call stands for.
pub(super) struct Selected {
    pub(super) tokens: Tokens,
    /// The names in the conditions that only the build script could decide.
    pub(super) undecided: Vec<String>,
    /// Whether another arm can be the one, as only the build script could decide it.
    pub(super) is_open: bool,
    /// The conditions of each arm that is not taken. All of one have to hold for it to be.
    pub(super) left_out: Vec<Vec<String>>,
}

/// `argument`: what stands in the brackets. `builds`: those that have the call. `path`: of the macro, as written.
pub(super) fn select(
    argument: &Tokens,
    builds: Builds,
    active_cfg: &ActiveCfg,
    path: &str,
) -> Result<Selected, CallGap> {
    let arms = arms
        .parse_str(argument.text())
        .map_err(|error| CallGap::Call(error.to_string()))?;
    let mut undecided = Vec::new();
    let mut taken_by = |test: bool| -> Result<Option<&Arm>, CallGap> {
        for arm in &arms {
            let Some(condition) = &arm.condition else {
                return Ok(Some(arm));
            };
            let (holds, names) = active_cfg
                .decide(condition, test)
                .map_err(|error| CallGap::Call(format!("unsupported condition ({error})")))?;
            undecided.extend(names);
            if holds {
                return Ok(Some(arm));
            }
        }
        Ok(None)
    };
    // A file that no build has can still be in the graph, which shows the normal build.
    let normal = match builds.test && !builds.normal {
        true => None,
        false => taken_by(false)?,
    };
    let test = match builds.test {
        true => taken_by(true)?,
        false => None,
    };
    let is_taken = |arm: &Arm| {
        [normal, test]
            .iter()
            .flatten()
            .any(|one| one.body == arm.body)
    };
    let left_out = (0..arms.len()).filter(|at| !is_taken(&arms[*at]));
    let left_out = left_out.map(|at| {
        let before = arms[..at].iter();
        let before =
            before.map(|arm| format!("not({})", arm.condition.as_deref().unwrap_or("all()")));
        before.chain(arms[at].condition.clone()).collect()
    });
    let left_out: Vec<Vec<String>> = left_out.collect();
    let is_open = left_out.iter().any(|arm| active_cfg.is_by_script(arm));
    let part = |arm: &Arm| argument.part(arm.body.clone());
    let tokens = match (normal, test) {
        (Some(normal), Some(test)) if normal.body != test.body => {
            // Each arm under its condition, by a call that has no other one.
            let under = |condition: &str, arm: &Arm| {
                let body = part(arm);
                format!(
                    "#[cfg({condition})] {path}! {{ _ => {{ {} }} }}\n",
                    body.text()
                )
            };
            let both = [under("not(test)", normal), under("test", test)].concat();
            Tokens::made(&both).map_err(|error| CallGap::Call(error.to_string()))?
        }
        (Some(arm), _) | (None, Some(arm)) => part(arm),
        (None, None) => {
            return Err(CallGap::Call("no condition of it holds".to_string()));
        }
    };
    Ok(Selected {
        tokens,
        undecided,
        is_open,
        left_out,
    })
}

fn arms(input: ParseStream) -> syn::Result<Vec<Arm>> {
    let mut arms = Vec::new();
    while !input.is_empty() {
        if input.peek(Token![#]) {
            return Err(input.error("attributes cannot stand on an arm"));
        }
        let condition = match input.parse::<Option<Token![_]>>()? {
            Some(_) => None,
            None => Some(condition(input)?),
        };
        if !input.peek(Token![=>]) {
            return Err(input.error("expected `=>`"));
        }
        input.parse::<Token![=>]>()?;
        let body = if input.peek(syn::token::Brace) {
            let content;
            let braces = syn::braced!(content in input);
            content.parse::<TokenStream>()?;
            input.parse::<Option<Token![,]>>()?;
            let (open, close) = (braces.span.open(), braces.span.close());
            open.byte_range().end..close.byte_range().start
        } else {
            let value: syn::Expr = input.parse()?;
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
            value.span().byte_range()
        };
        arms.push(Arm { condition, body });
    }
    Ok(arms)
}

/// The words up to `=>`. It is not a `syn::Meta`, since that does not know `true`.
fn condition(input: ParseStream) -> syn::Result<String> {
    let mut tokens = TokenStream::new();
    while !input.is_empty() && !input.peek(Token![=>]) && !input.peek(syn::token::Brace) {
        tokens.extend([input.parse::<TokenTree>()?]);
    }
    match tokens.is_empty() {
        true => Err(input.error("expected a condition")),
        false => Ok(tokens.to_string()),
    }
}

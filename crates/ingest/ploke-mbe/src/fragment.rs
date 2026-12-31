//! The kinds of fragments, such as `$e:expr`: what can start one, and where one ends.

use std::ops::Range;

use syn::ext::IdentExt;
use syn::parse::discouraged::Speculative;
use syn::parse::{ParseBuffer, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, Pat, Type};

use crate::tokens::{Bracket, Mark, TokenKind, Tokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Edition {
    E2015,
    E2018,
    E2021,
    E2024,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fragment {
    Block,
    Expr,
    Expr2021,
    /// `if ..` behind a pattern. Only the nightly rustc has it.
    Guard,
    Ident,
    Item,
    Lifetime,
    Literal,
    Meta,
    Pat,
    PatParam,
    Path,
    Stmt,
    Tt,
    Ty,
    Vis,
}

impl Fragment {
    /// The kind with this name in this edition of the macro's definition.
    pub fn named(name: &str, edition: Edition) -> Option<Self> {
        Some(match name {
            "block" => Self::Block,
            "expr" if edition < Edition::E2024 => Self::Expr2021,
            "expr" => Self::Expr,
            "expr_2021" => Self::Expr2021,
            "guard" => Self::Guard,
            "ident" => Self::Ident,
            "item" => Self::Item,
            "lifetime" => Self::Lifetime,
            "literal" => Self::Literal,
            "meta" => Self::Meta,
            "pat" if edition < Edition::E2021 => Self::PatParam,
            "pat" => Self::Pat,
            "pat_param" => Self::PatParam,
            "path" => Self::Path,
            "stmt" => Self::Stmt,
            "tt" => Self::Tt,
            "ty" => Self::Ty,
            "vis" => Self::Vis,
            _ => return None,
        })
    }

    /// Whether the next macro sees the tokens of the fragment, and not one thing.
    pub(crate) fn is_transparent(self) -> bool {
        matches!(self, Self::Tt | Self::Ident | Self::Lifetime)
    }

    /// Whether a fragment of this kind can start here. If only one position of a rule can go on and
    /// this says yes, the fragment has to parse: rustc tries no other rule after that. So the answers
    /// have to be those of rustc's `nonterminal_may_start`, also where they are odd.
    pub(crate) fn may_start(self, tokens: &Tokens, at: usize, edition: Edition) -> bool {
        use Fragment::*;
        let kind = match tokens.kind(at) {
            None | Some(TokenKind::Close(_)) => return false,
            Some(kind) => kind,
        };
        let whole = tokens.whole(at);
        // What an earlier call has matched as this kind
        let earlier = match kind {
            TokenKind::Open(Bracket::Fragment { kind, .. }) => Some(kind),
            _ => None,
        };
        let is_name = tokens.is_name(at) || matches!(kind, TokenKind::Crate(_));
        let is_reserved = is_name && is_reserved(whole, edition);
        match self {
            Tt | Item | Stmt => true,
            Guard => whole == "if" || earlier == Some(Guard),
            Ident => is_name && whole != "_",
            Lifetime => kind == TokenKind::Lifetime,
            Literal => {
                is_literal(tokens, at)
                    || kind == TokenKind::Literal
                    || matches!(whole, "-" | "true" | "false")
            }
            Block => {
                kind == TokenKind::Open(Bracket::Brace)
                    || matches!(earlier, Some(Block | Stmt | Expr | Expr2021 | Literal))
            }
            Path | Meta => match earlier {
                Some(kind) => !matches!(kind, Item | Block | Vis | Guard),
                None => is_name || whole == "::",
            },
            Vis => {
                is_name || whole == "," || earlier.is_some() || Ty.may_start(tokens, at, edition)
            }
            Ty => match earlier {
                Some(kind) => matches!(kind, Ty | Path),
                None if is_name => {
                    !is_reserved
                        || matches!(
                            whole,
                            "_" | "for" | "impl" | "fn" | "unsafe" | "extern" | "typeof" | "dyn"
                        )
                }
                None => {
                    matches!(
                        kind,
                        TokenKind::Lifetime | TokenKind::Open(Bracket::Paren | Bracket::Square)
                    ) || matches!(whole, "!" | "*" | "&" | "&&" | "?" | "<" | "<<" | "::")
                }
            },
            Expr | Expr2021 => match earlier {
                Some(kind) => matches!(kind, Block | Expr | Expr2021 | Literal | Path),
                None if is_name && self == Expr2021 && matches!(whole, "_" | "const") => false,
                None if is_name => {
                    whole != "let"
                        && (!is_reserved
                            || matches!(
                                whole,
                                "_" | "async"
                                    | "do"
                                    | "box"
                                    | "break"
                                    | "const"
                                    | "continue"
                                    | "false"
                                    | "for"
                                    | "gen"
                                    | "if"
                                    | "loop"
                                    | "match"
                                    | "move"
                                    | "return"
                                    | "true"
                                    | "try"
                                    | "unsafe"
                                    | "while"
                                    | "yield"
                                    | "static"
                            ))
                }
                None => {
                    matches!(
                        kind,
                        TokenKind::Lifetime | TokenKind::Literal | TokenKind::Open(_)
                    ) || matches!(
                        whole,
                        "!" | "-"
                            | "*"
                            | "|"
                            | "||"
                            | "&"
                            | "&&"
                            | ".."
                            | "..."
                            | "..="
                            | "<"
                            | "<<"
                            | "::"
                            | "#"
                    )
                }
            },
            Pat | PatParam => match earlier {
                Some(kind) => !matches!(kind, Item | Block | Vis | Stmt | Guard),
                None => {
                    is_name
                        || matches!(
                            kind,
                            TokenKind::Literal | TokenKind::Open(Bracket::Paren | Bracket::Square)
                        )
                        || matches!(whole, "&" | "&&" | "-" | ".." | "..." | "::" | "<" | "<<")
                        || (whole == "|" && self == Pat)
                }
            },
        }
    }

    /// Whether rustc refuses a fragment of kind `earlier` as the start of this one, though it can start there.
    /// `syn` does not know the kind and reads what is in it. `tests/rustc/starts.txt` shows these.
    pub(crate) fn refuses(self, earlier: Self) -> bool {
        use Fragment::*;
        match self {
            Block => matches!(earlier, Expr | Expr2021 | Literal | Stmt),
            Path if earlier == Meta => true,
            Meta | Path => matches!(earlier, Expr | Expr2021 | Literal | Pat | PatParam | Stmt),
            Pat | PatParam => matches!(earlier, Meta | Ty),
            Stmt => matches!(earlier, Guard | Meta | Pat | PatParam | Ty),
            _ => false,
        }
    }

    /// The end of the fragment that starts here, if a look at the tokens is enough to know it.
    pub(crate) fn plain_end(self, tokens: &Tokens, at: usize) -> Option<usize> {
        let text = |index| tokens.get(index).map(|_| tokens.whole(index));
        if self == Self::Literal && is_literal(tokens, at) {
            return Some(tokens.after_tree(at));
        }
        if let Some(TokenKind::Open(Bracket::Fragment { kind, .. })) = tokens.kind(at)
            && !self.is_transparent()
        {
            let end = tokens.after_tree(at);
            // `$e` alone. In `$e + 1` the expression goes on.
            let is_all = matches!(self, Self::Item | Self::Block | Self::Vis | Self::Literal)
                || matches!(text(end), None | Some("," | ";" | "=>"));
            // A visibility can be empty, and is so before anything else.
            if self == Self::Vis && kind != self {
                return Some(at);
            }
            // rustc takes any expression for a pattern, and looks at it when it checks the pattern
            let is_expression = matches!(self, Self::Pat | Self::PatParam)
                && matches!(kind, Self::Expr | Self::Expr2021)
                && !matches!(text(end), Some(".." | "..=" | "..." | "|"));
            return (is_expression || kind == self && is_all).then_some(end);
        }
        match self {
            Self::Tt => Some(tokens.after_tree(at)),
            Self::Ident | Self::Lifetime => Some(at + 1),
            Self::Literal => {
                let sign = usize::from(text(at) == Some("-"));
                let is_literal = tokens.kind(at + sign) == Some(TokenKind::Literal);
                let is_bool = sign == 0 && matches!(text(at), Some("true" | "false"));
                (is_literal || is_bool).then_some(at + sign + 1)
            }
            Self::Block => tokens
                .is_bracket(at, Bracket::Brace)
                .then(|| tokens.after_tree(at)),
            Self::Vis => Some(match text(at) {
                Some("pub") if tokens.is_bracket(at + 1, Bracket::Paren) => {
                    let is_path = matches!(text(at + 2), Some("crate" | "self" | "super"));
                    let is_closed = tokens.after_tree(at + 1) == at + 4;
                    let is_limit = text(at + 2) == Some("in") || (is_path && is_closed);
                    // `pub (u8)` is a public field
                    if is_limit {
                        tokens.after_tree(at + 1)
                    } else {
                        at + 1
                    }
                }
                Some("pub") => at + 1,
                _ => at,
            }),
            _ => None,
        }
    }

    /// Reads one fragment, and says what it needs to stay one thing in a text.
    pub(crate) fn read(self, input: ParseStream) -> syn::Result<Mark> {
        match self {
            Self::Guard => {
                input.parse::<syn::Token![if]>()?;
                input.parse::<Expr>()?;
            }
            Self::Item => drop(input.parse::<syn::Item>()?),
            Self::Stmt => return read_statement(input),
            Self::Expr | Self::Expr2021 => {
                return Ok(parens_if(needs_parens(&input.parse::<Expr>()?)));
            }
            Self::Pat => {
                let pattern = Pat::parse_multi_with_leading_vert(input)?;
                return Ok(parens_if(matches!(pattern, Pat::Or(_) | Pat::Range(_))));
            }
            Self::PatParam => {
                let pattern = Pat::parse_single(input)?;
                return Ok(parens_if(matches!(pattern, Pat::Range(_))));
            }
            Self::Path => {
                let path = input.parse()?;
                read_call_arguments(&path, input)?;
            }
            Self::Ty => {
                // Without `dyn`, as in edition 2018
                if input.peek(syn::Token![?]) {
                    let bounds = Punctuated::<syn::TypeParamBound, syn::Token![+]>::parse_separated_nonempty(input)?;
                    return Ok(parens_if(bounds.len() > 1));
                }
                return Ok(parens_if(match input.parse::<Type>()? {
                    Type::Path(path) => {
                        read_call_arguments(&path.path, input)?;
                        false
                    }
                    Type::TraitObject(object) => object.bounds.len() > 1,
                    Type::ImplTrait(object) => object.bounds.len() > 1,
                    _ => false,
                }));
            }
            Self::Meta => read_meta(input)?,
            Self::Block | Self::Literal | Self::Vis => {
                return Err(input.error(format!("not a {self:?}")));
            }
            Self::Tt | Self::Ident | Self::Lifetime => unreachable!("their end is plain"),
        }
        Ok(Mark::Nothing)
    }
}

fn parens_if(needed: bool) -> Mark {
    if needed { Mark::Parens } else { Mark::Nothing }
}

/// Whether an earlier call has matched a literal here, as such or as an expression.
fn is_literal(tokens: &Tokens, at: usize) -> bool {
    match tokens.fragment_kind(at) {
        Some(Fragment::Literal) => true,
        Some(Fragment::Expr | Fragment::Expr2021) => {
            let end = Fragment::Literal.plain_end(tokens, at + 1);
            end.is_some_and(|end| end + 1 == tokens.after_tree(at))
        }
        _ => false,
    }
}

/// Reads what `syn` leaves out behind `Fn` in `Fn(u8) -> u8`.
fn read_call_arguments(path: &syn::Path, input: ParseStream) -> syn::Result<()> {
    let last = path.segments.last();
    if last.is_some_and(|last| last.arguments.is_none()) && input.peek(syn::token::Paren) {
        input.parse::<syn::ParenthesizedGenericArguments>()?;
    }
    Ok(())
}

/// For `syn` also `=>` and `==` start with a `=`.
fn has_value(input: ParseStream) -> bool {
    input.peek(syn::Token![=]) && !input.peek(syn::Token![=>]) && !input.peek(syn::Token![==])
}

/// Without the `;`, which stays for the macro, but for that of an item. `syn` wants it after `let`.
fn read_statement(input: ParseStream) -> syn::Result<Mark> {
    let ahead = input.fork();
    syn::Attribute::parse_outer(&ahead)?;
    if ahead.peek(syn::Token![;]) {
        input.advance_to(&ahead);
        input.parse::<syn::Token![;]>()?;
        return Ok(Mark::Nothing);
    }
    if ahead.peek(syn::Token![let]) {
        input.advance_to(&ahead);
        read_let(input)?;
        return Ok(Mark::Semicolon);
    }
    let call = ahead.fork();
    let is_call = call.call(syn::Path::parse_mod_style).is_ok()
        && call.peek(syn::Token![!])
        && !call.peek(syn::Token![!=]);
    if is_call {
        call.parse::<syn::Token![!]>()?;
        if call.peek(syn::token::Brace) {
            skip_tree(&call)?;
            let is_method = call.peek(syn::Token![.]) && !call.peek(syn::Token![..]);
            if !is_method && !call.peek(syn::Token![?]) {
                input.advance_to(&call);
                return Ok(Mark::Nothing);
            }
        }
    }
    // `macro_rules! name { .. }` is an item, and `name!(..)` is none
    if !is_call || call.peek(syn::Ident) {
        let item = input.fork();
        if item.parse::<syn::Item>().is_ok() {
            input.advance_to(&item);
            return Ok(Mark::Nothing);
        }
    }
    input.advance_to(&ahead);
    Expr::parse_with_earlier_boundary_rule(input)?;
    Ok(Mark::Nothing)
}

fn read_let(input: ParseStream) -> syn::Result<()> {
    input.parse::<syn::Token![let]>()?;
    Pat::parse_multi_with_leading_vert(input)?;
    if input.parse::<Option<syn::Token![:]>>()?.is_some() {
        input.parse::<Type>()?;
    }
    if has_value(input) {
        input.parse::<syn::Token![=]>()?;
        input.parse::<Expr>()?;
        if input.parse::<Option<syn::Token![else]>>()?.is_some() {
            input.parse::<syn::Block>()?;
        }
    }
    Ok(())
}

/// What stands in `#[..]`.
fn read_meta(input: ParseStream) -> syn::Result<()> {
    if input.peek(syn::Token![unsafe]) && input.peek2(syn::token::Paren) {
        input.parse::<syn::Token![unsafe]>()?;
        return skip_tree(input);
    }
    if input.peek(syn::Ident::peek_any) || input.peek(syn::Token![::]) {
        syn::Path::parse_mod_style(input)?;
    } else {
        // A path that an earlier call has matched
        input.parse::<syn::Path>()?;
    }
    if has_value(input) {
        input.parse::<syn::Token![=]>()?;
        input.parse::<Expr>()?;
    } else if input.peek(syn::token::Paren)
        || input.peek(syn::token::Bracket)
        || input.peek(syn::token::Brace)
    {
        skip_tree(input)?;
    }
    Ok(())
}

/// Steps over one token tree. A character of `=>` is a tree, and so are the two parts of `'a`.
pub(crate) fn skip_tree(input: &ParseBuffer) -> syn::Result<()> {
    input.step(|cursor| match cursor.token_tree() {
        Some((_, rest)) => Ok(((), rest)),
        None => Err(cursor.error("a token is missing")),
    })
}

/// Whether `$e` in `$e * 2` means something else without parentheses.
fn needs_parens(expression: &Expr) -> bool {
    !matches!(
        expression,
        Expr::Array(_)
            | Expr::Block(_)
            | Expr::Call(_)
            | Expr::Field(_)
            | Expr::Group(_)
            | Expr::Index(_)
            | Expr::Infer(_)
            | Expr::Lit(_)
            | Expr::Macro(_)
            | Expr::MethodCall(_)
            | Expr::Paren(_)
            | Expr::Path(_)
            | Expr::Repeat(_)
            | Expr::Tuple(_)
            | Expr::Unsafe(_)
            | Expr::Const(_)
    )
}

/// Words that are no names. `crate`, `self`, `super` and `Self` can start a path, so they are not here.
pub fn is_reserved(word: &str, edition: Edition) -> bool {
    match word {
        "async" | "await" | "dyn" | "try" => edition >= Edition::E2018,
        "gen" => edition >= Edition::E2024,
        "_" | "as" | "break" | "const" | "continue" | "else" | "enum" | "extern" | "false"
        | "fn" | "for" | "if" | "impl" | "in" | "let" | "loop" | "match" | "mod" | "move"
        | "mut" | "pub" | "ref" | "return" | "static" | "struct" | "trait" | "true" | "type"
        | "unsafe" | "use" | "where" | "while" | "abstract" | "become" | "box" | "do" | "final"
        | "macro" | "override" | "priv" | "typeof" | "unsized" | "virtual" | "yield" => true,
        _ => false,
    }
}

/// The part of a call that the macro has bound to one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    pub kind: Fragment,
    pub tokens: Range<usize>,
    pub mark: Mark,
}

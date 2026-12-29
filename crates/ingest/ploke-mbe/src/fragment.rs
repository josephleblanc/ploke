//! Finding the end of a fragment such as `$x:expr`, as in `rustc_parse/src/parser/nonterminal.rs`.
//!
//! `syn` reads the larger ones. It reads the whole call as one stream that moves on with the matcher, as a new
//! stream for each fragment would be quadratic in the length of the call.

use syn::parse::discouraged::Speculative;
use syn::parse::{ParseBuffer, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Block, Expr, Ident, Item, Meta, ParenthesizedGenericArguments, Pat, Path, Token,
    Type, TypeParamBound, token,
};

use crate::bridge::{adds_semicolon, has_group, span_range};
use crate::ir::FragmentKind as Kind;
use crate::starts::Start;
use crate::token::{Bracket, Form, Token, TokenKind, group_len, joined_len};

/// Why a fragment has no end.
pub(crate) enum NoEnd {
    /// `syn` is needed, and was not given.
    NeedsParser,
    /// The tokens are no such fragment. `at` is where that shows.
    Wrong { at: usize, message: String },
}

/// The call as `syn` reads it, at token `at`.
pub(crate) struct Streams<'a> {
    /// The call, and each group that is open at `at`.
    open: Vec<ParseBuffer<'a>>,
    at: usize,
}

impl<'a> Streams<'a> {
    pub(crate) fn new(call: ParseStream<'a>) -> Self {
        Self {
            // What a fork leaves unread is no error of the call.
            open: vec![call.fork()],
            at: 0,
        }
    }

    fn go_to(&mut self, tokens: &[Token], wanted: usize) -> syn::Result<ParseStream<'_>> {
        while self.at < wanted {
            let stream = &self.open[self.open.len() - 1];
            match (&tokens[self.at].0, tokens[self.at].kind()) {
                (_, Some(TokenKind::Open(bracket))) => {
                    let inside = enter(stream, *bracket)?;
                    self.open.push(inside);
                }
                (_, Some(TokenKind::Close(_))) => drop(self.open.pop()),
                (Form::FragmentStart(kind), _) if !has_group(*kind) => {}
                (Form::FragmentEnd(_), _) => {
                    if adds_semicolon(tokens, self.at) {
                        skip_tree(stream)?;
                    }
                }
                // The matcher does not look into these, so it is always at one end.
                (Form::FragmentStart(_), _) => {
                    skip_tree(stream)?;
                    self.at += tree_len(tokens, self.at) - 1;
                }
                // A quote and a name.
                (_, Some(TokenKind::Lifetime(_))) => {
                    skip_tree(stream)?;
                    skip_tree(stream)?;
                }
                _ => skip_tree(stream)?,
            }
            self.at += 1;
        }
        Ok(&self.open[self.open.len() - 1])
    }

    /// Reads a fragment, and gives the number of the token after it.
    fn read(&mut self, kind: Kind, tokens: &[Token], start: usize) -> Result<usize, NoEnd> {
        let wrong = |error: syn::Error| {
            let at = span_range(error.span()).map_or(tokens.len(), |range| range.start);
            let message = error.to_string();
            NoEnd::Wrong { at, message }
        };
        let stream = self.go_to(tokens, start).map_err(wrong)?;
        let done = match kind {
            Kind::Block => stream.parse::<Block>().map(drop),
            Kind::Expr | Kind::Expr2021 => stream.parse::<Expr>().map(drop),
            Kind::Guard => guard(stream),
            Kind::Item => stream.parse::<Item>().map(drop),
            Kind::Meta => meta(stream),
            Kind::Pat => Pat::parse_multi_with_leading_vert(stream).map(drop),
            Kind::PatParam => Pat::parse_single(stream).map(drop),
            Kind::Path => path(stream),
            Kind::Stmt => statement(stream),
            Kind::Ty => ty(stream),
            Kind::Ident | Kind::Lifetime | Kind::Literal | Kind::Tt | Kind::Vis => {
                unreachable!("read without `syn`")
            }
        };
        done.map_err(wrong)?;
        // At the end of a group this is its closing delimiter. At the end of the call there is no place.
        let mut end = span_range(stream.span()).map_or(tokens.len(), |range| range.start);
        // The start of a fragment that is no group for `syn` belongs to what comes next.
        while matches!(tokens[end - 1].0, Form::FragmentStart(_)) {
            end -= 1;
        }
        // `syn` does not see the ends of invisible groups, so it could stop inside one.
        let mut at = start;
        while at < end {
            // Not the whole of a `>>`, as a type may take only its first half.
            at += match tokens[at].opens() {
                true => tree_len(tokens, at),
                false => 1,
            };
        }
        if at != end {
            let message = format!("only a part of another fragment is a `{}`", kind.name());
            return Err(NoEnd::Wrong { at: end, message });
        }
        self.at = end;
        Ok(end)
    }
}

/// The number of the token after the fragment that starts at `at`. [`Start::begins`] has allowed it to start there.
pub(crate) fn fragment_end(
    kind: Kind,
    tokens: &[Token],
    at: usize,
    streams: Option<&mut Streams<'_>>,
) -> Result<usize, NoEnd> {
    if let Form::FragmentStart(inner) = tokens[at].0
        && refuses(kind, inner)
    {
        let message = format!("a `{}` is no `{}`", inner.name(), kind.name());
        return Err(NoEnd::Wrong { at, message });
    }
    match kind {
        Kind::Ident | Kind::Lifetime => return Ok(at + 1),
        Kind::Tt => return Ok(at + tree_len(tokens, at)),
        Kind::Literal => return literal(tokens, at),
        Kind::Vis => return Ok(visibility(tokens, at)),
        Kind::Block | Kind::Guard | Kind::Item | Kind::Meta | Kind::Stmt => {
            // Another macro has read it, and nothing can make it longer, as `* 2` does with an expression.
            if tokens[at].0 == Form::FragmentStart(kind) {
                return Ok(at + tree_len(tokens, at));
            }
        }
        Kind::Pat | Kind::PatParam => {
            // rustc takes any expression here, and looks at it only when it checks the pattern.
            // With a `..` or `|` behind it `syn` reads it, which refuses `1 + 1`. rustc does so later.
            if let Start::Fragment(Kind::Expr | Kind::Expr2021, _) = Start::of(&tokens[at..]) {
                let end = at + tree_len(tokens, at);
                if !Start::of(&tokens[end..]).is(&["..", "..=", "...", "|"]) {
                    return Ok(end);
                }
            }
        }
        Kind::Expr | Kind::Expr2021 | Kind::Path | Kind::Ty => {}
    }
    let streams = streams.ok_or(NoEnd::NeedsParser)?;
    streams.read(kind, tokens, at)
}

/// Whether rustc does not read a fragment of kind `inner` as the start of one of `kind`, though it may begin with one.
/// `syn` does not know the kind of an invisible group, and reads what is in it. `tests/rustc/starts.txt` shows these.
fn refuses(kind: Kind, inner: Kind) -> bool {
    use Kind::*;
    matches!(
        (kind, inner),
        (Block, Expr | Expr2021 | Literal | Stmt)
            | (
                Meta | Path,
                Expr | Expr2021 | Literal | Pat | PatParam | Stmt
            )
            | (Path, Meta)
            | (Pat | PatParam, Meta | Ty)
            | (Stmt, Guard | Meta | Pat | PatParam | Ty)
    )
}

/// The length of `$x:tt`: a group with all in it, or one token of rustc.
fn tree_len(tokens: &[Token], at: usize) -> usize {
    if tokens[at].opens() {
        group_len(tokens[at..].iter()).expect("the groups of a call are checked before")
    } else {
        joined_len(tokens, at)
    }
}

fn literal(tokens: &[Token], at: usize) -> Result<usize, NoEnd> {
    let minus = usize::from(tokens[at].is_punct('-'));
    let start = Start::of(&tokens[at + minus..]);
    if !start.begins(Kind::Literal) || start.is(&["-"]) {
        let at = at + minus;
        let message = "expected a literal".to_owned();
        return Err(NoEnd::Wrong { at, message });
    }
    Ok(at + minus + tree_len(tokens, at + minus))
}

/// `parse_visibility`, which leaves the `(` of `pub (u8, u8)` to a type.
fn visibility(tokens: &[Token], at: usize) -> usize {
    if tokens[at].0 == Form::FragmentStart(Kind::Vis) {
        return at + tree_len(tokens, at);
    }
    let word =
        |offset: usize, wanted: &[&str]| match tokens.get(at + offset).map(|it| (it, it.kind())) {
            Some((_, Some(TokenKind::Crate(_)))) => wanted.contains(&"crate"),
            Some((token, _)) => token.ident().is_some_and(|text| wanted.contains(&&**text)),
            None => false,
        };
    if !word(0, &["pub"]) {
        return at;
    }
    let bracket = |offset: usize| tokens.get(at + offset).and_then(Token::kind);
    let opens = bracket(1) == Some(&TokenKind::Open(Bracket::Round));
    let closes = bracket(3) == Some(&TokenKind::Close(Bracket::Round));
    if opens && (word(2, &["in"]) || closes && word(2, &["crate", "self", "super"])) {
        return at + 1 + tree_len(tokens, at + 1);
    }
    at + 1
}

fn enter<'a>(stream: &ParseBuffer<'a>, bracket: Bracket) -> syn::Result<ParseBuffer<'a>> {
    let inside;
    match bracket {
        Bracket::Round => drop(syn::parenthesized!(inside in stream)),
        Bracket::Square => drop(syn::bracketed!(inside in stream)),
        Bracket::Curly => drop(syn::braced!(inside in stream)),
    }
    Ok(inside)
}

fn skip_tree(stream: ParseStream) -> syn::Result<()> {
    stream.step(|cursor| match cursor.token_tree() {
        Some((_, rest)) => Ok(((), rest)),
        None => Err(cursor.error("expected a token")),
    })
}

/// Reads on to the end, as [`parse_tokens`](crate::parse_tokens) wants.
pub(crate) fn skip_rest(stream: ParseStream) -> syn::Result<()> {
    while !stream.is_empty() {
        skip_tree(stream)?;
    }
    Ok(())
}

/// A path as a type has it. `syn` leaves out what is behind `Fn` in `Fn(u8) -> u8`.
fn path(stream: ParseStream) -> syn::Result<()> {
    let path = stream.parse()?;
    call_arguments(&path, stream)
}

fn call_arguments(path: &Path, stream: ParseStream) -> syn::Result<()> {
    let last = path.segments.last();
    if last.is_some_and(|last| last.arguments.is_none()) && stream.peek(token::Paren) {
        stream.parse::<ParenthesizedGenericArguments>()?;
    }
    Ok(())
}

/// Also types without `dyn`, as in edition 2018, that `syn` does not read: `Fn(u8) -> u8` and `?Sized`.
fn ty(stream: ParseStream) -> syn::Result<()> {
    if stream.peek(Token![?]) {
        Punctuated::<TypeParamBound, Token![+]>::parse_separated_nonempty(stream)?;
        return Ok(());
    }
    match stream.parse()? {
        Type::Path(path) => call_arguments(&path.path, stream),
        _ => Ok(()),
    }
}

/// For `syn` also `=>` and `==` start with a `=`.
fn has_value(stream: ParseStream) -> bool {
    stream.peek(Token![=]) && !stream.peek(Token![=>]) && !stream.peek(Token![==])
}

fn meta(stream: ParseStream) -> syn::Result<()> {
    let ahead = stream.fork();
    if ahead.call(Path::parse_mod_style).is_ok() && ahead.peek(Token![=]) && !has_value(&ahead) {
        stream.advance_to(&ahead);
        return Ok(());
    }
    stream.parse::<Meta>().map(drop)
}

fn guard(stream: ParseStream) -> syn::Result<()> {
    stream.parse::<Token![if]>()?;
    stream.parse::<Expr>().map(drop)
}

/// A statement without the `;` after it, which `syn` always wants. That of an item belongs to it.
fn statement(stream: ParseStream) -> syn::Result<()> {
    let ahead = stream.fork();
    ahead.call(Attribute::parse_outer)?;
    if ahead.peek(Token![;]) {
        stream.advance_to(&ahead);
        return stream.parse::<Token![;]>().map(drop);
    }
    if ahead.peek(Token![let]) {
        stream.advance_to(&ahead);
        return binding(stream);
    }
    let call = ahead.fork();
    if call.call(Path::parse_mod_style).is_ok() && call.peek(Token![!]) && !call.peek(Token![!=]) {
        call.parse::<Token![!]>()?;
        if call.peek(token::Brace) {
            skip_tree(&call)?;
            let goes_on = call.peek(Token![?]) || call.peek(Token![.]) && !call.peek(Token![..]);
            if !goes_on {
                stream.advance_to(&call);
                return Ok(());
            }
        }
        if !call.peek(Ident) {
            stream.advance_to(&ahead);
            return Expr::parse_with_earlier_boundary_rule(stream).map(drop);
        }
    }
    let item = stream.fork();
    if item.parse::<Item>().is_ok() {
        stream.advance_to(&item);
        return Ok(());
    }
    stream.advance_to(&ahead);
    Expr::parse_with_earlier_boundary_rule(stream).map(drop)
}

/// `let` without its `;`
fn binding(stream: ParseStream) -> syn::Result<()> {
    stream.parse::<Token![let]>()?;
    Pat::parse_multi_with_leading_vert(stream)?;
    if stream.parse::<Option<Token![:]>>()?.is_some() {
        stream.parse::<Type>()?;
    }
    if has_value(stream) {
        stream.parse::<Token![=]>()?;
        stream.parse::<Expr>()?;
        if stream.parse::<Option<Token![else]>>()?.is_some() {
            stream.parse::<Block>()?;
        }
    }
    Ok(())
}

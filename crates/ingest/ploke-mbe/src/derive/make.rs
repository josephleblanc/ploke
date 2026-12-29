//! The tokens of an impl.

use std::sync::LazyLock;

use super::read::{Fault, Param};
use super::{BuiltinDerive, DeriveItem, DerivedImpl, ItemKind};
use crate::error::DeriveFault;
use crate::piece::Piece;
use crate::token::{Bracket, CrateName, Form, Spacing, Token, TokenKind};

/// A trait that a derive implements.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Made {
    Derive(BuiltinDerive),
    /// Tells `core` that a clone is a copy of the bytes.
    TrivialClone,
    /// Allows a constant of the type in a pattern.
    StructuralEq,
}

const COPY: Made = Made::Derive(BuiltinDerive::Copy);

/// The path of the trait, and its methods. `$crate` is `core`.
struct Text {
    path: Vec<Token>,
    methods: Vec<Token>,
}

impl Text {
    fn read(path: &str, methods: &str) -> Self {
        Self {
            path: made(path),
            methods: made(methods),
        }
    }
}

/// Lexed once, since each lexing on a thread that holds spans starts another thread.
struct Texts {
    derives: [Text; BuiltinDerive::ALL.len()],
    trivial_clone: Text,
    structural_eq: Text,
}

static TEXTS: LazyLock<Texts> = LazyLock::new(|| Texts {
    derives: BuiltinDerive::ALL.map(derive_text),
    trivial_clone: Text::read("$crate::clone::TrivialClone", ""),
    structural_eq: Text::read("$crate::marker::StructuralPartialEq", ""),
});

fn derive_text(derive: BuiltinDerive) -> Text {
    let (path, methods) = match derive {
        BuiltinDerive::Clone => (
            "$crate::clone::Clone",
            "#[inline] fn clone(&self) -> Self {}",
        ),
        BuiltinDerive::Copy => ("$crate::marker::Copy", ""),
        BuiltinDerive::Debug => (
            "$crate::fmt::Debug",
            "#[inline] fn fmt(&self, f: &mut $crate::fmt::Formatter) -> $crate::fmt::Result {}",
        ),
        BuiltinDerive::Default => (
            "$crate::default::Default",
            "#[inline] fn default() -> Self {}",
        ),
        BuiltinDerive::Eq => (
            "$crate::cmp::Eq",
            "#[inline] #[doc(hidden)] #[coverage(off)] fn assert_fields_are_eq(&self) {}",
        ),
        BuiltinDerive::Hash => (
            "$crate::hash::Hash",
            "#[inline] fn hash<__H: $crate::hash::Hasher>(&self, state: &mut __H) {}",
        ),
        BuiltinDerive::Ord => (
            "$crate::cmp::Ord",
            "#[inline] fn cmp(&self, other: &Self) -> $crate::cmp::Ordering {}",
        ),
        BuiltinDerive::PartialEq => (
            "$crate::cmp::PartialEq",
            "#[inline] fn eq(&self, other: &Self) -> bool {}",
        ),
        BuiltinDerive::PartialOrd => (
            "$crate::cmp::PartialOrd",
            "#[inline] fn partial_cmp(&self, other: &Self) \
             -> $crate::option::Option<$crate::cmp::Ordering> {}",
        ),
    };
    Text::read(path, methods)
}

/// The tokens of a text of this file, as made ones. The package of `$crate` is filled in later.
fn made(text: &str) -> Vec<Token> {
    let piece = Piece::lex(text, 0).expect("a text of this file");
    let mut tokens = Vec::new();
    for token in piece.tokens() {
        let kind = token.kind().expect("no text has an invisible group");
        if token.ident().is_some_and(|ident| **ident == *"crate") {
            tokens.pop(); // `$`
            tokens.push(Token::made_crate(CrateName::home()));
        } else {
            tokens.push(Token(Form::Made(kind.clone())));
        }
    }
    tokens
}

impl Made {
    fn text(self) -> &'static Text {
        match self {
            Self::Derive(derive) => &TEXTS.derives[derive as usize],
            Self::TrivialClone => &TEXTS.trivial_clone,
            Self::StructuralEq => &TEXTS.structural_eq,
        }
    }

    /// Whether the methods of a packed type copy the fields, since a reference to one is not allowed.
    fn copies_packed(self) -> bool {
        match self {
            Self::Derive(BuiltinDerive::Copy | BuiltinDerive::Default) | Self::StructuralEq => {
                false
            }
            Self::Derive(_) | Self::TrivialClone => true,
        }
    }
}

impl DeriveItem {
    /// `is_copy` tells whether the item has a `derive(Copy)` that rustc has seen.
    pub(super) fn make(
        &self,
        derive: BuiltinDerive,
        is_copy: bool,
        core: &CrateName,
    ) -> Result<Vec<DerivedImpl>, Fault> {
        let is_union = self.kind == ItemKind::Union;
        let takes_unions = matches!(
            derive,
            BuiltinDerive::Clone | BuiltinDerive::Copy | BuiltinDerive::Eq
        );
        if is_union && !takes_unions {
            return Err((None, DeriveFault::Union));
        }
        if let (Some(at), ItemKind::Enum) = (&self.packed, self.kind) {
            return Err((Some(at.clone()), DeriveFault::PackedEnum));
        }
        let own = Made::Derive(derive);
        // The trait and the bounds, without the `Copy` of packed types.
        let mut impls = Vec::new();
        match derive {
            BuiltinDerive::Clone => {
                let has_types = self
                    .params
                    .iter()
                    .any(|it| matches!(it, Param::Type { .. }));
                let copy: &[Made] = if is_union { &[COPY] } else { &[] };
                if is_union || (is_copy && !has_types) {
                    impls.push((Made::TrivialClone, [copy, &[Made::TrivialClone]].concat()));
                }
                impls.push((own, [copy, &[own]].concat()));
            }
            BuiltinDerive::PartialEq => {
                impls.extend([(Made::StructuralEq, vec![own]), (own, vec![own])])
            }
            BuiltinDerive::Default => {
                let has_variant = self.default.clone()?;
                impls.push((own, if has_variant { vec![] } else { vec![own] }));
            }
            _ => impls.push((own, vec![own])),
        }
        let impls = impls.into_iter().map(|(made, mut bounds)| {
            if self.packed.is_some() && made.copies_packed() {
                bounds.push(COPY);
            }
            let tokens = self.impl_tokens(made, &bounds, core)?;
            let is_internal = made != own;
            Ok(DerivedImpl {
                tokens,
                is_internal,
            })
        });
        impls.collect()
    }

    fn impl_tokens(
        &self,
        made: Made,
        bounds: &[Made],
        core: &CrateName,
    ) -> Result<Vec<Token>, Fault> {
        let mut out = Output {
            tokens: Vec::new(),
            core,
        };
        out.attribute(&[word("automatically_derived")]);
        if made == Made::TrivialClone {
            let [open, close] = ends(Bracket::Round);
            out.attribute(&[word("doc"), open, word("hidden"), close]);
        }
        for lint in &self.lints {
            out.attribute(lint);
        }
        if made == Made::TrivialClone {
            out.push(word("unsafe"));
        }
        out.push(word("impl"));
        out.angles(self.params.iter().map(|param| {
            let own_bounds: &[_] = match param {
                Param::Type { .. } => bounds,
                Param::Lifetime { .. } | Param::Const { .. } => &[],
            };
            move |out: &mut Output| out.param(param, own_bounds)
        }));
        out.template(&made.text().path);
        out.push(word("for"));
        out.copy(&self.name);
        let names = self.params.iter().map(Param::name);
        out.angles(names.map(|name| move |out: &mut Output| out.copy(name)));
        let mut predicates = Vec::new();
        for predicate in &self.predicates {
            let mut out = out.empty();
            out.copy(predicate);
            predicates.push(out.tokens);
        }
        let projections = match self.projections.as_ref() {
            Ok(projections) => projections,
            Err(fault) => return Err(fault.clone()),
        };
        // Without a bound there is nothing to say about the type.
        for projection in projections.iter().filter(|_| !bounds.is_empty()) {
            let mut out = out.empty();
            if !projection.lifetimes.is_empty() {
                out.push(word("for"));
                let lifetimes = projection.lifetimes.iter();
                out.angles(lifetimes.map(|it| move |out: &mut Output| out.copy(it)));
            }
            out.copy(&projection.ty);
            out.push(punct(':'));
            out.bounds(bounds, &[]);
            predicates.push(out.tokens);
        }
        if !predicates.is_empty() {
            out.push(word("where"));
            let predicates = predicates.iter();
            out.list(predicates.map(|it| move |out: &mut Output| out.copy(it)));
        }
        let [open, close] = ends(Bracket::Curly);
        out.push(open);
        let is_empty_eq = made == Made::Derive(BuiltinDerive::Eq) && !self.has_fields;
        if !is_empty_eq {
            out.template(&made.text().methods);
        }
        out.push(close);
        Ok(out.tokens)
    }
}

struct Output<'c> {
    tokens: Vec<Token>,
    core: &'c CrateName,
}

impl Output<'_> {
    fn empty(&self) -> Self {
        Self {
            tokens: Vec::new(),
            core: self.core,
        }
    }

    fn push(&mut self, token: Token) {
        self.tokens.push(token);
    }

    fn copy(&mut self, tokens: &[Token]) {
        self.tokens.extend_from_slice(tokens);
    }

    fn template(&mut self, tokens: &[Token]) {
        let filled = tokens.iter().map(|token| match token.kind() {
            Some(TokenKind::Crate(_)) => Token::made_crate(self.core.clone()),
            _ => token.clone(),
        });
        self.tokens.extend(filled);
    }

    fn attribute(&mut self, content: &[Token]) {
        let [open, close] = ends(Bracket::Square);
        self.tokens.extend([punct('#'), open]);
        self.copy(content);
        self.push(close);
    }

    fn list(&mut self, parts: impl Iterator<Item = impl FnOnce(&mut Self)>) {
        for (index, part) in parts.enumerate() {
            if index > 0 {
                self.push(punct(','));
            }
            part(self);
        }
    }

    /// Nothing at all if there is no part.
    fn angles(&mut self, parts: impl Iterator<Item = impl FnOnce(&mut Self)>) {
        let mut parts = parts.peekable();
        if parts.peek().is_some() {
            self.push(punct('<'));
            self.list(parts);
            self.push(punct('>'));
        }
    }

    fn param(&mut self, param: &Param, made: &[Made]) {
        if matches!(param, Param::Const { .. }) {
            self.push(word("const"));
        }
        self.copy(param.name());
        match param {
            Param::Const { ty, .. } => {
                self.push(punct(':'));
                self.copy(ty);
            }
            Param::Lifetime { bounds, .. } | Param::Type { bounds, .. } => {
                if !made.is_empty() || !bounds.is_empty() {
                    self.push(punct(':'));
                    self.bounds(made, bounds);
                }
            }
        }
    }

    fn bounds(&mut self, made: &[Made], written: &[Vec<Token>]) {
        for (index, bound) in made.iter().enumerate() {
            if index > 0 {
                self.push(punct('+'));
            }
            self.template(&bound.text().path);
        }
        for (index, bound) in written.iter().enumerate() {
            if index > 0 || !made.is_empty() {
                self.push(punct('+'));
            }
            self.copy(bound);
        }
    }
}

fn word(text: &str) -> Token {
    Token(Form::Made(TokenKind::Ident(text.into())))
}

fn punct(char: char) -> Token {
    Token(Form::Made(TokenKind::Punct(char, Spacing::Alone)))
}

fn ends(bracket: Bracket) -> [Token; 2] {
    [TokenKind::Open(bracket), TokenKind::Close(bracket)].map(|kind| Token(Form::Made(kind)))
}

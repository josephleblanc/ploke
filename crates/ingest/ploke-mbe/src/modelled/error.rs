//! `Error` of `thiserror`, after `expand.rs`, `prop.rs`, `attr.rs`, `fmt.rs` and `generics.rs` of `thiserror-impl`. The
//! trait has the name that it has in `core`, which both versions only pass on.

use std::collections::BTreeSet;

use proc_macro2::{TokenStream, TokenTree};
use syn::ext::IdentExt as _;
use syn::parse::ParseStream;
use syn::{Attribute, LitStr, Meta, Token as T, Type};

use super::{Generics, arguments, fields_of, in_option, text};
use crate::derive::DeriveError;
use crate::derive::read::{error_at, syntax};
use crate::error::DeriveFault;

const ERROR: &str = "::core::error::Error";
const DISPLAY: &str = "::core::fmt::Display";
const BODY: &str = "{ /* by thiserror */ }";

/// What is written with `{field}`, by the end of what is in the braces. In the order of the bounds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Format {
    Debug,
    Display,
    Octal,
    LowerHex,
    UpperHex,
    Pointer,
    Binary,
    LowerExp,
    UpperExp,
}

impl Format {
    fn of(end: Option<char>) -> Self {
        match end {
            Some('?') => Self::Debug,
            Some('o') => Self::Octal,
            Some('x') => Self::LowerHex,
            Some('X') => Self::UpperHex,
            Some('p') => Self::Pointer,
            Some('b') => Self::Binary,
            Some('e') => Self::LowerExp,
            Some('E') => Self::UpperExp,
            _ => Self::Display,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Debug => "::core::fmt::Debug",
            Self::Display => DISPLAY,
            Self::Octal => "::core::fmt::Octal",
            Self::LowerHex => "::core::fmt::LowerHex",
            Self::UpperHex => "::core::fmt::UpperHex",
            Self::Pointer => "::core::fmt::Pointer",
            Self::Binary => "::core::fmt::Binary",
            Self::LowerExp => "::core::fmt::LowerExp",
            Self::UpperExp => "::core::fmt::UpperExp",
        }
    }
}

/// The `#[error(..)]` of an item or a variant.
#[derive(Clone)]
enum Message {
    Text {
        format: String,
        arguments: TokenStream,
    },
    Transparent,
    /// `fmt = path`
    Function,
}

fn message(attributes: &[Attribute]) -> Result<Option<Message>, DeriveError> {
    let mut found = None;
    for attribute in attributes.iter().filter(|it| it.path().is_ident("error")) {
        let message = attribute.parse_args_with(|input: ParseStream| {
            if input.peek(LitStr) {
                let format = input.parse::<LitStr>()?.value();
                let arguments = input.parse()?;
                return Ok(Message::Text { format, arguments });
            }
            let word: syn::Ident = input.parse()?;
            if word == "transparent" && input.is_empty() {
                return Ok(Message::Transparent);
            }
            if word == "fmt" && input.parse::<Option<T![=]>>()?.is_some() {
                input.parse::<syn::ExprPath>()?;
                return Ok(Message::Function);
            }
            Err(syn::Error::new(
                word.span(),
                "an unknown word in `#[error(..)]`",
            ))
        });
        if found.replace(message.map_err(syntax)?).is_some() {
            let name = "a second `error`".to_string();
            return Err(error_at(attribute, DeriveFault::Attribute { name }));
        }
    }
    Ok(found)
}

struct Field<'a> {
    name: String,
    ty: &'a Type,
    is_generic: bool,
    has: Marks,
}

/// The attributes of a field.
struct Marks {
    source: bool,
    from: bool,
    backtrace: bool,
}

impl<'a> Field<'a> {
    fn new(place: usize, field: &'a syn::Field, params: &[syn::Ident]) -> Self {
        let has = |name: &str| {
            let mut attributes = field.attrs.iter();
            // With arguments it belongs to another derive.
            attributes.any(|it| matches!(&it.meta, Meta::Path(path) if path.is_ident(name)))
        };
        Self {
            name: match &field.ident {
                Some(name) => name.unraw().to_string(),
                None => place.to_string(),
            },
            ty: &field.ty,
            is_generic: is_generic(&field.ty, params),
            has: Marks {
                source: has("source"),
                from: has("from"),
                backtrace: has("backtrace"),
            },
        }
    }

    /// The type of the field, without the `Option` around it.
    fn inner(&self) -> &'a Type {
        in_option(self.ty).unwrap_or(self.ty)
    }

    fn is_backtrace(&self) -> bool {
        let Type::Path(ty) = self.ty else {
            return false;
        };
        let last = ty.path.segments.last();
        last.is_some_and(|last| last.ident == "Backtrace" && last.arguments.is_empty())
    }
}

/// Whether the package sees a type parameter in this type. It looks only at paths, so not into `&T`.
fn is_generic(ty: &Type, params: &[syn::Ident]) -> bool {
    let Type::Path(ty) = ty else {
        return false;
    };
    let front = match &ty.qself {
        Some(own) => is_generic(&own.ty, params),
        None => ty
            .path
            .segments
            .first()
            .is_some_and(|first| first.arguments.is_none() && params.contains(&first.ident)),
    };
    let mut inner = ty.path.segments.iter().filter_map(arguments).flatten();
    front || inner.any(|it| matches!(it, syn::GenericArgument::Type(ty) if is_generic(ty, params)))
}

/// Bounds by type, in the order in which the types were first seen.
#[derive(Default)]
struct Bounds(Vec<(String, Vec<String>)>);

impl Bounds {
    fn add(&mut self, ty: String, bound: &str) {
        let place = self.0.iter().position(|(known, _)| *known == ty);
        let place = place.unwrap_or_else(|| {
            self.0.push((ty, Vec::new()));
            self.0.len() - 1
        });
        let bounds = &mut self.0[place].1;
        if !bounds.iter().any(|known| known == bound) {
            bounds.push(bound.to_string());
        }
    }

    fn after(self, written: &[String]) -> Vec<String> {
        let made = self.0.into_iter();
        let made = made.map(|(ty, bounds)| format!("{ty}: {}", bounds.join(" + ")));
        written.iter().cloned().chain(made).collect()
    }
}

/// The names in `name = value` after the text.
fn named(arguments: &TokenStream) -> Vec<String> {
    let tokens: Vec<_> = arguments.clone().into_iter().collect();
    let is = |token: Option<&TokenTree>, mark: char| matches!(token, Some(TokenTree::Punct(token)) if token.as_char() == mark);
    let names = tokens.iter().enumerate().filter_map(|(at, token)| {
        let TokenTree::Ident(name) = token else {
            return None;
        };
        let is_name = is(tokens.get(at.checked_sub(1)?), ',')
            && is(tokens.get(at + 1), '=')
            && !is(tokens.get(at + 2), '=');
        is_name.then(|| name.unraw().to_string())
    });
    names.collect()
}

/// Which fields the text shows, and how.
fn shown(format: &str, named: &[String], fields: &[Field]) -> BTreeSet<(usize, Format)> {
    let mut found = BTreeSet::new();
    let mut rest = format;
    while let Some(brace) = rest.find('{') {
        rest = &rest[brace + 1..];
        if let Some(after) = rest.strip_prefix('{') {
            rest = after;
            continue;
        }
        let is_part: fn(char) -> bool = match rest.chars().next() {
            Some('0'..='9') => |part| part.is_ascii_digit(),
            Some('a'..='z' | 'A'..='Z' | '_') => |part| part.is_ascii_alphanumeric() || part == '_',
            Some(_) => continue,
            None => break,
        };
        let length = rest.find(|part| !is_part(part)).unwrap_or(rest.len());
        let (name, after) = rest.split_at(length);
        rest = after;
        if named.iter().any(|known| known == name) {
            continue;
        }
        let Some(end) = rest.find('}') else {
            break;
        };
        if let Some(field) = fields.iter().position(|field| field.name == name) {
            found.insert((field, Format::of(rest[..end].chars().next_back())));
        }
    }
    found
}

/// `is_first`: of version 1, where an argument with the name of a field hides it only from the text. `is_marked`: with
/// `#[automatically_derived]`.
pub(super) fn expand(
    item: &syn::DeriveInput,
    is_first: bool,
    is_marked: bool,
) -> Result<String, DeriveError> {
    let generics = Generics::new(&item.generics);
    let own = message(&item.attrs)?;
    let is_enum = matches!(item.data, syn::Data::Enum(_));
    let (mut errors, mut displays) = (Bounds::default(), Bounds::default());
    let (mut has_source, mut has_backtrace) = (false, false);
    let mut has_display = own.is_some();
    let mut is_transparent = is_enum;
    let mut sources = Vec::new();

    for (variant, parts) in fields_of(&item.data)? {
        let fields = parts.iter().enumerate();
        let fields = fields.map(|(place, field)| Field::new(place, field, &generics.types));
        let fields: Vec<_> = fields.collect();
        let written = match variant {
            Some(variant) => message(&variant.attrs)?,
            None => None,
        };
        has_display |= matches!(written, Some(Message::Text { .. } | Message::Function));
        is_transparent &= matches!(written, Some(Message::Transparent));

        let message = written.or_else(|| own.clone());
        let from = fields.iter().find(|field| field.has.from);
        let source = fields
            .iter()
            .find(|field| field.has.from || field.has.source);
        let source = source.or_else(|| fields.iter().find(|field| field.name == "source"));
        let shown = match &message {
            Some(Message::Transparent) => {
                let [field] = &fields[..] else {
                    let fault = DeriveFault::Transparent;
                    return Err(DeriveError { at: None, fault });
                };
                has_source = true;
                if field.is_generic {
                    errors.add(text(field.ty), ERROR);
                }
                BTreeSet::from([(0, Format::Display)])
            }
            message => {
                if let Some(source) = source {
                    has_source = true;
                    if source.is_generic {
                        errors.add(text(source.inner()), &format!("{ERROR} + 'static"));
                    }
                }
                match message {
                    Some(Message::Text { format, arguments }) => {
                        let named = if is_first {
                            Vec::new()
                        } else {
                            named(arguments)
                        };
                        shown(format, &named, &fields)
                    }
                    _ => BTreeSet::new(),
                }
            }
        };
        for (field, format) in shown {
            if fields[field].is_generic {
                displays.add(text(fields[field].ty), format.path());
            }
        }
        has_backtrace |= fields
            .iter()
            .any(|it| it.has.backtrace || it.is_backtrace());
        sources.extend(from.map(|from| text(from.inner())));
    }

    if !generics.types.is_empty() {
        errors.add("Self".to_string(), Format::Debug.path());
        errors.add("Self".to_string(), DISPLAY);
    }
    let start = |trait_name: &str, predicates: &[String]| {
        let header = generics.header(&format!("{trait_name} for "), &item.ident, predicates);
        let mark = if is_marked {
            "#[automatically_derived]"
        } else {
            ""
        };
        format!("{mark} {header}")
    };
    let written = &generics.predicates;
    let mut made = format!("{} {{ ", start(ERROR, &errors.after(written)));
    if has_source {
        made += &format!(
            "fn source(&self) -> ::core::option::Option<&(dyn {ERROR} + 'static)> {BODY} "
        );
    }
    if has_backtrace {
        made += &format!(
            "fn provide<'_request>(&'_request self, request: &mut ::core::error::Request<'_request>) {BODY} "
        );
    }
    made += "}\n";
    if has_display || is_transparent {
        made += &format!(
            "{} {{ fn fmt(&self, __formatter: &mut ::core::fmt::Formatter) -> ::core::fmt::Result {BODY} }}\n",
            start(DISPLAY, &displays.after(written))
        );
    }
    for source in sources {
        made += &format!(
            "{} {{ fn from(source: {source}) -> Self {BODY} }}\n",
            start(&format!("::core::convert::From<{source}>"), written)
        );
    }
    Ok(made)
}

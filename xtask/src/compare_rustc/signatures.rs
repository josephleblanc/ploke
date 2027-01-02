//! What stands before the body of an item, in one form for both sides.
//!
//! A signature is a list of parts, each `name=text`, with a tab before each. An empty part is left out. The text has no
//! spaces but those between two words, no comma before a closing bracket, and no `::` at the start of a path, which
//! ploke does not keep.

use std::cell::RefCell;
use std::collections::HashMap;

use itertools::Itertools;
use quote::ToTokens;
use syn::punctuated::Punctuated;
use syn_parser::parser::code::Front;
use syn_parser::parser::nodes::{
    Abi, AnyNodeId, AnyTypeId, FieldNode, FnHeader, OrdinaryTypeUseId, ParamData, Variadic,
    VariantNode,
};
use syn_parser::parser::type_nodes::{
    AssocValue, Bound, GenericArg, GenericArgs, Polarity, Qualifier, SegmentArgs,
};
use syn_parser::parser::types::{
    GenericParamKind, GenericParamNode, TypeNode, VisibilityKind, WherePredicate,
};

/// The parts that are not empty, as they follow the name of an item.
pub fn signature<const N: usize>(parts: [(&str, String); N]) -> String {
    let parts = parts
        .into_iter()
        .map(|(name, text)| (name, one_form(&text)));
    let parts = parts.filter(|(_, text)| !text.is_empty());
    parts
        .map(|(name, text)| format!("\t{name}={text}"))
        .collect()
}

fn one_form(text: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let all: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < all.len() {
        let c = all[index];
        index += 1;
        let last = out.chars().last();
        if c.is_whitespace() {
            let next = all[index..].iter().copied().find(|c| !c.is_whitespace());
            let is_after = last.is_some_and(is_word);
            if is_after && next.is_some_and(|next| is_word(next) || next == '\'' || next == '"') {
                out.push(' ');
            }
            while all.get(index).is_some_and(|c| c.is_whitespace()) {
                index += 1;
            }
            continue;
        }
        if c == ':' && all.get(index) == Some(&':') {
            index += 1;
            // `<T as Trait>::Out` and `a::b` go on. Otherwise a path starts here
            let word = out.rsplit(|c| !is_word(c)).next().unwrap_or_default();
            if ["as", "dyn", "impl", "mut", "const", "for"].contains(&word) {
                out.push(' ');
            } else if last.is_some_and(|last| is_word(last) || last == '>') {
                out.push_str("::");
            }
            continue;
        }
        if matches!(c, '>' | ')' | '}') && last == Some(',') {
            out.pop();
        }
        out.push(c);
    }
    with_public_names(out.trim_end_matches(',').trim())
}

/// The derives of `serde` and `thiserror` name what they need by a hidden path with their version in it:
/// `_serde::__private230::Result`. ploke gives the item that it is.
fn with_public_names(text: &str) -> String {
    let text = text.replace("_serde::", "serde::");
    let mut parts = text.split("::__private");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let name = part.trim_start_matches(|c: char| c.is_ascii_digit());
        let module = [
            ("::Result", "result"),
            ("::Default", "default"),
            ("::Error", "error"),
        ]
        .into_iter()
        .find(|(start, _)| name.starts_with(start));
        match (
            module,
            out.strip_suffix("serde").or(out.strip_suffix("thiserror")),
        ) {
            (Some((_, module)), Some(before)) => out = format!("{before}core::{module}{name}"),
            _ => out.push_str(&format!("::__private{part}")),
        }
    }
    out
}

// ---- rustc: what `syn` reads in the expanded source ----------------------------------------------

fn text(tokens: &impl ToTokens) -> String {
    tokens.to_token_stream().to_string()
}

/// Traits first, then lifetimes, since ploke keeps two lists.
fn bounds_of<'a>(bounds: impl IntoIterator<Item = &'a syn::TypeParamBound>) -> String {
    let (lifetimes, traits): (Vec<_>, Vec<_>) = bounds
        .into_iter()
        .partition(|bound| matches!(bound, syn::TypeParamBound::Lifetime(_)));
    traits.into_iter().chain(lifetimes).map(text).join("+")
}

pub fn visibility_of(visibility: &syn::Visibility) -> String {
    match visibility {
        syn::Visibility::Restricted(inner) => format!("pub({})", text(&inner.path)),
        other => text(other),
    }
}

fn generics_of(generics: &syn::Generics) -> [(&'static str, String); 2] {
    let params = generics.params.iter().map(|param| match param {
        syn::GenericParam::Lifetime(param) => {
            format!(
                "{}: {}",
                param.lifetime,
                param.bounds.iter().map(|life| life.to_string()).join("+")
            )
        }
        syn::GenericParam::Type(param) => {
            let default = param.default.as_ref().map(|ty| format!("={}", text(ty)));
            let bounds = bounds_of(&param.bounds);
            format!("{}: {bounds}{}", param.ident, default.unwrap_or_default())
        }
        syn::GenericParam::Const(param) => {
            let default = param
                .default
                .as_ref()
                .map(|value| format!("={}", text(value)));
            format!(
                "const {}: {}{}",
                param.ident,
                text(&param.ty),
                default.unwrap_or_default()
            )
        }
    });
    let clause = generics
        .where_clause
        .iter()
        .flat_map(|clause| &clause.predicates);
    let clause = clause.map(|predicate| match predicate {
        syn::WherePredicate::Type(of) => {
            let lifetimes = of.lifetimes.as_ref().map(text).unwrap_or_default();
            format!(
                "{lifetimes} {}: {}",
                text(&of.bounded_ty),
                bounds_of(&of.bounds)
            )
        }
        other => text(other),
    });
    [
        ("generics", params.collect_vec().join(",")),
        ("where", clause.collect_vec().join(",")),
    ]
}

fn parts_of(
    visibility: Option<&syn::Visibility>,
    generics: Option<&syn::Generics>,
) -> [(&'static str, String); 3] {
    let [params, clause] = generics
        .map(generics_of)
        .unwrap_or([("generics", "".into()), ("where", "".into())]);
    [
        ("vis", visibility.map(visibility_of).unwrap_or_default()),
        params,
        clause,
    ]
}

pub fn of_fn(visibility: Option<&syn::Visibility>, sig: &syn::Signature) -> String {
    let words = [
        sig.constness.as_ref().map(text),
        sig.asyncness.as_ref().map(text),
        sig.unsafety.as_ref().map(text),
        sig.abi.as_ref().map(text),
    ];
    let params = sig.inputs.iter().map(|param| match param {
        syn::FnArg::Receiver(param) => {
            // ploke marks `&mut self` as well as `mut self`. The type tells them apart
            let mutable = param.mutability;
            format!(
                "{} self: {}",
                mutable.map(|_| "mut").unwrap_or_default(),
                text(&param.ty)
            )
        }
        syn::FnArg::Typed(param) => {
            let (word, name) = match &*param.pat {
                syn::Pat::Ident(name) => (
                    name.mutability.map(|_| "mut").unwrap_or_default(),
                    name.ident.to_string(),
                ),
                _ => ("", "_".to_string()),
            };
            format!("{word} {name}: {}", text(&param.ty))
        }
    });
    let variadic = sig.variadic.iter().map(|_| "...".to_string());
    let params = params.chain(variadic).join(",");
    let output = match &sig.output {
        syn::ReturnType::Default => String::new(),
        syn::ReturnType::Type(_, ty) => text(ty),
    };
    signature([
        ("words", words.into_iter().flatten().join(" ")),
        ("params", params),
        ("return", output),
    ]) + &*signature(parts_of(visibility, Some(&sig.generics)))
}

fn fields_of(fields: &syn::Fields) -> String {
    let all = fields.iter().map(|field| {
        let name = field
            .ident
            .as_ref()
            .map(|name| format!("{name}: "))
            .unwrap_or_default();
        format!("{} {name}{}", visibility_of(&field.vis), text(&field.ty))
    });
    let all = all.collect_vec().join(",");
    match fields {
        _ if all.is_empty() => String::new(),
        syn::Fields::Named(_) => format!("{{{all}}}"),
        syn::Fields::Unnamed(_) => format!("({all})"),
        syn::Fields::Unit => String::new(),
    }
}

/// The signature of an item in a module. Nothing for modules and macros but their visibility.
pub fn of_item(item: &syn::Item) -> String {
    let list = |all: &Punctuated<syn::Field, syn::Token![,]>| {
        let fields = all.iter().map(|field| {
            let name = field.ident.as_ref().map(|name| format!("{name}: "));
            format!(
                "{} {}{}",
                visibility_of(&field.vis),
                name.unwrap_or_default(),
                text(&field.ty)
            )
        });
        format!("{{{}}}", fields.collect_vec().join(","))
    };
    match item {
        syn::Item::Const(item) => {
            signature([("type", text(&item.ty))])
                + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Static(item) => {
            let word = if matches!(item.mutability, syn::StaticMutability::Mut(_)) {
                "mut"
            } else {
                ""
            };
            signature([("words", word.into()), ("type", text(&item.ty))])
                + &*signature(parts_of(Some(&item.vis), None))
        }
        syn::Item::Enum(item) => {
            let variants = item.variants.iter().map(|variant| {
                let value = variant
                    .discriminant
                    .as_ref()
                    .map(|(_, value)| format!("={}", text(value)));
                format!(
                    "{}{}{}",
                    variant.ident,
                    fields_of(&variant.fields),
                    value.unwrap_or_default()
                )
            });
            signature([("variants", variants.collect_vec().join(","))])
                + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Struct(item) => {
            signature([("fields", fields_of(&item.fields))])
                + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Union(item) => {
            signature([("fields", list(&item.fields.named))])
                + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Type(item) => {
            signature([("type", text(&item.ty))])
                + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Mod(item) => signature(parts_of(Some(&item.vis), None)),
        syn::Item::Fn(item) => of_fn(Some(&item.vis), &item.sig),
        syn::Item::Trait(item) => {
            let words = [
                item.unsafety.as_ref().map(text),
                item.auto_token.as_ref().map(text),
            ];
            signature([
                ("words", words.into_iter().flatten().join(" ")),
                ("supers", bounds_of(&item.supertraits)),
            ]) + &*signature(parts_of(Some(&item.vis), Some(&item.generics)))
        }
        syn::Item::Impl(item) => {
            let of_trait = item.trait_.as_ref().map(|(_, path, _)| text(path));
            signature([
                (
                    "words",
                    item.unsafety.as_ref().map(text).unwrap_or_default(),
                ),
                ("trait", of_trait.unwrap_or_default()),
                ("type", text(&item.self_ty)),
            ]) + &*signature(parts_of(None, Some(&item.generics)))
        }
        _ => String::new(),
    }
}

pub fn of_assoc_const(vis: Option<&syn::Visibility>, ty: &syn::Type) -> String {
    signature([("type", text(ty))]) + &*signature(parts_of(vis, None))
}

pub fn of_assoc_type(
    vis: Option<&syn::Visibility>,
    generics: &syn::Generics,
    bounds: &Punctuated<syn::TypeParamBound, syn::Token![+]>,
    ty: Option<&syn::Type>,
) -> String {
    signature([
        ("bounds", bounds_of(bounds)),
        ("type", ty.map(text).unwrap_or_default()),
    ]) + &*signature(parts_of(vis, Some(generics)))
}

// ---- ploke: from its nodes -----------------------------------------------------------------------

/// The words of `path` as rustc prints them, each with its place in `path`. It has `::` and the name of the library for `$crate`
/// (`convert_dollar_crate` in `rustc_span/src/symbol.rs`), and says nothing of the edition of a `::`.
fn words_of_rustc(path: &[String]) -> impl Iterator<Item = (usize, &str)> {
    let front = path
        .first()
        .map_or(Front::Nothing, |word| Front::of_word(word));
    let words = path.iter().map(String::as_str).enumerate();
    words.filter_map(move |(index, word)| match (front, index) {
        (Front::Root | Front::Packages | Front::Crate, 0) => Some((0, "")),
        (Front::Scope, 0) => None,
        (Front::Nothing | Front::Colons, 0) => Some((0, word)),
        (_, index) => Some((index, word)),
    })
}

/// Prints types from the graph, and remembers each path in them.
pub struct Printer<'a> {
    pub types: HashMap<AnyTypeId, &'a TypeNode>,
    paths: RefCell<Vec<(String, AnyTypeId)>>,
    params: RefCell<HashMap<AnyNodeId, String>>,
}

impl<'a> Printer<'a> {
    pub fn new(types: HashMap<AnyTypeId, &'a TypeNode>) -> Self {
        let (paths, params) = Default::default();
        Self {
            types,
            paths,
            params,
        }
    }

    /// The paths printed since the last call, with the types they are.
    pub fn take_paths(&self) -> Vec<(String, AnyTypeId)> {
        self.paths.take()
    }

    /// The generic parameters of all items printed so far, named as in [`super::links`].
    pub fn take_params(&self) -> HashMap<AnyNodeId, String> {
        self.params.take()
    }

    pub fn visibility(&self, kind: &VisibilityKind) -> String {
        match kind {
            VisibilityKind::Public => "pub".into(),
            VisibilityKind::Crate => "pub(crate)".into(),
            VisibilityKind::Restricted(path) => format!("pub({})", path.join("::")),
            VisibilityKind::Inherited => String::new(),
        }
    }

    pub fn ty(&self, id: OrdinaryTypeUseId) -> String {
        self.any(id.into())
    }

    pub fn any(&self, id: AnyTypeId) -> String {
        let lifetimes = |names: &[String]| names.iter().map(|name| format!("'{name}")).join("+");
        let all = |bounds: &[Bound], names: &[String]| {
            let parts = [self.bounds(bounds), lifetimes(names)];
            parts.into_iter().filter(|part| !part.is_empty()).join("+")
        };
        let mutable =
            |is_mutable: bool, other: &'static str| if is_mutable { "mut " } else { other };
        match self.types[&id] {
            TypeNode::Named(node) => {
                let path = self.path(&node.path, &node.args);
                self.paths.borrow_mut().push((node.path.join("::"), id));
                match &node.qualifier {
                    None => path,
                    Some(Qualifier {
                        self_type,
                        of_trait,
                    }) => {
                        let of_trait = of_trait.map(|id| format!(" as {}", self.any(id.into())));
                        format!(
                            "<{}{}>::{path}",
                            self.ty(*self_type),
                            of_trait.unwrap_or_default()
                        )
                    }
                }
            }
            TypeNode::TraitRef(node) => {
                self.paths.borrow_mut().push((node.path.join("::"), id));
                self.path(&node.path, &node.args)
            }
            TypeNode::Reference(node) => {
                let lifetime = node.lifetime.as_ref().map(|name| format!("'{name} "));
                let word = mutable(node.is_mutable, "");
                format!(
                    "&{}{word}{}",
                    lifetime.unwrap_or_default(),
                    self.ty(node.referenced)
                )
            }
            TypeNode::RawPointer(node) => {
                format!(
                    "*{}{}",
                    mutable(node.is_mutable, "const "),
                    self.ty(node.pointee)
                )
            }
            TypeNode::Slice(node) => format!("[{}]", self.ty(node.element)),
            TypeNode::Array(node) => format!("[{};{}]", self.ty(node.element), node.length),
            TypeNode::Paren(node) => format!("({})", self.ty(node.inner)),
            TypeNode::Tuple(node) => {
                format!(
                    "({})",
                    node.elements.iter().map(|id| self.ty(*id)).join(",")
                )
            }
            TypeNode::Function(node) => {
                let mut params = node.parameters.iter().map(|id| self.ty(*id)).collect_vec();
                params.extend(node.is_variadic.then(|| "...".to_string()));
                let output = node.return_type.map(|id| format!("->{}", self.ty(id)));
                format!(
                    "{}{}{}{}fn({}){}",
                    for_names(&node.for_lifetimes),
                    if node.is_unsafe { "unsafe " } else { "" },
                    if node.is_extern { "extern " } else { "" },
                    node.abi
                        .as_ref()
                        .map(|abi| format!("{abi:?}"))
                        .unwrap_or_default(),
                    params.join(","),
                    output.unwrap_or_default()
                )
            }
            TypeNode::TraitObject(node) => {
                let word = if node.dyn_token { "dyn " } else { "" };
                format!("{word}{}", all(&node.bounds, &node.lifetimes))
            }
            TypeNode::ImplTrait(node) => {
                let captures = node
                    .captures
                    .as_ref()
                    .map(|names| format!("+use<{}>", names.join(",")));
                format!(
                    "impl {}{}",
                    all(&node.bounds, &node.lifetimes),
                    captures.unwrap_or_default()
                )
            }
            TypeNode::Never(_) => "!".into(),
            TypeNode::Inferred(_) => "_".into(),
            TypeNode::Macro(node) => format!("{}!({})", node.name, node.tokens),
        }
    }

    fn path(&self, path: &[String], args: &[SegmentArgs]) -> String {
        let segments = words_of_rustc(path).map(|(index, name)| {
            let args = args.iter().filter(|args| args.segment == index);
            let args = args.map(|args| self.arguments(&args.args)).join("");
            format!("{name}{args}")
        });
        segments.collect_vec().join("::")
    }

    fn arguments(&self, args: &GenericArgs) -> String {
        match args {
            GenericArgs::Fn { inputs, output } => {
                let output = output.map(|id| format!("->{}", self.ty(id)));
                let inputs = inputs.iter().map(|id| self.ty(*id)).join(",");
                format!("({inputs}){}", output.unwrap_or_default())
            }
            GenericArgs::Angle(args) => {
                let args = args.iter().map(|arg| match arg {
                    GenericArg::Lifetime(name) => format!("'{name}"),
                    GenericArg::Type(id) => self.ty(*id),
                    GenericArg::Const(value) => value.clone(),
                    GenericArg::Assoc {
                        name,
                        own_args,
                        value,
                    } => {
                        let name = format!("{name}{}", own_args.as_deref().unwrap_or_default());
                        match value {
                            AssocValue::Type(id) => format!("{name}={}", self.ty(*id)),
                            AssocValue::Const(value) => format!("{name}={value}"),
                            AssocValue::Bounds(id) => {
                                let bounds = self.any(OrdinaryTypeUseId::from(*id).into());
                                format!("{name}: {}", bounds.trim_start_matches("impl "))
                            }
                        }
                    }
                });
                format!("<{}>", args.collect_vec().join(","))
            }
        }
    }

    pub fn bounds(&self, bounds: &[Bound]) -> String {
        let bounds = bounds.iter().map(|bound| {
            let mark = match bound.polarity {
                Polarity::Positive => "",
                Polarity::Maybe => "?",
            };
            format!(
                "{mark}{}{}",
                for_names(&bound.for_lifetimes),
                self.any(bound.trait_ref.into())
            )
        });
        bounds.collect_vec().join("+")
    }

    pub fn with_lifetimes(&self, bounds: &[Bound], lifetimes: &[String]) -> String {
        let lifetimes = lifetimes.iter().map(|name| format!("'{name}"));
        let bounds = Some(self.bounds(bounds)).filter(|text| !text.is_empty());
        bounds.into_iter().chain(lifetimes).collect_vec().join("+")
    }

    pub fn item(
        &self,
        visibility: Option<&VisibilityKind>,
        generics: &[GenericParamNode],
        clause: &[WherePredicate],
    ) -> String {
        for param in generics {
            let name = param.kind.name().unwrap_or_default();
            self.params
                .borrow_mut()
                .insert(param.id.into(), format!("param {name}"));
        }
        let params = generics.iter().map(|param| match &param.kind {
            GenericParamKind::Lifetime { name, bounds } => {
                format!(
                    "'{name}: {}",
                    bounds.iter().map(|name| format!("'{name}")).join("+")
                )
            }
            GenericParamKind::Type {
                name,
                bounds,
                lifetimes,
                default,
            } => {
                let default = default
                    .map(|id| format!("={}", self.ty(id)))
                    .unwrap_or_default();
                format!(
                    "{name}: {}{default}",
                    self.with_lifetimes(bounds, lifetimes)
                )
            }
            GenericParamKind::Const {
                name,
                type_id,
                default,
            } => {
                let default = default
                    .as_ref()
                    .map(|value| format!("={value}"))
                    .unwrap_or_default();
                format!("const {name}: {}{default}", self.ty(*type_id))
            }
        });
        let clause = clause.iter().map(|predicate| match predicate {
            WherePredicate::Type(of) => format!(
                "{} {}: {}",
                for_names(&of.for_lifetimes),
                self.ty(of.subject),
                self.with_lifetimes(&of.bounds, &of.lifetimes)
            ),
            WherePredicate::Lifetime { lifetime, bounds } => {
                format!(
                    "'{lifetime}: {}",
                    bounds.iter().map(|name| format!("'{name}")).join("+")
                )
            }
        });
        signature([
            (
                "vis",
                visibility
                    .map(|kind| self.visibility(kind))
                    .unwrap_or_default(),
            ),
            ("generics", params.collect_vec().join(",")),
            ("where", clause.collect_vec().join(",")),
        ])
    }

    pub fn function(
        &self,
        header: &FnHeader,
        params: (&[ParamData], &Option<Variadic>),
        output: Option<OrdinaryTypeUseId>,
    ) -> String {
        let (params, variadic) = params;
        let abi = match &header.abi {
            Abi::Rust => String::new(),
            Abi::ExternDefault => "extern".into(),
            Abi::Named(name) => format!("extern \"{name}\""),
        };
        let words = [
            (header.is_const, "const"),
            (header.is_async, "async"),
            (header.is_unsafe, "unsafe"),
            (true, abi.as_str()),
        ];
        let params = params.iter().map(|param| {
            let word = if param.is_mutable { "mut" } else { "" };
            let name = match param.is_self {
                true => "self",
                false => param.name.as_deref().unwrap_or("_"),
            };
            format!("{word} {name}: {}", self.ty(param.type_id))
        });
        let output = output.map(|id| self.ty(id)).unwrap_or_default();
        let variadic = variadic.iter().map(|_| "...".to_string());
        signature([
            ("words", self.words(&words)),
            ("params", params.chain(variadic).join(",")),
            ("return", output),
        ])
    }

    /// Those that are there.
    pub fn words(&self, words: &[(bool, &str)]) -> String {
        let there = words.iter().filter(|(is_there, _)| *is_there);
        there.map(|(_, word)| word).join(" ")
    }

    pub fn fields(&self, fields: &[FieldNode]) -> String {
        let all = fields.iter().map(|field| {
            let name = field
                .name
                .as_ref()
                .map(|name| format!("{name}: "))
                .unwrap_or_default();
            format!(
                "{} {name}{}",
                self.visibility(&field.visibility),
                self.ty(field.type_id)
            )
        });
        let all = all.collect_vec().join(",");
        match fields.first().map(|field| field.name.is_some()) {
            None => String::new(),
            Some(true) => format!("{{{all}}}"),
            Some(false) => format!("({all})"),
        }
    }

    pub fn variants(&self, variants: &[VariantNode]) -> String {
        let all = variants.iter().map(|variant| {
            let value = variant
                .discriminant
                .as_ref()
                .map(|value| format!("={value}"));
            let fields = self.fields(&variant.fields);
            format!("{}{fields}{}", variant.name, value.unwrap_or_default())
        });
        all.collect_vec().join(",")
    }
}

fn for_names(names: &[String]) -> String {
    match names.is_empty() {
        true => String::new(),
        false => format!(
            "for<{}> ",
            names.iter().map(|name| format!("'{name}")).join(",")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{one_form, words_of_rustc};

    #[test]
    fn both_sides_come_to_one_form() {
        for (left, right) in [
            (":: core :: fmt :: Result", "core::fmt::Result"),
            ("Vec < & 'a mut T , >", "Vec<&'a mut T>"),
            ("< T as :: a :: B > :: Out", "<T as a::B>::Out"),
            (
                "_serde :: __private230 :: Result < T >",
                "core::result::Result<T>",
            ),
            (
                "& dyn :: thiserror :: __private18 :: Error",
                "&dyn core::error::Error",
            ),
            ("a :: __private1 :: Result", "a::__private1::Result"),
            (
                "unsafe extern \"C\" fn (u8 , ...)",
                "unsafe extern \"C\"fn(u8,...)",
            ),
        ] {
            assert_eq!(one_form(left), right);
            assert_eq!(one_form(right), right);
        }
        assert_ne!(one_form("mut T"), one_form("mutT"));
    }

    /// The places stay those of the path as ploke has it: the generic arguments are known by them.
    #[test]
    fn a_path_has_the_words_of_rustc() {
        for (path, words) in [
            ("a::b", vec![(0, "a"), (1, "b")]),
            ("::a::b", vec![(0, ""), (1, "a"), (2, "b")]),
            ("$root::a::b", vec![(0, ""), (1, "a"), (2, "b")]),
            ("$packages::a::b", vec![(0, ""), (1, "a"), (2, "b")]),
            ("$scope::a::b", vec![(1, "a"), (2, "b")]),
            ("$crate::a::b", vec![(0, ""), (1, "a"), (2, "b")]),
        ] {
            let path: Vec<_> = path.split("::").map(str::to_string).collect();
            assert_eq!(words_of_rustc(&path).collect::<Vec<_>>(), words, "{path:?}");
        }
    }
}

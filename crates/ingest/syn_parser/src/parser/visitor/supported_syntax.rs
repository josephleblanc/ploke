//! Checks a parsed file for syntax the graph cannot represent, before any node is made from it.
//!
//! The visitors and the syn1 converter cannot return errors. Checking first lets them rely on
//! every type and attribute being one they handle, so nothing is replaced or left out silently.

use cfg_expr::Expression;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::Token;
use syn::parse::{ParseStream, Parser};

use super::cfg_evaluator::{ActiveCfg, parse_condition};
use crate::parser::std_source::effect_of;
use crate::parser::utils::{convert_attribute_syn1_to_syn2, unread, variadic_name, variadic_param};

const UNSTABLE_CONST: &str = "`~const` is unstable";

/// Keeps the first error found, and the conditions of `cfg` and `cfg_attr` on items.
#[derive(Default)]
struct Check<'c> {
    /// `None` if only the syntax counts.
    active_cfg: Option<&'c ActiveCfg>,
    error: Option<syn::Error>,
    conditions: Vec<Expression>,
    block_depth: usize,
    has_type_calls: bool,
}

/// What a text is found to have.
#[derive(Debug)]
pub(in crate::parser) struct Checked {
    /// The `cfg` conditions on its items.
    pub(super) conditions: Vec<Expression>,
    /// Whether a macro call stands in the place of a type.
    pub(super) has_type_calls: bool,
}

impl Check<'_> {
    fn is_std(&self) -> bool {
        self.active_cfg.is_some_and(ActiveCfg::is_std)
    }

    fn reject(&mut self, tokens: impl ToTokens, reason: &str) {
        self.error.get_or_insert_with(|| {
            let source = tokens.to_token_stream().to_string();
            syn::Error::new_spanned(tokens, format!("{reason}: `{source}`"))
        });
    }

    fn require<T: syn::parse::Parse>(&mut self, tokens: TokenStream, reason: &str) {
        if syn::parse2::<T>(tokens.clone()).is_err() {
            self.reject(tokens, reason);
        }
    }

    /// Reads with `syn` 2 what `syn` 1 returns as plain tokens, and checks it there.
    fn check_unread<T: syn::parse::Parse>(
        &mut self,
        tokens: TokenStream,
        visit: impl Fn(&mut Self, &T),
        reason: &str,
    ) {
        match syn::parse2::<T>(tokens.clone()) {
            Ok(read) => visit(self, &read),
            Err(_) => self.reject(tokens, reason),
        }
    }

    fn check_cfg(&mut self, attribute: &syn::Attribute) {
        if self.is_std() {
            let names = attribute.path().segments.iter();
            let names: Vec<_> = names.map(|name| name.ident.to_string()).collect();
            if effect_of(&names).is_none() {
                return self.reject(attribute, "unknown attribute");
            }
        }
        let has_attributes = attribute.path().is_ident("cfg_attr");
        if !attribute.path().is_ident("cfg") && !has_attributes {
            return;
        }
        let read = |condition: &str| match self.active_cfg {
            Some(active_cfg) => active_cfg.read(condition),
            None => parse_condition(condition).map(Some),
        };
        let parsed = match &attribute.meta {
            syn::Meta::List(list) => {
                let is_end = |token: &TokenTree| {
                    has_attributes
                        && matches!(token, TokenTree::Punct(punct) if punct.as_char() == ',')
                };
                let tokens = list.tokens.clone().into_iter();
                let condition: TokenStream = tokens.take_while(|token| !is_end(token)).collect();
                read(&condition.to_string())
            }
            _ => Err("expected `(...)`".to_string()),
        };
        match parsed {
            Ok(condition) if self.block_depth == 0 => self.conditions.extend(condition),
            Ok(_) => {}
            Err(reason) => self.reject(attribute, &format!("unsupported condition ({reason})")),
        }
    }

    /// Whether this version of the standard library does not have an item with these attributes.
    fn is_left_out(&self, attributes: &[syn::Attribute]) -> bool {
        let Some(active_cfg) = self.active_cfg.filter(|active_cfg| active_cfg.is_std()) else {
            return false;
        };
        let mut conditions = attributes.iter().filter_map(|attribute| {
            let list = attribute.meta.require_list().ok()?;
            list.path.is_ident("cfg").then(|| list.tokens.to_string())
        });
        conditions.any(|condition| matches!(active_cfg.decide(&condition, false), Ok((false, _))))
    }

    fn finish(self) -> Result<Checked, syn::Error> {
        let checked = Checked {
            conditions: self.conditions,
            has_type_calls: self.has_type_calls,
        };
        self.error.map_or(Ok(checked), Err)
    }
}

/// Checks a file parsed for edition 2018 or later.
#[cfg(any(test, not(feature = "cfg_eval")))]
pub(in crate::parser) fn check_file(file: &syn::File) -> Result<Checked, syn::Error> {
    let mut check = Check::default();
    syn::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// The same, with the names in conditions. In the standard library nothing may be left that `syn` returns as plain
/// tokens: ploke would not see it.
pub(super) fn check_file_for(
    active_cfg: &ActiveCfg,
    file: &syn::File,
) -> Result<Checked, syn::Error> {
    let mut check = Check {
        active_cfg: Some(active_cfg),
        ..Check::default()
    };
    syn::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// Checks a type that a macro call made.
pub(in crate::parser) fn check_type(ty: &syn::Type) -> Result<(), syn::Error> {
    let mut check = Check::default();
    syn::visit::Visit::visit_type(&mut check, ty);
    check.finish().map(|_| ())
}

/// Checks a file parsed for edition 2015, including that it converts to `syn` 2.
pub(super) fn check_file_syn1(file: &syn1::File) -> Result<Checked, syn::Error> {
    let mut check = Check::default();
    syn1::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// The bound in `~const Tr`, which `syn` returns as plain tokens.
pub(super) fn tilde_const_bound(tokens: &TokenStream) -> Option<syn::TraitBound> {
    let parse = |input: ParseStream| {
        let content;
        let input = if input.peek(syn::token::Paren) {
            syn::parenthesized!(content in input);
            &content
        } else {
            input
        };
        input.parse::<Token![~]>()?;
        input.parse::<Token![const]>()?;
        input.parse::<syn::TraitBound>()
    };
    parse.parse2(tokens.clone()).ok()
}

/// An item of an `extern` block, if the graph can represent it, and whether it is marked `safe`. `syn` returns
/// `safe fn` as plain tokens.
pub(in crate::parser) fn known_foreign_item(
    item: &syn::ForeignItem,
) -> Option<(syn::ForeignItem, bool)> {
    use syn::ForeignItem::*;
    match item {
        Fn(_) | Static(_) | Type(_) | Macro(_) => Some((item.clone(), false)),
        Verbatim(tokens) => {
            let mut tokens: Vec<_> = tokens.clone().into_iter().collect();
            let is_word = |token: &TokenTree, words: [&str; 2]| matches!(token, TokenTree::Ident(word) if words.iter().any(|known| word == known));
            let mut places = tokens.iter();
            let keyword = places.position(|token| is_word(token, ["fn", "static"]))?;
            let mut places = tokens[..keyword].iter();
            let safety = places.position(|token| is_word(token, ["safe", "unsafe"]))?;
            let is_safe = is_word(&tokens.remove(safety), ["safe"; 2]);
            let plain = syn::parse2(tokens.into_iter().collect()).ok()?;
            matches!(plain, Fn(_) | Static(_)).then_some((plain, is_safe))
        }
        _ => None,
    }
}

/// What `syn` returns as plain tokens, and only the standard library has.
pub(super) enum StdItem {
    Macro(MacroItem),
    /// `#[rustc_intrinsic] fn name();`: the compiler has the body. The one here is empty. That it is none is only said
    /// by the attribute, which is required.
    Intrinsic(Box<syn::ItemFn>),
}

impl StdItem {
    pub fn read(item: &TokenStream) -> Option<Self> {
        if let Some(definition) = MacroItem::read(item) {
            return Some(Self::Macro(definition));
        }
        let parse = |input: ParseStream| {
            let attrs = input.call(syn::Attribute::parse_outer)?;
            let (vis, sig) = (input.parse()?, input.parse()?);
            let end: Token![;] = input.parse()?;
            let mut braces =
                proc_macro2::Group::new(proc_macro2::Delimiter::Brace, TokenStream::new());
            braces.set_span(end.span);
            let block = Box::new(syn::parse2(TokenTree::from(braces).into())?);
            Ok(syn::ItemFn {
                attrs,
                vis,
                sig,
                block,
            })
        };
        let function = parse.parse2(item.clone()).ok()?;
        let mut paths = function.attrs.iter().map(syn::Attribute::path);
        let is_intrinsic = paths.any(|path| path.is_ident("rustc_intrinsic"));
        is_intrinsic.then(|| Self::Intrinsic(Box::new(function)))
    }
}

/// `trait Thin = Pointee<Metadata = ()>;` as the two items that mean the same: a trait with these bounds above it, and an impl
/// for each type that has them (`confirm_trait_alias_candidate` of rustc). Only the standard library has such an item.
pub(super) fn items_of_alias(
    alias: &syn::ItemTraitAlias,
) -> syn::Result<(syn::ItemTrait, syn::ItemImpl)> {
    let syn::ItemTraitAlias {
        attrs,
        vis,
        ident,
        generics,
        bounds,
        ..
    } = alias;
    let (params, args, predicates) = generics.split_for_impl();
    let span = ident.span();
    let of_trait = quote::quote_spanned! { span =>
        #(#attrs)* #vis trait #ident #params: #bounds #predicates {}
    };
    let mut generics = generics.clone();
    let any = quote::quote_spanned! { span => Any: ?Sized + #bounds };
    generics.params.push(syn::parse2(any)?);
    let (params, _, _) = generics.split_for_impl();
    let of_all = quote::quote_spanned! { span => impl #params #ident #args for Any #predicates {} };
    Ok((syn::parse2(of_trait)?, syn::parse2(of_all)?))
}

/// `macro name(..) { .. }`, or `macro name { (..) => { .. } .. }`. Only the standard library has them. `syn` returns
/// them as plain tokens.
pub(super) struct MacroItem {
    pub attrs: Vec<syn::Attribute>,
    pub vis: syn::Visibility,
    pub name: syn::Ident,
    /// What stands after the name.
    pub body: String,
    /// The matcher and the body of the only rule, or what stands in the brackets around several, by its bytes.
    pub rules: std::ops::Range<usize>,
}

impl MacroItem {
    pub fn read(item: &TokenStream) -> Option<Self> {
        let parse = |input: ParseStream| {
            let attrs = input.call(syn::Attribute::parse_outer)?;
            let vis = input.parse()?;
            input.parse::<Token![macro]>()?;
            let name = input.parse()?;
            let first: proc_macro2::Group = input.parse()?;
            let (open, close) = (first.span_open(), first.span_close());
            let (body, rules) = match input.is_empty() {
                true => {
                    let rules = open.byte_range().end..close.byte_range().start;
                    (first.to_string(), rules)
                }
                false => {
                    let second: proc_macro2::Group = input.parse()?;
                    let end = second.span_close().byte_range().end;
                    (format!("{first} {second}"), open.byte_range().start..end)
                }
            };
            Ok(Self {
                attrs,
                vis,
                name,
                body,
                rules,
            })
        };
        parse.parse2(item.clone()).ok()
    }
}

/// As [`known_foreign_item`], for edition 2015.
pub(super) fn known_foreign_item_syn1(item: &syn1::ForeignItem) -> Option<syn1::ForeignItem> {
    use syn1::ForeignItem::*;
    matches!(item, Fn(_) | Static(_) | Type(_) | Macro(_)).then(|| item.clone())
}

/// A method without a body in an `impl`, such as a signal under `#[zbus(signal)]`. rustc parses it and refuses it only when
/// no macro has replaced it. `syn` 1 reads it too, and `syn` 2 returns it as plain tokens.
pub(super) struct BareMethod {
    pub attrs: Vec<syn::Attribute>,
    pub vis: syn::Visibility,
    defaultness: Option<Token![default]>,
    pub sig: syn::Signature,
    semi: Token![;],
}

impl BareMethod {
    pub fn read(item: &TokenStream) -> Option<Self> {
        let parse = |input: ParseStream| {
            Ok(Self {
                attrs: input.call(syn::Attribute::parse_outer)?,
                vis: input.parse()?,
                defaultness: input.parse()?,
                sig: input.parse()?,
                semi: input.parse()?,
            })
        };
        parse.parse2(item.clone()).ok()
    }
}

/// As `syn` writes the methods that it knows, because hashes are made from this.
impl ToTokens for BareMethod {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let Self {
            attrs,
            vis,
            defaultness,
            sig,
            semi,
        } = self;
        tokens.extend(quote::quote!(#(#attrs)* #vis #defaultness #sig #semi));
    }
}

/// Whether a method of an `impl` is only `fn name();`, which the source has in place of a block.
pub(super) fn is_without_body_syn1(method: &syn1::ImplItemMethod) -> bool {
    let last = method.to_token_stream().into_iter().last();
    matches!(last, Some(TokenTree::Punct(_)))
}

impl<'ast> syn::visit::Visit<'ast> for Check<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        match item {
            syn::Item::Verbatim(tokens) if self.is_std() => match StdItem::read(tokens) {
                Some(StdItem::Macro(definition)) => {
                    for attribute in &definition.attrs {
                        self.visit_attribute(attribute);
                    }
                }
                Some(StdItem::Intrinsic(function)) => self.visit_item_fn(&function),
                None => self.reject(item, "unsupported item"),
            },
            // rustc does not look at the conditions in there either. Those of the tests are declared nowhere.
            syn::Item::Mod(module) if self.is_left_out(&module.attrs) => {}
            _ => syn::visit::visit_item(self, item),
        }
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        match item {
            syn::TraitItem::Verbatim(_) if self.is_std() => {
                self.reject(item, "unsupported item in a trait")
            }
            _ => syn::visit::visit_trait_item(self, item),
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let syn::ImplItem::Verbatim(tokens) = item else {
            return syn::visit::visit_impl_item(self, item);
        };
        if self.is_std() {
            return self.reject(item, "unsupported item in an impl");
        }
        if let Some(method) = BareMethod::read(tokens) {
            for attribute in &method.attrs {
                self.visit_attribute(attribute);
            }
            self.visit_signature(&method.sig);
        }
    }

    fn visit_foreign_item(&mut self, item: &'ast syn::ForeignItem) {
        match known_foreign_item(item) {
            Some((known, _)) => syn::visit::visit_foreign_item(self, &known),
            None => self.reject(item, "unsupported item in an `extern` block"),
        }
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        self.check_cfg(attribute);
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.block_depth += 1;
        syn::visit::visit_block(self, block);
        self.block_depth -= 1;
    }

    fn visit_type(&mut self, ty: &'ast syn::Type) {
        use syn::Type::*;
        self.has_type_calls |= matches!(ty, Macro(_));
        match ty {
            Array(_) | BareFn(_) | Group(_) | ImplTrait(_) | Infer(_) | Macro(_) | Never(_)
            | Paren(_) | Path(_) | Ptr(_) | Reference(_) | Slice(_) | TraitObject(_) | Tuple(_) => {
                syn::visit::visit_type(self, ty)
            }
            _ => self.reject(ty, "unsupported type"),
        }
    }

    fn visit_generic_argument(&mut self, argument: &'ast syn::GenericArgument) {
        use syn::GenericArgument::*;
        match argument {
            Lifetime(_) | Type(_) | Const(_) | AssocType(_) | AssocConst(_) | Constraint(_) => {
                syn::visit::visit_generic_argument(self, argument)
            }
            _ => self.reject(argument, "unsupported generic argument"),
        }
    }

    fn visit_type_param_bound(&mut self, bound: &'ast syn::TypeParamBound) {
        use syn::TypeParamBound::*;
        match bound {
            Trait(_) | Lifetime(_) | PreciseCapture(_) => {
                syn::visit::visit_type_param_bound(self, bound)
            }
            // `type_processing` can store it, but the stable rustc refuses it
            Verbatim(tokens) if tilde_const_bound(tokens).is_some() => {
                self.reject(bound, UNSTABLE_CONST)
            }
            _ => self.reject(bound, "unsupported bound"),
        }
    }

    fn visit_where_predicate(&mut self, predicate: &'ast syn::WherePredicate) {
        match predicate {
            syn::WherePredicate::Lifetime(_) | syn::WherePredicate::Type(_) => {
                syn::visit::visit_where_predicate(self, predicate)
            }
            _ => self.reject(predicate, "unsupported `where` predicate"),
        }
    }
}

impl<'ast> syn1::visit::Visit<'ast> for Check<'_> {
    fn visit_foreign_item(&mut self, item: &'ast syn1::ForeignItem) {
        match known_foreign_item_syn1(item) {
            Some(_) => syn1::visit::visit_foreign_item(self, item),
            None => self.reject(item, "unsupported item in an `extern` block"),
        }
    }

    fn visit_signature(&mut self, signature: &'ast syn1::Signature) {
        let mut known = signature.clone();
        if let Some(variadic) = variadic_param(signature) {
            for attribute in &variadic.attrs {
                self.visit_attribute(attribute);
            }
            known.inputs.pop();
        }
        syn1::visit::visit_signature(self, &known);
    }

    fn visit_block(&mut self, block: &'ast syn1::Block) {
        self.block_depth += 1;
        syn1::visit::visit_block(self, block);
        self.block_depth -= 1;
    }

    fn visit_type(&mut self, ty: &'ast syn1::Type) {
        use syn1::Type::*;
        self.has_type_calls |= matches!(ty, Macro(_));
        match ty {
            Array(_) | BareFn(_) | Group(_) | ImplTrait(_) | Infer(_) | Macro(_) | Never(_)
            | Paren(_) | Path(_) | Ptr(_) | Reference(_) | Slice(_) | TraitObject(_) | Tuple(_) => {
                syn1::visit::visit_type(self, ty)
            }
            _ => self.reject(ty, "unsupported type"),
        }
    }

    fn visit_type_array(&mut self, array: &'ast syn1::TypeArray) {
        self.require::<syn::Expr>(array.len.to_token_stream(), "unsupported array length");
        syn1::visit::visit_type_array(self, array);
    }

    fn visit_type_bare_fn(&mut self, pointer: &'ast syn1::TypeBareFn) {
        let mut known = pointer.clone();
        if variadic_name(pointer).is_some() {
            known.inputs.pop();
        }
        syn1::visit::visit_type_bare_fn(self, &known);
    }

    fn visit_bound_lifetimes(&mut self, names: &'ast syn1::BoundLifetimes) {
        self.require::<syn::BoundLifetimes>(names.to_token_stream(), "unsupported `for<..>`");
        syn1::visit::visit_bound_lifetimes(self, names);
    }

    fn visit_type_param(&mut self, param: &'ast syn1::TypeParam) {
        if unread::in_param(param) {
            let visit =
                |check: &mut Self, param: &_| syn::visit::Visit::visit_type_param(check, param);
            return self.check_unread(param.to_token_stream(), visit, "unsupported bound");
        }
        syn1::visit::visit_type_param(self, param);
    }

    fn visit_generic_argument(&mut self, argument: &'ast syn1::GenericArgument) {
        if unread::in_argument(argument) {
            let visit =
                |check: &mut Self, of: &_| syn::visit::Visit::visit_generic_argument(check, of);
            let reason = "unsupported generic argument";
            return self.check_unread(argument.to_token_stream(), visit, reason);
        }
        if let syn1::GenericArgument::Const(expr) = argument {
            self.require::<syn::Expr>(expr.to_token_stream(), "unsupported const argument");
        }
        syn1::visit::visit_generic_argument(self, argument);
    }

    fn visit_const_param(&mut self, param: &'ast syn1::ConstParam) {
        if let Some(value) = &param.default {
            self.require::<syn::Expr>(value.to_token_stream(), "unsupported default");
        }
        syn1::visit::visit_const_param(self, param);
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn1::TraitBound) {
        if unread::in_bound(bound) {
            return self.reject(bound, UNSTABLE_CONST);
        }
        self.require::<syn::TypeParamBound>(bound.to_token_stream(), "unsupported trait bound");
        syn1::visit::visit_trait_bound(self, bound);
    }

    fn visit_attribute(&mut self, attribute: &'ast syn1::Attribute) {
        match convert_attribute_syn1_to_syn2(attribute) {
            Ok(attribute) => self.check_cfg(&attribute),
            Err(_) => self.reject(attribute, "unsupported attribute"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_type_is_an_error_with_its_location() {
        let file = syn::parse_file("pub fn ok(_: &[u8]) {}\npub fn f(_: dyn* Send) {}\n").unwrap();
        let error = check_file(&file).unwrap_err();
        assert_eq!(error.to_string(), "unsupported type: `dyn * Send`");
        assert_eq!(error.span().start().line, 2);
    }

    #[test]
    fn unsupported_bound_is_an_error() {
        let source = "pub fn ok() {}\npub fn f<T: ~const Default>(_: T) {}\n";
        let error = check_file(&syn::parse_file(source).unwrap()).unwrap_err();
        let legacy = check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap_err();
        for error in [error, legacy] {
            let expected = "`~const` is unstable: `~ const Default`";
            assert_eq!(error.to_string(), expected);
            assert_eq!(error.span().start().line, 2);
        }
    }

    #[test]
    fn edition_2015_attribute_that_does_not_convert_is_an_error() {
        let file =
            syn1::parse_file("#[cfg(unix)]\npub fn ok() {}\n#[cfg unix]\npub fn f() {}\n").unwrap();
        let error = check_file_syn1(&file).unwrap_err();
        assert_eq!(error.to_string(), "unsupported attribute: `# [cfg unix]`");
        assert_eq!(error.span().start().line, 3);
    }

    #[test]
    fn malformed_condition_is_an_error_in_both_editions() {
        let source = "#[cfg(unix)]\npub fn ok() {}\n#[cfg(not(unix, windows))]\npub fn f() {}\n";
        let error = check_file(&syn::parse_file(source).unwrap()).unwrap_err();
        let legacy = check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap_err();
        assert_eq!(error.span().start().line, 3);
        for message in [error.to_string(), legacy.to_string()] {
            assert!(message.starts_with("unsupported condition"), "{message}");
        }
    }

    #[test]
    fn only_conditions_on_items_are_returned() {
        let source = "#[cfg(on_item)]\npub fn f() {\n    #[cfg(in_body)]\n    let _x = 1;\n}\n";
        assert_eq!(
            check_file(&syn::parse_file(source).unwrap())
                .unwrap()
                .conditions
                .len(),
            1
        );
        let legacy = check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap();
        assert_eq!(legacy.conditions.len(), 1);
    }

    #[test]
    fn supported_syntax_passes_in_both_editions() {
        let source = "#[derive(Debug)]\n#[doc = \"d\"]\npub struct S<T: ?Sized>([u8; 1 + 2], Box<T>);\n\
                      pub fn f(_: *const u8, _: fn(u8) -> !, _: (u8, &str), _: m!()) {}\n";
        check_file(&syn::parse_file(source).unwrap()).unwrap();
        check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap();
    }

    #[test]
    fn only_the_last_parameter_is_variadic() {
        for parameters in ["a: ..., u8: u8", "..., a: u8", "a: ..., ..."] {
            let source = format!("unsafe extern \"C\" fn f({parameters}) {{}}\n");
            assert!(syn::parse_file(&source).is_err(), "{source}");
            let error = check_file_syn1(&syn1::parse_file(&source).unwrap()).unwrap_err();
            assert_eq!(error.to_string(), "unsupported type: `...`", "{source}");
        }
        for parameters in ["a: ...", "a: ...,", "u: u8, ...", "u: u8, ...,"] {
            let source = format!("unsafe extern \"C\" fn f({parameters}) {{}}\n");
            check_file(&syn::parse_file(&source).unwrap()).expect("edition 2021");
            check_file_syn1(&syn1::parse_file(&source).unwrap()).expect("edition 2015");
        }
    }
}

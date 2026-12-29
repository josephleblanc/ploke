//! Checks a parsed file for syntax the graph cannot represent, before any node is made from it.
//!
//! The visitors and the syn1 converter cannot return errors. Checking first lets them rely on
//! every type and attribute being one they handle, so nothing is replaced or left out silently.

use cfg_expr::Expression;
use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::Token;
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;

use super::cfg_evaluator::parse_condition;
use crate::parser::utils::{convert_attribute_syn1_to_syn2, variadic_name, variadic_param};

/// Keeps the first error found, and the conditions of `cfg` and `cfg_attr` on items.
#[derive(Default)]
struct Check {
    error: Option<syn::Error>,
    conditions: Vec<Expression>,
    block_depth: usize,
}

impl Check {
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

    fn check_cfg(&mut self, attribute: &syn::Attribute) {
        let has_attributes = attribute.path().is_ident("cfg_attr");
        if !attribute.path().is_ident("cfg") && !has_attributes {
            return;
        }
        let parsed = match &attribute.meta {
            syn::Meta::List(list) => {
                let is_end = |token: &TokenTree| {
                    has_attributes
                        && matches!(token, TokenTree::Punct(punct) if punct.as_char() == ',')
                };
                let tokens = list.tokens.clone().into_iter();
                let condition: TokenStream = tokens.take_while(|token| !is_end(token)).collect();
                parse_condition(&condition.to_string())
            }
            _ => Err("expected `(...)`".to_string()),
        };
        match parsed {
            Ok(condition) if self.block_depth == 0 => self.conditions.push(condition),
            Ok(_) => {}
            Err(reason) => self.reject(attribute, &format!("unsupported condition ({reason})")),
        }
    }

    /// `syn` reads `use<'a>` in the bounds of an item, and only an `impl` type may have it.
    fn reject_captures(&mut self, bounds: &Punctuated<syn::TypeParamBound, Token![+]>) {
        for bound in bounds {
            if matches!(bound, syn::TypeParamBound::PreciseCapture(_)) {
                self.reject(bound, "unsupported bound");
            }
        }
    }

    fn finish(self) -> Result<Vec<Expression>, syn::Error> {
        self.error.map_or(Ok(self.conditions), Err)
    }
}

/// Checks a file parsed for edition 2018 or later. Returns the `cfg` conditions on its items.
pub(super) fn check_file(file: &syn::File) -> Result<Vec<Expression>, syn::Error> {
    let mut check = Check::default();
    syn::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// Checks a file parsed for edition 2015, including that it converts to `syn` 2.
pub(super) fn check_file_syn1(file: &syn1::File) -> Result<Vec<Expression>, syn::Error> {
    let mut check = Check::default();
    syn1::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// The bound in `~const Tr`, which `syn` returns as plain tokens.
pub(super) fn tilde_const_bound(tokens: &TokenStream) -> Option<syn::TraitBound> {
    let parse = |input: ParseStream| {
        let content;
        let (paren_token, input) = if input.peek(syn::token::Paren) {
            (Some(syn::parenthesized!(content in input)), &content)
        } else {
            (None, input)
        };
        input.parse::<Token![~]>()?;
        input.parse::<Token![const]>()?;
        let mut bound: syn::TraitBound = input.parse()?;
        bound.paren_token = paren_token;
        Ok(bound)
    };
    parse.parse2(tokens.clone()).ok()
}

/// An item of an `extern` block, if the graph can represent it, and whether it is marked `safe`. `syn` returns
/// `safe fn` as plain tokens.
pub(super) fn known_foreign_item(item: &syn::ForeignItem) -> Option<(syn::ForeignItem, bool)> {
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

/// The same for edition 2015.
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

impl<'ast> syn::visit::Visit<'ast> for Check {
    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let syn::ImplItem::Verbatim(tokens) = item else {
            return syn::visit::visit_impl_item(self, item);
        };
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

    fn visit_type_param_bound(&mut self, bound: &'ast syn::TypeParamBound) {
        let syn::TypeParamBound::Verbatim(tokens) = bound else {
            return syn::visit::visit_type_param_bound(self, bound);
        };
        match tilde_const_bound(tokens) {
            Some(bound) => syn::visit::visit_trait_bound(self, &bound),
            None => self.reject(bound, "unsupported bound"),
        }
    }

    fn visit_where_predicate(&mut self, predicate: &'ast syn::WherePredicate) {
        match predicate {
            syn::WherePredicate::Type(_) | syn::WherePredicate::Lifetime(_) => {
                syn::visit::visit_where_predicate(self, predicate)
            }
            _ => self.reject(predicate, "unsupported predicate"),
        }
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        self.reject_captures(&item.supertraits);
        syn::visit::visit_item_trait(self, item);
    }

    fn visit_trait_item_type(&mut self, item: &'ast syn::TraitItemType) {
        self.reject_captures(&item.bounds);
        syn::visit::visit_trait_item_type(self, item);
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.block_depth += 1;
        syn::visit::visit_block(self, block);
        self.block_depth -= 1;
    }

    fn visit_type(&mut self, ty: &'ast syn::Type) {
        use syn::Type::*;
        match ty {
            Array(_) | BareFn(_) | Group(_) | ImplTrait(_) | Infer(_) | Macro(_) | Never(_)
            | Paren(_) | Path(_) | Ptr(_) | Reference(_) | Slice(_) | TraitObject(_) | Tuple(_) => {
                syn::visit::visit_type(self, ty)
            }
            _ => self.reject(ty, "unsupported type"),
        }
    }
}

impl<'ast> syn1::visit::Visit<'ast> for Check {
    fn visit_foreign_item(&mut self, item: &'ast syn1::ForeignItem) {
        match known_foreign_item_syn1(item) {
            Some(_) => syn1::visit::visit_foreign_item(self, item),
            None => self.reject(item, "unsupported item in an `extern` block"),
        }
    }

    fn visit_block(&mut self, block: &'ast syn1::Block) {
        self.block_depth += 1;
        syn1::visit::visit_block(self, block);
        self.block_depth -= 1;
    }

    fn visit_type(&mut self, ty: &'ast syn1::Type) {
        use syn1::Type::*;
        match ty {
            Array(_) | BareFn(_) | Group(_) | ImplTrait(_) | Infer(_) | Macro(_) | Never(_)
            | Paren(_) | Path(_) | Ptr(_) | Reference(_) | Slice(_) | TraitObject(_) | Tuple(_) => {
                syn1::visit::visit_type(self, ty)
            }
            _ => self.reject(ty, "unsupported type"),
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

    fn visit_type_bare_fn(&mut self, pointer: &'ast syn1::TypeBareFn) {
        let mut known = pointer.clone();
        if variadic_name(pointer).is_some() {
            known.inputs.pop();
        }
        syn1::visit::visit_type_bare_fn(self, &known);
    }

    fn visit_bound_lifetimes(&mut self, binder: &'ast syn1::BoundLifetimes) {
        self.require::<syn::BoundLifetimes>(binder.to_token_stream(), "unsupported binder");
    }

    fn visit_type_array(&mut self, array: &'ast syn1::TypeArray) {
        self.require::<syn::Expr>(array.len.to_token_stream(), "unsupported array length");
        syn1::visit::visit_type_array(self, array);
    }

    fn visit_generic_argument(&mut self, argument: &'ast syn1::GenericArgument) {
        if let syn1::GenericArgument::Const(expr) = argument {
            self.require::<syn::Expr>(expr.to_token_stream(), "unsupported const argument");
        }
        syn1::visit::visit_generic_argument(self, argument);
    }

    fn visit_const_param(&mut self, param: &'ast syn1::ConstParam) {
        if let Some(default) = &param.default {
            self.require::<syn::Expr>(default.to_token_stream(), "unsupported default of a const");
        }
        syn1::visit::visit_const_param(self, param);
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn1::TraitBound) {
        // `syn` 2 reads the parentheses with the list of bounds.
        let mut inner = bound.clone();
        inner.paren_token = None;
        self.require::<syn::TraitBound>(inner.to_token_stream(), "unsupported trait bound");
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
    fn edition_2015_attribute_that_does_not_convert_is_an_error() {
        let file =
            syn1::parse_file("#[cfg(unix)]\npub fn ok() {}\n#[cfg unix]\npub fn f() {}\n").unwrap();
        let error = check_file_syn1(&file).unwrap_err();
        assert_eq!(error.to_string(), "unsupported attribute: `# [cfg unix]`");
        assert_eq!(error.span().start().line, 3);
    }

    /// `syn` refuses most of these, but not all.
    #[test]
    fn captured_names_are_only_for_impl() {
        let is_accepted =
            |source: &str| syn::parse_file(source).is_ok_and(|file| check_file(&file).is_ok());
        assert!(is_accepted("fn f<'a>() -> impl Send + use<'a> {}"));
        for source in [
            "trait Tr: use<> {}",
            "trait Tr { type Out: use<>; }",
            "fn f<T: use<>>() {}",
            "fn f<T>() where T: use<> {}",
            "fn f(_: &dyn use<>) {}",
            "fn f(_: impl Tr<Out: use<>>) {}",
        ] {
            assert!(!is_accepted(source), "{source}");
        }
    }

    #[test]
    fn binders_have_only_lifetimes() {
        for source in [
            "fn f(_: for<T> fn(T)) {}",
            "fn f(_: &dyn for<T> Fn(T)) {}",
            "fn f() where for<T> T: Tr {}",
            "fn f(_: for<'a: 'b> fn(&'a u8)) {}",
            "fn f() where for<'a: 'b> &'a u8: Tr {}",
        ] {
            let file = syn::parse_file(source);
            assert!(
                file.is_err() || check_file(&file.unwrap()).is_err(),
                "{source}"
            );
            let file = syn1::parse_file(source);
            assert!(
                file.is_err() || check_file_syn1(&file.unwrap()).is_err(),
                "2015: {source}"
            );
        }
    }

    #[test]
    fn only_the_last_parameter_is_variadic() {
        let source = "fn f(_: unsafe extern \"C\" fn(a: ..., u8)) {}\n";
        assert!(syn::parse_file(source).is_err());
        let error = check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap_err();
        assert_eq!(error.to_string(), "unsupported type: `...`");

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

    #[test]
    fn edition_2015_refuses_tilde_const() {
        let file = syn1::parse_file("fn f<T: ~const Tr>() {}\n").unwrap();
        let error = check_file_syn1(&file).unwrap_err();
        assert_eq!(error.to_string(), "unsupported type: `~ const Tr`");
    }

    #[test]
    fn no_edition_reads_a_predicate_of_equality() {
        let source = "fn f<T: Tr>() where T::Out = u8 {}\n";
        assert!(syn::parse_file(source).is_err());
        assert!(syn1::parse_file(source).is_err());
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
            check_file(&syn::parse_file(source).unwrap()).unwrap().len(),
            1
        );
        let legacy = check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap();
        assert_eq!(legacy.len(), 1);
    }

    #[test]
    fn supported_syntax_passes_in_both_editions() {
        let source = "#[derive(Debug)]\n#[doc = \"d\"]\npub struct S<T: ?Sized>([u8; 1 + 2], Box<T>);\n\
                      pub fn f(_: *const u8, _: fn(u8) -> !, _: (u8, &str), _: m!()) {}\n";
        check_file(&syn::parse_file(source).unwrap()).unwrap();
        check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap();
    }
}

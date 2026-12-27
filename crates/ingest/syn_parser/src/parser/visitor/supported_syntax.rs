//! Checks a parsed file for syntax the graph cannot represent, before any node is made from it.
//!
//! The visitors and the syn1 converter cannot return errors. Checking first lets them rely on
//! every type and attribute being one they handle, so nothing is replaced or left out silently.

use proc_macro2::TokenStream;
use quote::ToTokens;

use crate::parser::utils::convert_attribute_syn1_to_syn2;

/// Keeps the first error found.
#[derive(Default)]
struct Check {
    error: Option<syn::Error>,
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

    fn finish(self) -> Result<(), syn::Error> {
        self.error.map_or(Ok(()), Err)
    }
}

/// Checks a file parsed for edition 2018 or later.
pub(super) fn check_file(file: &syn::File) -> Result<(), syn::Error> {
    let mut check = Check::default();
    syn::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

/// Checks a file parsed for edition 2015, including that it converts to `syn` 2.
pub(super) fn check_file_syn1(file: &syn1::File) -> Result<(), syn::Error> {
    let mut check = Check::default();
    syn1::visit::Visit::visit_file(&mut check, file);
    check.finish()
}

impl<'ast> syn::visit::Visit<'ast> for Check {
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

    fn visit_trait_bound(&mut self, bound: &'ast syn1::TraitBound) {
        self.require::<syn::TraitBound>(bound.to_token_stream(), "unsupported trait bound");
        syn1::visit::visit_trait_bound(self, bound);
    }

    fn visit_attribute(&mut self, attribute: &'ast syn1::Attribute) {
        if convert_attribute_syn1_to_syn2(attribute).is_err() {
            self.reject(attribute, "unsupported attribute");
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

    #[test]
    fn supported_syntax_passes_in_both_editions() {
        let source = "#[derive(Debug)]\n#[doc = \"d\"]\npub struct S<T: ?Sized>([u8; 1 + 2], Box<T>);\n\
                      pub fn f(_: *const u8, _: fn(u8) -> !, _: (u8, &str), _: m!()) {}\n";
        check_file(&syn::parse_file(source).unwrap()).unwrap();
        check_file_syn1(&syn1::parse_file(source).unwrap()).unwrap();
    }
}

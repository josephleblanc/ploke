//! Finds the macro calls in the types of an item: in its fields, signatures, bounds and generic arguments, and in
//! those of the methods, consts and types in it.
//!
//! What a body, a value or the length of an array has is not a type of the item. Items in the block of a const are
//! looked at on their own. Parts whose `cfg` does not hold are left out, as the visitors do.

use std::ops::Range;

use quote::ToTokens;

use super::ActiveCfg;
use super::attribute_processing as attributes;
use super::attribute_processing_syn1 as attributes_syn1;
use super::rustversion::Decided;
use super::supported_syntax::{BareMethod, known_foreign_item, tilde_const_bound};
use crate::parser::utils::unread;

/// A macro call in place of a type. All positions are bytes of the text that was parsed.
#[derive(Debug)]
pub(crate) struct TypeCall {
    /// `::name::m!` has an empty name in front, as a `use` has.
    pub(crate) path: Vec<String>,
    /// Where its first name starts. This finds it again, also after a conversion from `syn` 1.
    pub(crate) name_start: usize,
    pub(crate) range: Range<usize>,
    pub(crate) argument: Range<usize>,
    /// The conditions on the item and on the part of it that has the call.
    pub(crate) cfgs: Vec<String>,
}

struct Finder<'a> {
    active: &'a ActiveCfg,
    cfgs: Vec<String>,
    found: Vec<TypeCall>,
}

impl Finder<'_> {
    /// Looks into something that has conditions of its own.
    fn part(&mut self, is_active: bool, cfgs: Vec<String>, visit: impl FnOnce(&mut Self)) {
        if !is_active {
            return;
        }
        let around = self.cfgs.len();
        self.cfgs.extend(cfgs);
        visit(self);
        self.cfgs.truncate(around);
    }
}

/// The two versions of `syn` have the same types under other paths.
macro_rules! find_calls {
    ($syn:ident, $attributes:ident, $of_argument:path, $of_param:path, $inside:path) => {
        fn visit_type_macro(&mut self, ty: &'ast $syn::TypeMacro) {
            use $syn::spanned::Spanned as _;
            let path = &ty.mac.path;
            let start = path.leading_colon.map(|_| String::new()).into_iter();
            let names = path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string());
            self.found.push(TypeCall {
                path: start.chain(names).collect(),
                name_start: path.segments[0].ident.span().byte_range().start,
                range: ty.span().byte_range(),
                argument: $inside(&ty.mac.delimiter),
                cfgs: self.cfgs.clone(),
            });
        }

        fn visit_expr(&mut self, _: &'ast $syn::Expr) {}
        fn visit_block(&mut self, _: &'ast $syn::Block) {}
        fn visit_attribute(&mut self, _: &'ast $syn::Attribute) {}

        fn visit_field(&mut self, field: &'ast $syn::Field) {
            let is_active = $attributes::should_include_item(&field.attrs, self.active);
            let cfgs = $attributes::extract_cfg_strings(&field.attrs);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_field(this, field)
            });
        }

        fn visit_variant(&mut self, variant: &'ast $syn::Variant) {
            let is_active = $attributes::should_include_item(&variant.attrs, self.active);
            let cfgs = $attributes::extract_cfg_strings(&variant.attrs);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_variant(this, variant)
            });
        }

        fn visit_fn_arg(&mut self, argument: &'ast $syn::FnArg) {
            let own = $of_argument(argument);
            let is_active = $attributes::should_include_item(own, self.active);
            let cfgs = $attributes::extract_cfg_strings(own);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_fn_arg(this, argument)
            });
        }

        fn visit_generic_param(&mut self, param: &'ast $syn::GenericParam) {
            let own = $of_param(param);
            let is_active = $attributes::should_include_item(own, self.active);
            let cfgs = $attributes::extract_cfg_strings(own);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_generic_param(this, param)
            });
        }

        fn visit_trait_item(&mut self, item: &'ast $syn::TraitItem) {
            let own = $attributes::trait_item_attributes(item);
            let is_active = $attributes::should_include_item(own, self.active);
            let cfgs = $attributes::extract_cfg_strings(own);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_trait_item(this, item)
            });
        }

        fn visit_foreign_item_fn(&mut self, item: &'ast $syn::ForeignItemFn) {
            let is_active = $attributes::should_include_item(&item.attrs, self.active);
            let cfgs = $attributes::extract_cfg_strings(&item.attrs);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_foreign_item_fn(this, item)
            });
        }

        fn visit_foreign_item_static(&mut self, item: &'ast $syn::ForeignItemStatic) {
            let is_active = $attributes::should_include_item(&item.attrs, self.active);
            let cfgs = $attributes::extract_cfg_strings(&item.attrs);
            self.part(is_active, cfgs, |this| {
                $syn::visit::visit_foreign_item_static(this, item)
            });
        }
    };
}

impl<'ast> syn::visit::Visit<'ast> for Finder<'_> {
    find_calls!(
        syn,
        attributes,
        attributes::fn_arg_attributes,
        attributes::generic_param_attributes,
        super::code_visitor::inside
    );

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let bare = match item {
            syn::ImplItem::Verbatim(tokens) => BareMethod::read(tokens),
            _ => None,
        };
        let own = match &bare {
            Some(method) => &method.attrs,
            None => attributes::impl_item_attributes(item),
        };
        let is_active = attributes::should_include_item(own, self.active);
        let cfgs = attributes::extract_cfg_strings(own);
        self.part(is_active, cfgs, |this| match &bare {
            Some(method) => syn::visit::visit_signature(this, &method.sig),
            None => syn::visit::visit_impl_item(this, item),
        });
    }

    fn visit_foreign_item(&mut self, item: &'ast syn::ForeignItem) {
        if let Some((known, _)) = known_foreign_item(item) {
            syn::visit::visit_foreign_item(self, &known);
        }
    }

    fn visit_type_param_bound(&mut self, bound: &'ast syn::TypeParamBound) {
        match bound {
            syn::TypeParamBound::Verbatim(tokens) => {
                let bound = tilde_const_bound(tokens).expect("`supported_syntax` checks it");
                syn::visit::visit_trait_bound(self, &bound);
            }
            _ => syn::visit::visit_type_param_bound(self, bound),
        }
    }
}

impl<'ast> syn1::visit::Visit<'ast> for Finder<'_> {
    find_calls!(
        syn1,
        attributes_syn1,
        attributes::fn_arg_attributes_syn1,
        attributes::generic_param_attributes_syn1,
        super::code_visitor_syn1::inside
    );

    fn visit_impl_item(&mut self, item: &'ast syn1::ImplItem) {
        let own = attributes_syn1::impl_item_attributes(item);
        let is_active = attributes_syn1::should_include_item(own, self.active);
        let cfgs = attributes_syn1::extract_cfg_strings(own);
        self.part(is_active, cfgs, |this| {
            syn1::visit::visit_impl_item(this, item)
        });
    }

    fn visit_type_param(&mut self, param: &'ast syn1::TypeParam) {
        if unread::in_param(param) {
            let param = syn::parse2(param.to_token_stream());
            let param = param.expect("`supported_syntax` checks it");
            return syn::visit::Visit::visit_type_param(self, &param);
        }
        syn1::visit::visit_type_param(self, param);
    }

    fn visit_generic_argument(&mut self, argument: &'ast syn1::GenericArgument) {
        if unread::in_argument(argument) {
            let argument = syn::parse2(argument.to_token_stream());
            let argument = argument.expect("`supported_syntax` checks it");
            return syn::visit::Visit::visit_generic_argument(self, &argument);
        }
        syn1::visit::visit_generic_argument(self, argument);
    }
}

/// Calls in the types of an item. Modules and macro calls have none, and only what is in them can.
macro_rules! calls_in_item {
    ($name:ident, $syn:ident, $attributes:ident) => {
        pub(super) fn $name(
            item: &$syn::Item,
            active: &ActiveCfg,
            decided: &Decided,
        ) -> Vec<TypeCall> {
            use $syn::Item;
            let own = match item {
                Item::Const(item) => &item.attrs,
                Item::Enum(item) => &item.attrs,
                Item::Fn(item) => &item.attrs,
                // An attribute macro replaces the block, so nothing in it is visited.
                Item::ForeignMod(item)
                    if active.is_std()
                        || $attributes::unclear_attribute(&item.attrs, decided).is_none() =>
                {
                    &item.attrs
                }
                Item::Impl(item) => &item.attrs,
                Item::Static(item) => &item.attrs,
                Item::Struct(item) => &item.attrs,
                Item::Trait(item) => &item.attrs,
                Item::Type(item) => &item.attrs,
                Item::Union(item) => &item.attrs,
                _ => return Vec::new(),
            };
            let (cfgs, found) = (Vec::new(), Vec::new());
            let mut finder = Finder {
                active,
                cfgs,
                found,
            };
            let is_active = $attributes::should_include_item(own, active);
            finder.part(is_active, $attributes::extract_cfg_strings(own), |this| {
                $syn::visit::visit_item(this, item)
            });
            finder.found
        }
    };
}
calls_in_item!(in_item, syn, attributes);
calls_in_item!(in_item_syn1, syn1, attributes_syn1);

/// Calls in what another call made. Its conditions hold for these too.
pub(crate) fn in_type(ty: &syn::Type, active: &ActiveCfg, cfgs: Vec<String>) -> Vec<TypeCall> {
    let found = Vec::new();
    let mut finder = Finder {
        active,
        cfgs,
        found,
    };
    syn::visit::Visit::visit_type(&mut finder, ty);
    finder.found
}

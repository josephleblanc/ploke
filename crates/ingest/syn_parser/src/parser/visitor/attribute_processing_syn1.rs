use crate::parser::nodes::Attribute;
use crate::parser::utils::convert_attribute_syn1_to_syn2;
use crate::parser::visitor::rustversion::Decided;

pub(super) fn convert(attrs: &[syn1::Attribute]) -> Vec<syn::Attribute> {
    attrs
        .iter()
        .map(|attr| convert_attribute_syn1_to_syn2(attr).expect("checked by `supported_syntax`"))
        .collect()
}

// --- Functions for Item-Level (Outer) Attributes ---

/// Extracts the outer docstring (`///` or `/** ... */`) from item attributes.
pub(crate) fn extract_docstring(attrs: &[syn1::Attribute]) -> Option<String> {
    super::attribute_processing::extract_docstring(&convert(attrs))
}

/// Parses attributes into our custom Attribute struct.
pub(crate) fn extract_attributes(attrs: &[syn1::Attribute]) -> Vec<Attribute> {
    super::attribute_processing::extract_attributes(&convert(attrs))
}

/// Checks if an item should be included based on its cfg attributes.
pub(crate) fn should_include_item(
    attrs: &[syn1::Attribute],
    active_cfg: &super::cfg_evaluator::ActiveCfg,
) -> bool {
    super::attribute_processing::should_include_item(&convert(attrs), active_cfg)
}

pub(crate) fn item_attributes(item: &syn1::Item) -> &[syn1::Attribute] {
    match item {
        syn1::Item::Const(item) => &item.attrs,
        syn1::Item::Enum(item) => &item.attrs,
        syn1::Item::ExternCrate(item) => &item.attrs,
        syn1::Item::Fn(item) => &item.attrs,
        syn1::Item::ForeignMod(item) => &item.attrs,
        syn1::Item::Impl(item) => &item.attrs,
        syn1::Item::Macro(item) => &item.attrs,
        syn1::Item::Mod(item) => &item.attrs,
        syn1::Item::Static(item) => &item.attrs,
        syn1::Item::Struct(item) => &item.attrs,
        syn1::Item::Trait(item) => &item.attrs,
        syn1::Item::TraitAlias(item) => &item.attrs,
        syn1::Item::Type(item) => &item.attrs,
        syn1::Item::Union(item) => &item.attrs,
        syn1::Item::Use(item) => &item.attrs,
        // Plain tokens
        _ => &[],
    }
}

/// The attributes of an item in an impl.
pub(crate) fn impl_item_attributes(item: &syn1::ImplItem) -> &[syn1::Attribute] {
    match item {
        syn1::ImplItem::Const(item) => &item.attrs,
        syn1::ImplItem::Method(item) => &item.attrs,
        syn1::ImplItem::Type(item) => &item.attrs,
        syn1::ImplItem::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// The attributes of an item in a trait.
pub(crate) fn trait_item_attributes(item: &syn1::TraitItem) -> &[syn1::Attribute] {
    match item {
        syn1::TraitItem::Const(item) => &item.attrs,
        syn1::TraitItem::Method(item) => &item.attrs,
        syn1::TraitItem::Type(item) => &item.attrs,
        syn1::TraitItem::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// See [`super::attribute_processing::unclear_attribute`].
pub(crate) fn unclear_attribute(
    attrs: &[syn1::Attribute],
    decided: &Decided,
) -> Option<super::attribute_processing::AttributePath> {
    super::attribute_processing::unclear_attribute(&convert(attrs), decided)
}

/// See [`super::attribute_processing::refused_derive`].
pub(crate) fn refused_derive(attrs: &[syn1::Attribute], decided: &Decided) -> Option<usize> {
    super::attribute_processing::refused_derive(&convert(attrs), decided)
}

/// Extracts cfg strings from attributes.
pub(crate) fn extract_cfg_strings(attrs: &[syn1::Attribute]) -> Vec<String> {
    super::attribute_processing::extract_cfg_strings(&convert(attrs))
}

/// Extracts file-level docstring from inner attributes (`#!`).
pub(crate) fn extract_file_level_docstring(attrs: &[syn1::Attribute]) -> Option<String> {
    super::attribute_processing::extract_file_level_docstring(&convert(attrs))
}

/// Extracts file-level attributes from inner attributes (`#!`).
pub(crate) fn extract_file_level_attributes(attrs: &[syn1::Attribute]) -> Vec<Attribute> {
    super::attribute_processing::extract_file_level_attributes(&convert(attrs))
}

use quote::ToTokens;
use syn::{
    ConstParam, Field, ImplItemConst, ImplItemFn, ImplItemMacro, ImplItemType, ItemConst, ItemEnum,
    ItemExternCrate, ItemFn, ItemImpl, ItemMacro, ItemMod, ItemStatic, ItemStruct, ItemTrait,
    ItemType, ItemUnion, ItemUse, Lifetime, LifetimeParam, TraitItemConst, TraitItemFn,
    TraitItemMacro, TraitItemType, TypeParam, UseGlob, UseName, UseRename, UseTree, Variant,
    spanned::Spanned,
};

/// `rest: ...` after the parameters of a function. `syn` 1 leaves it among them if it has a name or a comma after it.
pub(crate) fn variadic_param(signature: &syn1::Signature) -> Option<&syn1::PatType> {
    let dots = signature.variadic.as_ref()?.dots.spans[0].byte_range();
    match signature.inputs.last()? {
        syn1::FnArg::Typed(last) if last.ty.span().byte_range().start == dots.start => Some(last),
        _ => None,
    }
}

// ============================================================================
// Syn1 to Syn2 Type Conversion
// ============================================================================
// These functions convert syn1 types to syn2 types, allowing us to use the
// same processing logic for both syn versions. This is primarily needed for
// handling Rust 2015 syntax that syn2 rejects but syn1 accepts.

/// What `syn` 1 returns as plain tokens although `syn` 2 can read it.
pub(crate) mod unread {
    /// `T: ~const Tr`: all bounds and the default are the tokens of the default.
    pub(crate) fn in_param(param: &syn1::TypeParam) -> bool {
        param.eq_token.is_none() && matches!(param.default, Some(syn1::Type::Verbatim(_)))
    }

    /// `~const Tr` elsewhere: `const` is the first name of the path.
    pub(crate) fn in_bound(bound: &syn1::TraitBound) -> bool {
        bound.path.segments[0].ident == "const"
    }

    /// `Item<'a> = T` and `N = 3`.
    pub(crate) fn in_argument(argument: &syn1::GenericArgument) -> bool {
        use syn1::GenericArgument::{Binding, Type};
        match argument {
            Type(ty) | Binding(syn1::Binding { ty, .. }) => matches!(ty, syn1::Type::Verbatim(_)),
            _ => false,
        }
    }
}

/// The name in `fn(u8, rest: ...)`, which `syn` 1 returns as a last parameter with the type `...`.
pub(crate) fn variadic_name(pointer: &syn1::TypeBareFn) -> Option<&syn1::Ident> {
    let last = pointer
        .inputs
        .last()
        .filter(|_| pointer.variadic.is_none())?;
    let syn1::Type::Verbatim(tokens) = &last.ty else {
        return None;
    };
    let (name, _) = last.name.as_ref()?;
    (tokens.to_string() == "...").then_some(name)
}

/// Reads with `syn` 2 what `supported_syntax` has read before.
fn read_again<T: syn::parse::Parse>(part: &impl ToTokens) -> T {
    syn::parse2(part.to_token_stream()).expect("checked by `supported_syntax`")
}

/// Converts a syn1::Type to a syn::Type.
pub fn convert_type_syn1_to_syn2(ty: &syn1::Type) -> syn::Type {
    match ty {
        syn1::Type::Array(arr) => {
            // Convert element type, stringify the length expression
            let elem = convert_type_syn1_to_syn2(&arr.elem);
            let len_tokens = arr.len.to_token_stream();
            // Parse the stringified expression as syn2 Expr
            let len: syn::Expr = syn::parse2(len_tokens).expect("checked by `supported_syntax`");
            syn::Type::Array(syn::TypeArray {
                bracket_token: syn::token::Bracket::default(),
                elem: Box::new(elem),
                semi_token: syn::token::Semi::default(),
                len,
            })
        }

        syn1::Type::BareFn(bare) => {
            let last_name = variadic_name(bare);
            let count = bare.inputs.len() - usize::from(last_name.is_some());
            let is_variadic = bare.variadic.is_some() || last_name.is_some();
            syn::Type::BareFn(syn::TypeBareFn {
                lifetimes: bare
                    .lifetimes
                    .as_ref()
                    .map(convert_bound_lifetimes_syn1_to_syn2),
                unsafety: bare.unsafety.map(|_| syn::token::Unsafe::default()),
                abi: bare.abi.as_ref().map(convert_abi_syn1_to_syn2),
                fn_token: syn::token::Fn::default(),
                paren_token: syn::token::Paren::default(),
                inputs: bare
                    .inputs
                    .iter()
                    .take(count)
                    .map(|b| syn::BareFnArg {
                        attrs: vec![], // Skip attribute conversion for now
                        name: b
                            .name
                            .as_ref()
                            .map(|(ident, _colon)| (ident.clone(), syn::token::Colon::default())),
                        ty: convert_type_syn1_to_syn2(&b.ty),
                    })
                    .collect(),
                variadic: is_variadic.then(|| syn::BareVariadic {
                    attrs: vec![], // Skip attribute conversion
                    name: last_name.map(|name| (name.clone(), syn::token::Colon::default())),
                    dots: syn::token::DotDotDot::default(),
                    comma: None, // Could try to detect from input but using default
                }),
                output: convert_return_type_syn1_to_syn2(&bare.output),
            })
        }

        syn1::Type::Group(grp) => syn::Type::Group(syn::TypeGroup {
            group_token: syn::token::Group::default(),
            elem: Box::new(convert_type_syn1_to_syn2(&grp.elem)),
        }),

        syn1::Type::ImplTrait(impl_trait) => syn::Type::ImplTrait(syn::TypeImplTrait {
            impl_token: syn::token::Impl::default(),
            bounds: impl_trait
                .bounds
                .iter()
                .map(convert_type_param_bound_syn1_to_syn2)
                .collect(),
        }),

        syn1::Type::Macro(mac) => syn::Type::Macro(syn::TypeMacro {
            mac: convert_macro_syn1_to_syn2(&mac.mac),
        }),

        syn1::Type::Never(_never) => syn::Type::Never(syn::TypeNever {
            bang_token: syn::token::Not::default(),
        }),

        syn1::Type::Paren(paren) => syn::Type::Paren(syn::TypeParen {
            paren_token: syn::token::Paren::default(),
            elem: Box::new(convert_type_syn1_to_syn2(&paren.elem)),
        }),

        syn1::Type::Path(path) => syn::Type::Path(syn::TypePath {
            qself: path.qself.as_ref().map(|q| syn::QSelf {
                lt_token: syn::token::Lt::default(),
                ty: Box::new(convert_type_syn1_to_syn2(&q.ty)),
                position: q.position,
                as_token: q.as_token.map(|_| syn::token::As::default()),
                gt_token: syn::token::Gt::default(),
            }),
            path: convert_path_syn1_to_syn2(&path.path),
        }),

        syn1::Type::Reference(reference) => syn::Type::Reference(syn::TypeReference {
            and_token: syn::token::And::default(),
            lifetime: reference.lifetime.as_ref().map(|lt| {
                syn::Lifetime::new(&format!("'{}", lt.ident), proc_macro2::Span::call_site())
            }),
            mutability: reference.mutability.map(|_| syn::token::Mut::default()),
            elem: Box::new(convert_type_syn1_to_syn2(&reference.elem)),
        }),

        syn1::Type::Slice(slice) => syn::Type::Slice(syn::TypeSlice {
            bracket_token: syn::token::Bracket::default(),
            elem: Box::new(convert_type_syn1_to_syn2(&slice.elem)),
        }),

        syn1::Type::TraitObject(trait_obj) => syn::Type::TraitObject(syn::TypeTraitObject {
            dyn_token: trait_obj.dyn_token.map(|_| syn::token::Dyn::default()),
            bounds: trait_obj
                .bounds
                .iter()
                .map(convert_type_param_bound_syn1_to_syn2)
                .collect(),
        }),

        syn1::Type::Tuple(tuple) => syn::Type::Tuple(syn::TypeTuple {
            paren_token: syn::token::Paren::default(),
            elems: tuple.elems.iter().map(convert_type_syn1_to_syn2).collect(),
        }),

        syn1::Type::Infer(_infer) => syn::Type::Infer(syn::TypeInfer {
            underscore_token: syn::token::Underscore::default(),
        }),

        syn1::Type::Ptr(ptr) => syn::Type::Ptr(syn::TypePtr {
            star_token: syn::token::Star::default(),
            const_token: ptr.const_token.map(|_| syn::token::Const::default()),
            mutability: ptr.mutability.map(|_| syn::token::Mut::default()),
            elem: Box::new(convert_type_syn1_to_syn2(&ptr.elem)),
        }),

        _ => unreachable!("`supported_syntax` rejects other types before conversion"),
    }
}

/// Converts a syn1::Path to a syn::Path. The place of its `::` stays: a `$crate` can stand there (`VisitorState::front`).
pub(crate) fn convert_path_syn1_to_syn2(path: &syn1::Path) -> syn::Path {
    syn::Path {
        leading_colon: path.leading_colon.map(|colons| syn::token::PathSep {
            spans: colons.spans,
        }),
        segments: path
            .segments
            .iter()
            .map(|seg| syn::PathSegment {
                ident: seg.ident.clone(),
                arguments: convert_path_arguments_syn1_to_syn2(&seg.arguments),
            })
            .collect(),
    }
}

/// Converts syn1::PathArguments to syn::PathArguments.
fn convert_path_arguments_syn1_to_syn2(args: &syn1::PathArguments) -> syn::PathArguments {
    match args {
        syn1::PathArguments::None => syn::PathArguments::None,
        syn1::PathArguments::AngleBracketed(angled) => {
            syn::PathArguments::AngleBracketed(syn::AngleBracketedGenericArguments {
                colon2_token: angled.colon2_token.map(|_| syn::token::PathSep::default()),
                lt_token: syn::token::Lt::default(),
                args: angled
                    .args
                    .iter()
                    .map(convert_generic_argument_syn1_to_syn2)
                    .collect(),
                gt_token: syn::token::Gt::default(),
            })
        }
        syn1::PathArguments::Parenthesized(paren) => {
            syn::PathArguments::Parenthesized(syn::ParenthesizedGenericArguments {
                paren_token: syn::token::Paren::default(),
                inputs: paren.inputs.iter().map(convert_type_syn1_to_syn2).collect(),
                output: convert_return_type_syn1_to_syn2(&paren.output),
            })
        }
    }
}

/// Converts syn1::GenericArgument to syn::GenericArgument.
fn convert_generic_argument_syn1_to_syn2(arg: &syn1::GenericArgument) -> syn::GenericArgument {
    match arg {
        arg if unread::in_argument(arg) => read_again(arg),
        syn1::GenericArgument::Lifetime(lt) => syn::GenericArgument::Lifetime(syn::Lifetime::new(
            &format!("'{}", lt.ident),
            proc_macro2::Span::call_site(),
        )),
        syn1::GenericArgument::Type(ty) => {
            syn::GenericArgument::Type(convert_type_syn1_to_syn2(ty))
        }
        syn1::GenericArgument::Const(expr) => {
            // Stringify the const expression and parse as syn2 Expr
            let expr_tokens = expr.to_token_stream();
            let expr: syn::Expr = syn::parse2(expr_tokens).expect("checked by `supported_syntax`");
            syn::GenericArgument::Const(expr)
        }
        syn1::GenericArgument::Binding(binding) => {
            // syn1 Binding -> syn2 AssocType
            syn::GenericArgument::AssocType(syn::AssocType {
                ident: binding.ident.clone(),
                generics: None, // syn1 Binding doesn't have generic args
                eq_token: syn::token::Eq::default(),
                ty: convert_type_syn1_to_syn2(&binding.ty),
            })
        }
        syn1::GenericArgument::Constraint(constraint) => {
            syn::GenericArgument::Constraint(syn::Constraint {
                ident: constraint.ident.clone(),
                generics: None, // syn1 Constraint doesn't have generic args
                colon_token: syn::token::Colon::default(),
                bounds: constraint
                    .bounds
                    .iter()
                    .map(convert_type_param_bound_syn1_to_syn2)
                    .collect(),
            })
        }
    }
}

/// Converts syn1::TypeParamBound to syn::TypeParamBound.
fn convert_type_param_bound_syn1_to_syn2(bound: &syn1::TypeParamBound) -> syn::TypeParamBound {
    match bound {
        syn1::TypeParamBound::Lifetime(lt) => syn::TypeParamBound::Lifetime(syn::Lifetime::new(
            &format!("'{}", lt.ident),
            proc_macro2::Span::call_site(),
        )),
        syn1::TypeParamBound::Trait(bound) if unread::in_bound(bound) => read_again(bound),
        syn1::TypeParamBound::Trait(trait_bound) => syn::TypeParamBound::Trait(syn::TraitBound {
            paren_token: trait_bound
                .paren_token
                .map(|_| syn::token::Paren::default()),
            modifier: convert_trait_bound_modifier_syn1_to_syn2(&trait_bound.modifier),
            lifetimes: trait_bound.lifetimes.as_ref().map(|bl| {
                syn::BoundLifetimes {
                    for_token: syn::token::For::default(),
                    lt_token: syn::token::Lt::default(),
                    lifetimes: bl
                        .lifetimes
                        .iter()
                        .map(|ld| {
                            syn::GenericParam::Lifetime(syn::LifetimeParam {
                                attrs: vec![], // Skip attrs
                                lifetime: syn::Lifetime::new(
                                    &format!("'{}", ld.lifetime.ident),
                                    proc_macro2::Span::call_site(),
                                ),
                                colon_token: ld.colon_token.map(|_| syn::token::Colon::default()),
                                bounds: ld
                                    .bounds
                                    .iter()
                                    .map(|b| {
                                        syn::Lifetime::new(
                                            &format!("'{}", b.ident),
                                            proc_macro2::Span::call_site(),
                                        )
                                    })
                                    .collect(),
                            })
                        })
                        .collect(),
                    gt_token: syn::token::Gt::default(),
                }
            }),
            path: convert_path_syn1_to_syn2(&trait_bound.path),
        }),
    }
}

/// Converts syn1::TraitBoundModifier to syn::TraitBoundModifier.
fn convert_trait_bound_modifier_syn1_to_syn2(
    modifier: &syn1::TraitBoundModifier,
) -> syn::TraitBoundModifier {
    match modifier {
        syn1::TraitBoundModifier::None => syn::TraitBoundModifier::None,
        syn1::TraitBoundModifier::Maybe(_) => {
            syn::TraitBoundModifier::Maybe(syn::token::Question::default())
        }
    }
}

/// Converts syn1::ReturnType to syn::ReturnType.
fn convert_return_type_syn1_to_syn2(ret: &syn1::ReturnType) -> syn::ReturnType {
    match ret {
        syn1::ReturnType::Default => syn::ReturnType::Default,
        syn1::ReturnType::Type(_, ty) => {
            // Create a new syn2 RArrow token instead of copying from syn1
            syn::ReturnType::Type(
                syn::token::RArrow::default(),
                Box::new(convert_type_syn1_to_syn2(ty)),
            )
        }
    }
}

/// Converts syn1::BoundLifetimes to syn::BoundLifetimes.
fn convert_bound_lifetimes_syn1_to_syn2(bl: &syn1::BoundLifetimes) -> syn::BoundLifetimes {
    syn::BoundLifetimes {
        for_token: syn::token::For::default(),
        lt_token: syn::token::Lt::default(),
        lifetimes: bl
            .lifetimes
            .iter()
            .map(|ld| {
                syn::GenericParam::Lifetime(syn::LifetimeParam {
                    attrs: vec![], // Skip attribute conversion for lifetime params
                    lifetime: syn::Lifetime::new(
                        &format!("'{}", ld.lifetime.ident),
                        proc_macro2::Span::call_site(),
                    ),
                    colon_token: ld.colon_token.map(|_| syn::token::Colon::default()),
                    bounds: ld
                        .bounds
                        .iter()
                        .map(|b| {
                            syn::Lifetime::new(
                                &format!("'{}", b.ident),
                                proc_macro2::Span::call_site(),
                            )
                        })
                        .collect(),
                })
            })
            .collect(),
        gt_token: syn::token::Gt::default(),
    }
}

/// Converts syn1::Generics to syn::Generics.
pub(crate) fn convert_generics_syn1_to_syn2(generics: &syn1::Generics) -> syn::Generics {
    let lifetime = |lifetime: &syn1::Lifetime| {
        syn::Lifetime::new(
            &format!("'{}", lifetime.ident),
            proc_macro2::Span::call_site(),
        )
    };
    let params = generics.params.iter().map(|param| match param {
        syn1::GenericParam::Type(param) if unread::in_param(param) => {
            let param: syn::TypeParam = read_again(param);
            let attrs = vec![];
            syn::GenericParam::Type(syn::TypeParam { attrs, ..param })
        }
        syn1::GenericParam::Type(param) => syn::GenericParam::Type(syn::TypeParam {
            attrs: vec![],
            ident: param.ident.clone(),
            colon_token: param.colon_token.map(|_| syn::token::Colon::default()),
            bounds: param
                .bounds
                .iter()
                .map(convert_type_param_bound_syn1_to_syn2)
                .collect(),
            eq_token: param.eq_token.map(|_| syn::token::Eq::default()),
            default: param.default.as_ref().map(convert_type_syn1_to_syn2),
        }),
        syn1::GenericParam::Lifetime(param) => syn::GenericParam::Lifetime(syn::LifetimeParam {
            attrs: vec![],
            lifetime: lifetime(&param.lifetime),
            colon_token: param.colon_token.map(|_| syn::token::Colon::default()),
            bounds: param.bounds.iter().map(lifetime).collect(),
        }),
        syn1::GenericParam::Const(param) => syn::GenericParam::Const(syn::ConstParam {
            attrs: vec![],
            const_token: Default::default(),
            ident: param.ident.clone(),
            colon_token: Default::default(),
            ty: convert_type_syn1_to_syn2(&param.ty),
            eq_token: param.eq_token.map(|_| syn::token::Eq::default()),
            default: param.default.as_ref().map(|value| {
                syn::parse2(value.to_token_stream())
                    .expect("`supported_syntax` checks that defaults convert")
            }),
        }),
    });
    let conditions = generics.where_clause.iter().flat_map(|w| &w.predicates);
    let conditions = conditions.map(|predicate| match predicate {
        syn1::WherePredicate::Type(predicate) => syn::WherePredicate::Type(syn::PredicateType {
            lifetimes: predicate
                .lifetimes
                .as_ref()
                .map(convert_bound_lifetimes_syn1_to_syn2),
            bounded_ty: convert_type_syn1_to_syn2(&predicate.bounded_ty),
            colon_token: Default::default(),
            bounds: predicate
                .bounds
                .iter()
                .map(convert_type_param_bound_syn1_to_syn2)
                .collect(),
        }),
        syn1::WherePredicate::Lifetime(predicate) => {
            syn::WherePredicate::Lifetime(syn::PredicateLifetime {
                lifetime: lifetime(&predicate.lifetime),
                colon_token: Default::default(),
                bounds: predicate.bounds.iter().map(lifetime).collect(),
            })
        }
        syn1::WherePredicate::Eq(_) => {
            unreachable!("`syn` 1 has this kind, but does not parse `where A = B`")
        }
    });
    syn::Generics {
        params: params.collect(),
        where_clause: generics.where_clause.as_ref().map(|_| syn::WhereClause {
            where_token: Default::default(),
            predicates: conditions.collect(),
        }),
        ..Default::default()
    }
}

/// Converts syn1::Abi to syn::Abi.
pub(crate) fn convert_abi_syn1_to_syn2(abi: &syn1::Abi) -> syn::Abi {
    syn::Abi {
        extern_token: syn::token::Extern::default(),
        name: abi
            .name
            .as_ref()
            .map(|lit| syn::LitStr::new(&lit.value(), proc_macro2::Span::call_site())),
    }
}

/// Converts syn1::Macro to syn::Macro.
fn convert_macro_syn1_to_syn2(mac: &syn1::Macro) -> syn::Macro {
    syn::Macro {
        path: convert_path_syn1_to_syn2(&mac.path),
        bang_token: syn::token::Not::default(),
        delimiter: convert_macro_delimiter_syn1_to_syn2(&mac.delimiter),
        tokens: mac.tokens.clone(),
    }
}

/// Converts syn1::MacroDelimiter to syn::MacroDelimiter.
fn convert_macro_delimiter_syn1_to_syn2(del: &syn1::MacroDelimiter) -> syn::MacroDelimiter {
    match del {
        syn1::MacroDelimiter::Paren(_) => syn::MacroDelimiter::Paren(syn::token::Paren::default()),
        syn1::MacroDelimiter::Brace(_) => syn::MacroDelimiter::Brace(syn::token::Brace::default()),
        syn1::MacroDelimiter::Bracket(_) => {
            syn::MacroDelimiter::Bracket(syn::token::Bracket::default())
        }
    }
}

/// Converts syn1::Attribute to syn::Attribute using TokenStream roundtrip.
///
/// This attempts to parse syn1's attribute path and tokens into syn2's structured Meta format.
/// If parsing fails, returns a specific error for debugging.
pub fn convert_attribute_syn1_to_syn2(
    attr: &syn1::Attribute,
) -> Result<syn::Attribute, crate::error::CodeVisitorError> {
    use quote::ToTokens;

    // Combine path and tokens for roundtrip parsing
    let path_str = attr.path.to_token_stream().to_string();
    let tokens_str = attr.tokens.to_string();

    // Create a TokenStream combining path and tokens
    let combined: proc_macro2::TokenStream = attr
        .path
        .to_token_stream()
        .into_iter()
        .chain(attr.tokens.clone())
        .collect();

    // Attempt to parse as syn2 Meta
    match syn::parse2::<syn::Meta>(combined) {
        Ok(meta) => Ok(syn::Attribute {
            pound_token: syn::token::Pound::default(),
            style: convert_attr_style_syn1_to_syn2(&attr.style),
            bracket_token: syn::token::Bracket::default(),
            meta,
        }),
        Err(e) => Err(
            crate::error::CodeVisitorError::Syn1ToSyn2AttributeConversion {
                path: path_str,
                tokens: tokens_str,
                parse_error: e.to_string(),
            },
        ),
    }
}

/// Converts syn1::AttrStyle to syn::AttrStyle.
fn convert_attr_style_syn1_to_syn2(style: &syn1::AttrStyle) -> syn::AttrStyle {
    match style {
        syn1::AttrStyle::Outer => syn::AttrStyle::Outer,
        syn1::AttrStyle::Inner(_) => syn::AttrStyle::Inner(syn::token::Not::default()),
    }
}

// Note: From the proc_macro2 crate documentation on Span::byte_range()
//When executing in a procedural macro context, the returned range is only accurate if compiled
//with a nightly toolchain. The stable toolchain does not have this information available. When
//executing outside of a procedural macro, such as main.rs or build.rs, the byte range is always
//accurate regardless of toolchain.
/// Helper trait to extract the byte span from a syn item node in the AST. The returned
/// (usize, usize) is the start/end byte position of the item definition in the target source code.
pub trait ExtractSpan
where
    Self: Spanned,
{
    fn extract_span_bytes(&self) -> (usize, usize) {
        let byte_range = self.span().byte_range();
        (byte_range.start, byte_range.end)
    }
}
impl ExtractSpan for ItemStruct {}
impl ExtractSpan for ItemFn {}
impl ExtractSpan for ItemEnum {}
impl ExtractSpan for ItemImpl {}
impl ExtractSpan for ImplItemFn {}
impl ExtractSpan for ImplItemConst {}
impl ExtractSpan for ImplItemType {}
impl ExtractSpan for ItemTrait {}
impl ExtractSpan for TraitItemFn {}
impl ExtractSpan for TraitItemConst {}
impl ExtractSpan for TraitItemType {}
impl ExtractSpan for ItemType {}
impl ExtractSpan for ItemUnion {}
impl ExtractSpan for ItemUse {}
impl ExtractSpan for ItemMod {}
impl ExtractSpan for UseTree {}
impl ExtractSpan for UseName {}
impl ExtractSpan for UseRename {}
impl ExtractSpan for Lifetime {}
impl ExtractSpan for UseGlob {}
impl ExtractSpan for Field {}
impl ExtractSpan for Variant {}
impl ExtractSpan for ItemExternCrate {}
impl ExtractSpan for ItemConst {}
impl ExtractSpan for ItemStatic {}
impl ExtractSpan for ItemMacro {}
impl ExtractSpan for ImplItemMacro {}
impl ExtractSpan for TraitItemMacro {}
impl ExtractSpan for TypeParam {}
impl ExtractSpan for LifetimeParam {}
impl ExtractSpan for ConstParam {}

// impl ExtractSpan for ItemMod {}

// --- Helper potentially in syn_parser ---
// It's often useful to have a helper to get the string representation.
// Place this where appropriate (e.g., type_processing.rs or utils.rs).
// Removed unused import: use quote::ToTokens;

// Removed unused function: type_to_string

// --- Example Usage in syn_parser ---
/*
// Inside get_or_create_type or similar logic:

let type_str = type_to_string(ty); // Use the helper

// Check cache... if not found:
let new_type_id = TypeId::generate_synthetic(
    state.crate_namespace,      // Namespace of the crate being parsed
    &state.current_file_path,   // File where 'ty' was encountered
    &type_str,                  // The string representation of 'ty'
);

// Store new_type_id in cache (mapping type_str -> new_type_id)
// Create TypeNode using new_type_id
// Return new_type_id
*/

// This implementation uses the string representation derived from `to_token_stream()` as the core
// input representing the type, combined with the necessary file and crate context, to generate a
// deterministic `TypeId::Synthetic`.

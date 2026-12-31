//! What the signatures, fields and headers in the text say, read with `syn`, and what the reader of a tree gives. The graph has
//! these types too, so this goes when `tree.rs` asks for types.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::facts::Reason;

/// What is known of a value from what is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    /// Of a built-in type whose operators are built in.
    Number,
    /// `&` to one.
    NumberRef,
    /// `&` to something else.
    Reference,
    /// It has no `Drop`. Its operators are not known.
    Plain,
    Other,
}
use Known::*;

pub const NUMBERS: [&str; 17] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];

/// A const or static.
pub struct Value {
    pub known: Known,
    pub is_static: bool,
}

/// What has to be known of the whole package before one piece is read.
#[derive(Debug, Clone, Default)]
pub struct Names {
    /// Built-in names that something else has too, anywhere: `struct u32;`.
    pub taken: HashSet<String>,
    /// All aliases, as each can stand for a reference, also under the name of an import, and the parameters of items, which can too
    /// for whoever uses them. A package that was not read can have aliases, so its name and what is imported from it are here.
    pub aliases: HashSet<String>,
    /// The features that some package can have. A package is not named here, so only the others are certain, as off.
    pub features: HashSet<String>,
}

/// Whether a value for this type can be changed by the compiler with `Deref`. `of_self` is the answer for `Self`.
fn may_be_reference(ty: &syn::Type, names: &Names, of_self: bool) -> bool {
    match ty {
        syn::Type::Path(ty) => {
            let mut parts = ty.path.segments.iter().map(|part| part.ident.to_string());
            ty.qself.is_some()
                || ty.path.segments[0].ident == "Self" && (of_self || ty.path.segments.len() > 1)
                || parts.any(|part| names.aliases.contains(&part))
        }
        syn::Type::Paren(ty) => may_be_reference(&ty.elem, names, of_self),
        syn::Type::Group(ty) => may_be_reference(&ty.elem, names, of_self),
        syn::Type::Array(_)
        | syn::Type::BareFn(_)
        | syn::Type::ImplTrait(_)
        | syn::Type::Never(_)
        | syn::Type::Ptr(_)
        | syn::Type::Slice(_) => false,
        syn::Type::Tuple(ty) => {
            let mut parts = ty.elems.iter();
            parts.any(|ty| may_be_reference(ty, names, of_self))
        }
        _ => true,
    }
}

pub fn known_type(ty: &syn::Type, names: &Names) -> Known {
    match ty {
        syn::Type::Path(ty) if ty.qself.is_none() => match ty.path.get_ident() {
            Some(name) => {
                let name = name.to_string();
                match NUMBERS.contains(&&name[..]) && !names.taken.contains(&name) {
                    true => Number,
                    false => Other,
                }
            }
            None => Other,
        },
        syn::Type::Reference(ty) => match known_type(&ty.elem, names) {
            Number => NumberRef,
            _ => Reference,
        },
        syn::Type::Paren(ty) => known_type(&ty.elem, names),
        syn::Type::Group(ty) => known_type(&ty.elem, names),
        syn::Type::Ptr(_) | syn::Type::BareFn(_) | syn::Type::Never(_) => Plain,
        syn::Type::Array(ty) => plain_if(known_type(&ty.elem, names) != Other),
        syn::Type::Tuple(ty) => plain_if(ty.elems.iter().all(|ty| known_type(ty, names) != Other)),
        _ => Other,
    }
}

fn has_dyn(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::TraitObject(_) => true,
        syn::Type::Reference(ty) => has_dyn(&ty.elem),
        syn::Type::Paren(ty) => has_dyn(&ty.elem),
        syn::Type::Path(ty) => ty
            .path
            .segments
            .iter()
            .any(|segment| match &segment.arguments {
                syn::PathArguments::AngleBracketed(all) => all.args.iter().any(|one| match one {
                    syn::GenericArgument::Type(ty) => has_dyn(ty),
                    _ => false,
                }),
                _ => false,
            }),
        _ => false,
    }
}

pub fn plain_if(is_plain: bool) -> Known {
    if is_plain { Plain } else { Other }
}

/// The part of a signature that the callers need.
#[derive(Debug, Clone, Default)]
pub struct Signature {
    /// Whether the compiler may change an argument with `Deref`, for each one but `self`.
    pub params: Vec<bool>,
    pub result: Option<Known>,
}

/// The part that the code of the function needs.
pub struct Inside {
    /// What is known of each parameter, `self` too, and whether it is declared with a `dyn`.
    pub inputs: Vec<(Known, bool)>,
    /// Whether a parameter is a `&Self`, which has the fields of `self`. One for each parameter.
    pub like_self: Vec<bool>,
    /// Whether what is returned may be changed with `Deref`.
    pub returns_reference: bool,
    pub is_unsafe: bool,
}

impl Inside {
    pub fn read(signature: &syn::Signature, names: &Names, of_self: bool) -> Self {
        let inputs = signature.inputs.iter().map(|input| match input {
            syn::FnArg::Receiver(input) => {
                // `self: Rc<Self>` and `self: &Self` have a type.
                let is_reference = input.reference.is_some() && input.colon_token.is_none();
                match is_reference || matches!(&*input.ty, syn::Type::Reference(_)) {
                    true => (Reference, false),
                    false => (Other, false),
                }
            }
            syn::FnArg::Typed(input) => (known_type(&input.ty, names), has_dyn(&input.ty)),
        });
        let is_self = |ty: &syn::Type| match ty {
            syn::Type::Path(ty) => ty.qself.is_none() && ty.path.is_ident("Self"),
            _ => false,
        };
        let like_self = signature.inputs.iter().map(|input| match input {
            syn::FnArg::Typed(input) => {
                matches!(&*input.ty, syn::Type::Reference(ty) if is_self(&ty.elem))
            }
            syn::FnArg::Receiver(_) => false,
        });
        Self {
            inputs: inputs.collect(),
            like_self: like_self.collect(),
            returns_reference: match &signature.output {
                syn::ReturnType::Default => false,
                syn::ReturnType::Type(_, ty) => may_be_reference(ty, names, of_self),
            },
            is_unsafe: signature.unsafety.is_some(),
        }
    }
}

impl Signature {
    pub fn read(signature: &syn::Signature, names: &Names, of_self: bool) -> Self {
        let typed = signature.inputs.iter().filter_map(|input| match input {
            syn::FnArg::Typed(input) => Some(&*input.ty),
            syn::FnArg::Receiver(_) => None,
        });
        Self {
            params: typed
                .map(|ty| may_be_reference(ty, names, of_self))
                .collect(),
            result: match &signature.output {
                _ if signature.asyncness.is_some() => None,
                syn::ReturnType::Default => Some(Plain),
                syn::ReturnType::Type(_, ty) => Some(known_type(ty, names)),
            },
        }
    }
}

/// What the graph can say to the one who reads a piece.
pub trait Around {
    /// The function that is called at this place.
    fn callee(&self, start: usize) -> Option<Signature>;
    /// The const or static that is named at this place.
    fn value(&self, start: usize) -> Option<Value>;
    /// `Known` for `self.name`, if `self` has this field itself and the code may see it.
    fn field_of_self(&self, name: &str) -> Option<Known>;
    /// Whether `Self` can be a reference: `impl Shape for &Lamp`.
    fn of_self(&self) -> bool;
    /// Whether the type of a field can be a reference. The literal starts at `start`.
    fn may_change(&self, start: usize, field: &str) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// A path that is no local name: `a::b(..)`, or `a::b` as a value.
    Path {
        name: String,
        is_call: bool,
    },
    Gap(Reason, String),
    /// `use other::*` in a block.
    GlobImport(String),
    /// `a + b` on numbers: it can panic, without a call that is written.
    Panic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub seen: Seen,
    /// Bytes from the start of the text.
    pub bytes: Range<usize>,
    /// The closure that it stands in, by its number.
    pub closure: Option<usize>,
    /// Whether the compiler runs it, as the value of a const. Then nothing outside can be reached.
    pub is_const: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    pub bytes: Range<usize>,
    pub around: Option<usize>,
}

#[derive(Debug, Default, Clone)]
pub struct Written {
    pub found: Vec<Found>,
    pub closures: Vec<Closure>,
}

/// The syntax of a piece.
pub enum Code {
    Function(Box<syn::ItemFn>),
    Method(Box<syn::ImplItemFn>),
    /// A method of a trait. Without a default it has no code.
    TraitMethod(Box<syn::TraitItemFn>),
    /// Its type.
    Value(Box<syn::Type>),
    /// A const of a trait without a value.
    Nothing,
}

impl Code {
    pub fn function(text: &str) -> syn::Result<Self> {
        syn::parse_str(text).map(|item| Self::Function(Box::new(item)))
    }

    pub fn method(text: &str) -> syn::Result<Self> {
        let method = syn::parse_str(text).map(|item| Self::Method(Box::new(item)));
        method.or_else(|_| syn::parse_str(text).map(|item| Self::TraitMethod(Box::new(item))))
    }

    /// A const or static, free or in an impl or trait.
    pub fn value(text: &str) -> syn::Result<Self> {
        if let Ok(item) = syn::parse_str::<syn::ItemConst>(text) {
            return Ok(Self::Value(item.ty));
        }
        if let Ok(item) = syn::parse_str::<syn::ItemStatic>(text) {
            return Ok(Self::Value(item.ty));
        }
        if let Ok(item) = syn::parse_str::<syn::ImplItemConst>(text) {
            return Ok(Self::Value(Box::new(item.ty)));
        }
        let item = syn::parse_str::<syn::TraitItemConst>(text)?;
        Ok(match item.default {
            Some(_) => Self::Value(Box::new(item.ty)),
            None => Self::Nothing,
        })
    }

    pub fn signature(&self) -> Option<&syn::Signature> {
        match self {
            Self::Function(item) => Some(&item.sig),
            Self::Method(item) => Some(&item.sig),
            Self::TraitMethod(item) => Some(&item.sig),
            Self::Value(..) | Self::Nothing => None,
        }
    }
}

/// The type parameters. One can have the name of a built-in type.
/// Whether `main` returns something that the start of the program looks at: `Termination`, and `Debug` of an error.
pub fn has_result(signature: &syn::Signature) -> bool {
    !matches!(&signature.output, syn::ReturnType::Default)
}

fn fields_of(fields: &syn::Fields, names: &Names) -> HashMap<String, (bool, Known)> {
    let all = fields.iter().enumerate().map(|(number, field)| {
        let name = field
            .ident
            .as_ref()
            .map_or_else(|| number.to_string(), syn::Ident::to_string);
        (
            name,
            (
                // A struct is no reference.
                may_be_reference(&field.ty, names, false),
                known_type(&field.ty, names),
            ),
        )
    });
    all.collect()
}

/// The fields of a struct or union.
pub fn fields(text: &str, names: &Names) -> HashMap<String, (bool, Known)> {
    match syn::parse_str::<syn::Item>(text) {
        Ok(syn::Item::Struct(item)) => fields_of(&item.fields, names),
        Ok(syn::Item::Union(item)) => fields_of(&syn::Fields::Named(item.fields), names),
        _ => HashMap::new(),
    }
}

pub fn variants(text: &str, names: &Names) -> Vec<(String, HashMap<String, (bool, Known)>)> {
    let Ok(item) = syn::parse_str::<syn::ItemEnum>(text) else {
        return Vec::new();
    };
    let variants = item.variants.iter();
    variants
        .map(|one| (one.ident.to_string(), fields_of(&one.fields, names)))
        .collect()
}

/// What stands before the `{` of an impl.
pub struct Header {
    pub ty: String,
    /// The type, if it is a single name with or without arguments.
    pub name: Option<String>,
    pub of_trait: Option<String>,
    pub is_general: bool,
    pub may_be_reference: bool,
}

pub fn header(text: &str, names: &Names) -> Option<Header> {
    let item: syn::ItemImpl = syn::parse_str(text).ok()?;
    let may_be_reference = may_be_reference(&item.self_ty, names, true);
    let mut free: HashSet<_> = item
        .generics
        .type_params()
        .map(|param| param.ident.clone())
        .collect();
    let has_bounds = item.generics.where_clause.is_some()
        || item
            .generics
            .type_params()
            .any(|param| !param.bounds.is_empty())
        || item.generics.const_params().next().is_some();
    let syn::Type::Path(ty) = &*item.self_ty else {
        return Some(Header {
            ty: written(&item.self_ty),
            name: None,
            of_trait: trait_of(&item),
            is_general: false,
            may_be_reference,
        });
    };
    let last = ty.path.segments.last()?;
    let are_free = match &last.arguments {
        syn::PathArguments::None => true,
        syn::PathArguments::AngleBracketed(all) => all.args.iter().all(|one| match one {
            syn::GenericArgument::Lifetime(name) => name.ident != "static",
            // Each parameter once: `impl<X> L<X, X>` is not for all.
            syn::GenericArgument::Type(syn::Type::Path(ty)) => {
                ty.path.get_ident().is_some_and(|name| free.remove(name))
            }
            _ => false,
        }),
        syn::PathArguments::Parenthesized(_) => false,
    };
    Some(Header {
        ty: last.ident.to_string(),
        name: ty
            .path
            .get_ident()
            .map(ToString::to_string)
            .or_else(|| (ty.path.segments.len() == 1).then(|| last.ident.to_string())),
        of_trait: trait_of(&item),
        is_general: are_free && !has_bounds,
        may_be_reference,
    })
}

fn trait_of(item: &syn::ItemImpl) -> Option<String> {
    let (_, path, _) = item.trait_.as_ref()?;
    let last = path.segments.last()?;
    Some(match &last.arguments {
        syn::PathArguments::None => last.ident.to_string(),
        _ => written(last),
    })
}

fn written(syntax: &impl quote::ToTokens) -> String {
    syntax.to_token_stream().to_string().replace(' ', "")
}

/// A function that stands in a file, outside of bodies.
pub struct InFile {
    pub name: String,
    pub start: usize,
    /// It, or something around it, has a `cfg`.
    pub has_cfg: bool,
}

pub fn functions(text: &str) -> syn::Result<Vec<InFile>> {
    fn add(
        found: &mut Vec<InFile>,
        item: &impl syn::spanned::Spanned,
        name: &syn::Ident,
        has_cfg: bool,
    ) {
        found.push(InFile {
            name: name.to_string(),
            start: item.span().byte_range().start,
            has_cfg,
        });
    }
    fn has(attributes: &[syn::Attribute]) -> bool {
        attributes
            .iter()
            .any(|one| one.path().is_ident("cfg") || one.path().is_ident("cfg_attr"))
    }
    fn walk(items: &[syn::Item], is_off: bool, found: &mut Vec<InFile>) {
        for item in items {
            match item {
                syn::Item::Fn(item) => {
                    add(found, item, &item.sig.ident, is_off || has(&item.attrs))
                }
                syn::Item::Mod(item) => {
                    if let Some((_, items)) = &item.content {
                        walk(items, is_off || has(&item.attrs), found);
                    }
                }
                syn::Item::Impl(item) => {
                    let is_off = is_off || has(&item.attrs);
                    for one in &item.items {
                        if let syn::ImplItem::Fn(one) = one {
                            add(found, one, &one.sig.ident, is_off || has(&one.attrs));
                        }
                    }
                }
                syn::Item::Trait(item) => {
                    let is_off = is_off || has(&item.attrs);
                    for one in &item.items {
                        if let syn::TraitItem::Fn(one) = one
                            && one.default.is_some()
                        {
                            add(found, one, &one.sig.ident, is_off || has(&one.attrs));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let file = syn::parse_file(text)?;
    let mut found = Vec::new();
    walk(&file.items, has(&file.attrs), &mut found);
    Ok(found)
}

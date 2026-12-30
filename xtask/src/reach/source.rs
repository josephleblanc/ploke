//! What is written in the code of one piece, read from its text with `syn`. The graph says nothing of operators, `?`, `for`,
//! `.await`, `Deref`, `Drop` and `unsafe`, so they are gaps here, unless the types that are written nearby settle them.
//! Whatever is not surely harmless is a gap.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::facts::Reason;

/// The place of a piece of syntax in the text.
trait Bytes {
    fn bytes(&self) -> Range<usize>;
}

impl<T: syn::spanned::Spanned> Bytes for T {
    fn bytes(&self) -> Range<usize> {
        self.span().byte_range()
    }
}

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
#[derive(Debug, Default)]
pub struct Names {
    /// Built-in names that something else has too, anywhere: `struct u32;`.
    pub taken: HashSet<String>,
    /// All aliases, as each can stand for a reference.
    pub aliases: HashSet<String>,
    /// The features that some package can have. A package is not named here, so only the others are certain, as off.
    pub features: HashSet<String>,
}

/// Whether a value for this type can be changed by the compiler with `Deref`.
fn may_be_reference(ty: &syn::Type, names: &Names) -> bool {
    match ty {
        syn::Type::Path(ty) => {
            let last = ty
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string());
            ty.qself.is_some()
                || ty.path.segments[0].ident == "Self" && ty.path.segments.len() > 1
                || last.is_some_and(|last| names.aliases.contains(&last))
        }
        syn::Type::Paren(ty) => may_be_reference(&ty.elem, names),
        syn::Type::Group(ty) => may_be_reference(&ty.elem, names),
        syn::Type::Array(_)
        | syn::Type::BareFn(_)
        | syn::Type::ImplTrait(_)
        | syn::Type::Never(_)
        | syn::Type::Ptr(_)
        | syn::Type::Slice(_) => false,
        syn::Type::Tuple(ty) => ty.elems.iter().any(|ty| may_be_reference(ty, names)),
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

fn plain_if(is_plain: bool) -> Known {
    if is_plain { Plain } else { Other }
}

/// The part of a signature that the callers need.
#[derive(Debug, Clone, Default)]
pub struct Signature {
    /// Whether the compiler may change an argument with `Deref`, for each one but `self`.
    pub params: Vec<bool>,
    pub result: Option<Known>,
}

impl Signature {
    pub fn read(signature: &syn::Signature, names: &Names) -> Self {
        let typed = signature.inputs.iter().filter_map(|input| match input {
            syn::FnArg::Typed(input) => Some(&*input.ty),
            syn::FnArg::Receiver(_) => None,
        });
        Self {
            params: typed.map(|ty| may_be_reference(ty, names)).collect(),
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
    /// Whether the graph has something here. Then the code there is not switched off.
    fn has_place(&self, bytes: &Range<usize>) -> bool;
    /// `Known` for `self.name`, if `self` has this field itself and the code may see it.
    fn field_of_self(&self, name: &str) -> Option<Known>;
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
    Value(Box<syn::Type>, Box<syn::Expr>),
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
            return Ok(Self::Value(item.ty, item.expr));
        }
        if let Ok(item) = syn::parse_str::<syn::ItemStatic>(text) {
            return Ok(Self::Value(item.ty, item.expr));
        }
        if let Ok(item) = syn::parse_str::<syn::ImplItemConst>(text) {
            return Ok(Self::Value(Box::new(item.ty), Box::new(item.expr)));
        }
        let item = syn::parse_str::<syn::TraitItemConst>(text)?;
        Ok(match item.default {
            Some((_, value)) => Self::Value(Box::new(item.ty), Box::new(value)),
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

/// Where a value goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// To the callee or into a larger value: who takes it answers for it. Also for what is surely `()` or `bool`.
    Moved,
    /// To the caller.
    Returned,
    /// It ends in this code.
    Ends,
    /// Something is read of it, or a reference is made. A new value ends here too.
    Place,
}
use Fate::*;

enum Local {
    Name {
        name: String,
        known: Known,
        is_dyn: bool,
    },
    /// A function in the code does not see the names around it.
    Wall,
}

pub struct Reader<'a> {
    names: &'a Names,
    around: &'a dyn Around,
    written: Written,
    locals: Vec<Local>,
    closure: Option<usize>,
    is_const: bool,
    /// Whether what is returned may be changed with `Deref`.
    returns_reference: bool,
    /// `self` is that of the piece, not of an impl in its code.
    owns_self: bool,
}

pub fn read(code: &Code, names: &Names, around: &dyn Around) -> Written {
    let mut reader = Reader {
        names,
        around,
        written: Written::default(),
        locals: Vec::new(),
        closure: None,
        is_const: false,
        returns_reference: false,
        owns_self: true,
    };
    match code {
        Code::Function(item) => reader.function(&item.sig, &item.block),
        Code::Method(item) => reader.function(&item.sig, &item.block),
        Code::TraitMethod(item) => {
            if let Some(block) = &item.default {
                reader.function(&item.sig, block);
            }
        }
        Code::Value(_, value) => {
            reader.is_const = true;
            match &**value {
                // The items of this block are pieces of their own.
                syn::Expr::Block(value) => reader.statements(&value.block, Moved, false),
                value => reader.expr(value, Moved),
            };
        }
        Code::Nothing => {}
    }
    reader.written
}

/// `Some(false)` if a condition is surely off. `test` is neither, as the graph has both sides.
fn condition(meta: &syn::Meta, names: &Names) -> Option<bool> {
    let inner = |list: &syn::MetaList| {
        let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
        let all = list.parse_args_with(parser).ok()?;
        Some(
            all.iter()
                .map(|meta| condition(meta, names))
                .collect::<Vec<_>>(),
        )
    };
    match meta {
        syn::Meta::List(list) if list.path.is_ident("not") => match inner(list)?[..] {
            [one] => one.map(|one| !one),
            _ => None,
        },
        syn::Meta::List(list) if list.path.is_ident("all") => {
            let all = inner(list)?;
            match all.contains(&Some(false)) {
                true => Some(false),
                false => all.iter().all(|one| *one == Some(true)).then_some(true),
            }
        }
        syn::Meta::List(list) if list.path.is_ident("any") => {
            let all = inner(list)?;
            match all.contains(&Some(true)) {
                true => Some(true),
                false => all.iter().all(|one| *one == Some(false)).then_some(false),
            }
        }
        syn::Meta::NameValue(value) => {
            let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) = &value.value
            else {
                return None;
            };
            let text = text.value();
            if value.path.is_ident("feature") {
                (!names.features.contains(&text)).then_some(false)
            } else if value.path.is_ident("target_os") {
                Some(text == std::env::consts::OS)
            } else if value.path.is_ident("target_arch") {
                Some(text == std::env::consts::ARCH)
            } else {
                None
            }
        }
        syn::Meta::Path(path) if path.is_ident("unix") => Some(cfg!(unix)),
        syn::Meta::Path(path) if path.is_ident("windows") => Some(cfg!(windows)),
        _ => None,
    }
}

pub fn is_off(attributes: &[syn::Attribute], names: &Names) -> bool {
    attributes.iter().any(|attribute| {
        attribute.path().is_ident("cfg")
            && attribute
                .parse_args::<syn::Meta>()
                .is_ok_and(|meta| condition(&meta, names) == Some(false))
    })
}

fn name_of(qself: &Option<syn::QSelf>, path: &syn::Path) -> String {
    let own = path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string());
    let own: Vec<_> = own.collect();
    let front = match qself {
        // As the graph writes it: `<T as Tr>::f` is `Tr::f`, `<T>::f` is `T::f`, and `<[u8]>::len` is `::len`.
        Some(qself) if qself.position == 0 => match &*qself.ty {
            syn::Type::Path(ty) if ty.qself.is_none() => format!("{}::", name_of(&None, &ty.path)),
            _ => String::new(),
        },
        _ if path.leading_colon.is_some() => "::".to_string(),
        _ => String::new(),
    };
    format!("{front}{}", own.join("::"))
}

impl Reader<'_> {
    fn push(&mut self, seen: Seen, bytes: Range<usize>) {
        let (closure, is_const) = (self.closure, self.is_const);
        self.written.found.push(Found {
            seen,
            bytes,
            closure,
            is_const,
        });
    }

    fn gap(&mut self, reason: Reason, name: impl Into<String>, at: &impl syn::spanned::Spanned) {
        self.push(Seen::Gap(reason, name.into()), at.bytes());
    }

    fn type_known(&self, ty: &syn::Type) -> Known {
        known_type(ty, self.names)
    }

    fn local(&self, name: &syn::Ident) -> Option<(Known, bool)> {
        for local in self.locals.iter().rev() {
            match local {
                Local::Name {
                    name: own,
                    known,
                    is_dyn,
                } if name == own => return Some((*known, *is_dyn)),
                Local::Name { .. } => {}
                Local::Wall => return None,
            }
        }
        None
    }

    fn bind(&mut self, name: String, known: Known) {
        self.locals.push(Local::Name {
            name,
            known,
            is_dyn: false,
        });
    }

    /// A value that this code made, and nobody takes.
    fn made(
        &mut self,
        known: Known,
        fate: Fate,
        at: &impl syn::spanned::Spanned,
        what: &str,
    ) -> Known {
        if known == Other && matches!(fate, Ends | Place) {
            self.gap(Reason::Drop, what, at);
        }
        known
    }

    fn function(&mut self, signature: &syn::Signature, block: &syn::Block) {
        let known = self.locals.len();
        if signature.unsafety.is_some() {
            self.gap(Reason::Unsafe, "unsafe fn", &signature.fn_token);
        }
        for input in &signature.inputs {
            match input {
                syn::FnArg::Receiver(input) => {
                    // `self: Rc<Self>` and `self: &Self` have a type.
                    let is_reference = input.reference.is_some() && input.colon_token.is_none();
                    if !is_reference && !matches!(&*input.ty, syn::Type::Reference(_)) {
                        self.gap(Reason::Drop, "self", &input.self_token);
                    }
                }
                syn::FnArg::Typed(input) if !is_off(&input.attrs, self.names) => {
                    let known = self.type_known(&input.ty);
                    if known == Other {
                        self.gap(Reason::Drop, "a parameter", &input.pat);
                    }
                    self.pattern(&input.pat, known);
                    if let Some(Local::Name { is_dyn, .. }) = self.locals.last_mut() {
                        *is_dyn = has_dyn(&input.ty);
                    }
                }
                syn::FnArg::Typed(_) => {}
            }
        }
        self.returns_reference = match &signature.output {
            syn::ReturnType::Default => false,
            syn::ReturnType::Type(_, ty) => may_be_reference(ty, self.names),
        };
        self.statements(block, Returned, true);
        self.locals.truncate(known);
    }

    /// `has_items`: whether the items in the block belong to this piece.
    fn statements(&mut self, block: &syn::Block, fate: Fate, has_items: bool) -> Known {
        let known = self.locals.len();
        let mut result = Plain;
        for (number, statement) in block.stmts.iter().enumerate() {
            let is_last = number + 1 == block.stmts.len();
            match statement {
                syn::Stmt::Local(local) => {
                    self.within(&local.attrs, local, |this| this.binding(local))
                }
                syn::Stmt::Item(item) if has_items => self.item(item),
                syn::Stmt::Item(_) => {}
                syn::Stmt::Expr(value, None) if is_last => result = self.expr(value, fate),
                // Without a `;` it is `()`
                syn::Stmt::Expr(value, end) => {
                    self.expr(value, if end.is_some() { Ends } else { Moved });
                }
                syn::Stmt::Macro(call) => {
                    self.within(&call.attrs, call, |this| this.macro_call(&call.mac));
                    if is_last && call.semi_token.is_none() {
                        result = Other;
                    }
                }
            }
        }
        self.locals.truncate(known);
        result
    }

    /// Leaves out what is under a `cfg` that is off. The graph has the last word.
    fn within(
        &mut self,
        attributes: &[syn::Attribute],
        at: &impl syn::spanned::Spanned,
        read: impl FnOnce(&mut Self),
    ) {
        if attributes.is_empty() {
            return read(self);
        }
        if is_off(attributes, self.names) && !self.around.has_place(&at.bytes()) {
            return;
        }
        for attribute in attributes {
            let path = attribute.path();
            const BUILT_IN: [&str; 11] = [
                "cfg", "cfg_attr", "allow", "expect", "warn", "deny", "forbid", "doc", "inline",
                "rustfmt", "must_use",
            ];
            let first = path.segments[0].ident.to_string();
            if !BUILT_IN.contains(&&first[..]) && first != "clippy" {
                self.gap(Reason::AttributeMacro, name_of(&None, path), attribute);
            }
        }
        read(self);
    }

    fn binding(&mut self, local: &syn::Local) {
        let (pattern, written) = match &local.pat {
            syn::Pat::Type(typed) => (&*typed.pat, Some(&*typed.ty)),
            pattern => (pattern, None),
        };
        let mut known = written.map(|ty| self.type_known(ty));
        if let Some(init) = &local.init {
            // `let x = y` moves what another name answers for. `let _ = y` too leaves it where it is.
            let value = self.expr(
                &init.expr,
                if known.is_some_and(|known| known != Other) {
                    Moved
                } else {
                    Ends
                },
            );
            if written.is_some_and(|ty| may_be_reference(ty, self.names)) {
                self.adjusted(&init.expr, value);
            }
            known = match (known, value) {
                (Some(Other) | None, value) if written.is_none() => Some(value),
                (known, _) => known,
            };
            if let Some((_, other)) = &init.diverge {
                self.expr(other, Ends);
            }
        }
        self.pattern(pattern, known.unwrap_or(Other));
    }

    /// The compiler can change a value on its way to a place whose type is a reference: `&String` to `&str` runs `deref`.
    fn adjusted(&mut self, value: &syn::Expr, known: Known) {
        let is_settled = match value {
            // The parts of a list are asked for themselves.
            syn::Expr::Lit(_)
            | syn::Expr::Closure(_)
            | syn::Expr::Tuple(_)
            | syn::Expr::Array(_)
            | syn::Expr::Range(_)
            | syn::Expr::Break(_)
            | syn::Expr::Continue(_)
            | syn::Expr::Loop(_)
            | syn::Expr::While(_)
            | syn::Expr::ForLoop(_)
            | syn::Expr::Struct(_) => true,
            syn::Expr::Reference(inner) => {
                matches!(&*inner.expr, syn::Expr::Lit(_) | syn::Expr::Array(_))
            }
            _ => false,
        };
        // `&u8` and numbers have no `Deref` of ours.
        if !is_settled && !matches!(known, Number | NumberRef | Plain) {
            self.gap(Reason::Coercion, "a reference that is passed on", value);
        }
    }

    fn pattern(&mut self, pattern: &syn::Pat, known: Known) {
        // What a pattern takes out of a reference is a reference, and of a number a number.
        let part = match known {
            Number | NumberRef => known,
            _ => Other,
        };
        match pattern {
            syn::Pat::Ident(name) => {
                let own = match name.by_ref.is_some() {
                    true if known == Number => NumberRef,
                    true => Reference,
                    false => known,
                };
                self.bind(name.ident.to_string(), own);
                if let Some((_, inner)) = &name.subpat {
                    self.pattern(inner, known);
                }
            }
            syn::Pat::Type(inner) => {
                let known = self.type_known(&inner.ty);
                self.pattern(&inner.pat, known);
            }
            syn::Pat::Reference(inner) => {
                let known = if known == NumberRef { Number } else { Other };
                self.pattern(&inner.pat, known);
            }
            syn::Pat::Paren(inner) => self.pattern(&inner.pat, known),
            syn::Pat::Or(inner) => inner
                .cases
                .iter()
                .for_each(|case| self.pattern(case, known)),
            syn::Pat::Slice(inner) => inner.elems.iter().for_each(|case| self.pattern(case, part)),
            syn::Pat::Tuple(inner) => inner
                .elems
                .iter()
                .for_each(|case| self.pattern(case, Other)),
            syn::Pat::TupleStruct(inner) => {
                inner
                    .elems
                    .iter()
                    .for_each(|case| self.pattern(case, Other));
            }
            syn::Pat::Struct(inner) => {
                inner
                    .fields
                    .iter()
                    .for_each(|field| self.pattern(&field.pat, Other));
            }
            syn::Pat::Macro(call) => self.macro_call(&call.mac),
            syn::Pat::Const(_)
            | syn::Pat::Lit(_)
            | syn::Pat::Path(_)
            | syn::Pat::Range(_)
            | syn::Pat::Rest(_)
            | syn::Pat::Wild(_) => {}
            other => self.gap(Reason::Unread, "a pattern", other),
        }
    }

    fn macro_call(&mut self, call: &syn::Macro) {
        self.gap(Reason::CodeMacro, name_of(&None, &call.path), &call.path);
    }

    fn path(&mut self, path: &syn::ExprPath, is_call: bool) {
        let name = name_of(&path.qself, &path.path);
        self.push(Seen::Path { name, is_call }, path.bytes());
    }

    /// `u8::MAX`
    fn limit(&self, path: &syn::ExprPath) -> Option<Known> {
        let name = name_of(&path.qself, &path.path);
        let (of, name) = name.split_once("::")?;
        let is_number = NUMBERS.contains(&of) && !self.names.taken.contains(of);
        (is_number && !name.contains(char::is_lowercase)).then_some(Number)
    }

    /// The arguments of a call. `params` says which of them the compiler may change.
    fn arguments<'e>(
        &mut self,
        values: impl IntoIterator<Item = &'e syn::Expr>,
        may_change: impl Fn(usize) -> bool,
    ) {
        for (number, value) in values.into_iter().enumerate() {
            let known = self.expr(value, Moved);
            if may_change(number) {
                self.adjusted(value, known);
            }
        }
    }

    fn call(&mut self, call: &syn::ExprCall, fate: Fate) -> Known {
        let mut callee = &*call.func;
        while let syn::Expr::Paren(syn::ExprParen { expr, .. })
        | syn::Expr::Group(syn::ExprGroup { expr, .. }) = callee
        {
            callee = expr;
        }
        let local = match callee {
            syn::Expr::Path(path) if path.qself.is_none() => {
                path.path.get_ident().and_then(|name| self.local(name))
            }
            _ => None,
        };
        let mut signature = None;
        match callee {
            syn::Expr::Path(path) if local.is_none() => {
                self.path(path, true);
                signature = self.around.callee(path.bytes().start);
            }
            other => {
                let name = match other {
                    syn::Expr::Path(path) => name_of(&None, &path.path),
                    syn::Expr::Field(syn::ExprField {
                        member: syn::Member::Named(name),
                        ..
                    }) => name.to_string(),
                    _ => String::new(),
                };
                self.gap(Reason::FunctionValue, name, other);
                if local.is_none() {
                    self.expr(other, Place);
                }
            }
        }
        match &signature {
            // `T::go(&x)` has `self` as an argument.
            Some(signature) => {
                let before = call.args.len().saturating_sub(signature.params.len());
                self.arguments(&call.args, |number| {
                    number < before
                        || signature
                            .params
                            .get(number - before)
                            .copied()
                            .unwrap_or(true)
                });
            }
            // Who is not known can have any parameters. That is a part of the gap for the call.
            None => self.arguments(&call.args, |_| false),
        }
        let known = signature
            .and_then(|signature| signature.result)
            .unwrap_or(Other);
        self.made(known, fate, call, "the result of a call")
    }

    fn field(&mut self, field: &syn::ExprField) -> Known {
        let is_self = matches!(&*field.base, syn::Expr::Path(path) if path.path.is_ident("self"));
        if is_self
            && self.owns_self
            && let syn::Member::Named(name) = &field.member
            && let Some(known) = self.around.field_of_self(&name.to_string())
        {
            return known;
        }
        self.expr(&field.base, Place);
        let member = match &field.member {
            syn::Member::Named(name) => name.to_string(),
            syn::Member::Unnamed(number) => number.index.to_string(),
        };
        self.gap(Reason::Deref, format!(".{member}"), &field.member);
        Other
    }

    fn block_of(&mut self, block: &syn::Block, fate: Fate) -> Known {
        self.statements(block, fate, true)
    }

    fn closure(&mut self, closure: &syn::ExprClosure, fate: Fate) -> Known {
        // It owns what it takes with it.
        self.made(
            if closure.capture.is_some() {
                Other
            } else {
                Plain
            },
            fate,
            &closure.or1_token,
            "a closure",
        );
        let (around, was_const) = (self.closure, self.is_const);
        self.closure = Some(self.written.closures.len());
        self.written.closures.push(Closure {
            bytes: closure.bytes(),
            around,
        });
        self.is_const = false;
        let (known, returns) = (self.locals.len(), self.returns_reference);
        self.returns_reference = match &closure.output {
            syn::ReturnType::Default => true,
            syn::ReturnType::Type(_, ty) => may_be_reference(ty, self.names),
        };
        for input in &closure.inputs {
            let (pattern, known) = match input {
                syn::Pat::Type(typed) => (&*typed.pat, self.type_known(&typed.ty)),
                pattern => (pattern, Other),
            };
            if known == Other {
                self.gap(Reason::Drop, "a parameter", pattern);
            }
            self.pattern(pattern, known);
        }
        match &*closure.body {
            syn::Expr::Block(body) => self.expr_block(body, Returned),
            body => self.expr(body, Returned),
        };
        self.locals.truncate(known);
        (self.closure, self.is_const, self.returns_reference) = (around, was_const, returns);
        Other
    }

    fn expr_block(&mut self, block: &syn::ExprBlock, fate: Fate) -> Known {
        self.block_of(&block.block, fate)
    }

    /// Reads a value. `Known` is what is known of its type.
    fn expr(&mut self, value: &syn::Expr, fate: Fate) -> Known {
        let mut known = Other;
        self.within(attributes_of(value), value, |this| {
            known = this.bare(value, fate)
        });
        // These hand on what is in them, which was asked for itself.
        use syn::Expr::{Block, If, Match, Paren, Return, Unsafe};
        let is_way = matches!(
            value,
            Block(_) | If(_) | Match(_) | Paren(_) | Return(_) | Unsafe(_)
        );
        if fate == Returned && self.returns_reference && !is_way {
            self.adjusted(value, known);
        }
        known
    }

    fn bare(&mut self, value: &syn::Expr, fate: Fate) -> Known {
        use syn::Expr::*;
        match value {
            Lit(value) => match &value.lit {
                syn::Lit::Str(_) => NumberRef,
                syn::Lit::CStr(_) | syn::Lit::ByteStr(_) => Known::Reference,
                _ => Number,
            },
            Path(path) => {
                let name = path.path.get_ident().filter(|_| path.qself.is_none());
                if let Some((known, _)) = name.and_then(|name| self.local(name)) {
                    return known;
                }
                if name.is_some_and(|name| name == "self") {
                    return Other;
                }
                self.path(path, false);
                let value = self.around.value(path.bytes().start);
                let known = value
                    .as_ref()
                    .map(|value| value.known)
                    .or_else(|| self.limit(path));
                // `GUARD.x` and `let _ = GUARD;` make a value of the const, which is dropped. That of a static stays.
                let is_static = value.is_some_and(|value| value.is_static);
                let fate = if fate == Place && !is_static {
                    Ends
                } else {
                    fate
                };
                let known = known.unwrap_or(Other);
                if is_static {
                    known
                } else {
                    self.made(known, fate, path, "the value of a name")
                }
            }
            Paren(inner) => self.expr(&inner.expr, fate),
            Group(inner) => self.expr(&inner.expr, fate),
            Call(call) => self.call(call, fate),
            MethodCall(call) => {
                let reason = match &*call.receiver {
                    Path(path)
                        if path
                            .path
                            .get_ident()
                            .and_then(|name| self.local(name))
                            .is_some_and(|(_, is_dyn)| is_dyn) =>
                    {
                        Reason::Dyn
                    }
                    _ => Reason::Method,
                };
                self.gap(reason, call.method.to_string(), &call.method);
                self.expr(&call.receiver, Place);
                self.arguments(&call.args, |_| false);
                self.made(Other, fate, call, "the result of a call")
            }
            Macro(call) => {
                self.macro_call(&call.mac);
                self.made(Other, fate, call, "what a macro makes")
            }
            Binary(both) => self.binary(both, fate),
            Unary(one) => match one.op {
                syn::UnOp::Deref(_) => match self.expr(&one.expr, Place) {
                    NumberRef => Number,
                    Known::Reference => Other,
                    _ => {
                        self.gap(Reason::Deref, "*", one);
                        Other
                    }
                },
                _ => match self.expr(&one.expr, Moved) {
                    Number => {
                        if matches!(one.op, syn::UnOp::Neg(_)) {
                            self.push(Seen::Panic, one.bytes());
                        }
                        Number
                    }
                    _ => {
                        self.gap(
                            Reason::Operator,
                            if matches!(one.op, syn::UnOp::Not(_)) {
                                "!"
                            } else {
                                "-"
                            },
                            one,
                        );
                        self.made(Other, fate, one, "the result of an operator")
                    }
                },
            },
            Field(field) => self.field(field),
            Index(index) => {
                self.expr(&index.expr, Place);
                self.expr(&index.index, Moved);
                self.gap(Reason::Operator, "[]", index);
                Other
            }
            Assign(assign) => {
                let new = self.expr(&assign.right, Moved);
                let is_nothing = matches!(&*assign.left, Infer(_));
                let old = if is_nothing {
                    new
                } else {
                    self.expr(&assign.left, Place)
                };
                if new == Other && old == Other {
                    self.gap(Reason::Drop, "the old value", &assign.left);
                }
                if !matches!(old, Number | Plain) {
                    self.adjusted(&assign.right, new);
                }
                Plain
            }
            Range(range) => {
                let ends = [&range.start, &range.end].into_iter().flatten();
                let all: Vec<_> = ends.map(|end| self.expr(end, Moved)).collect();
                let known = plain_if(!all.contains(&Other));
                self.made(known, fate, range, "a range")
            }
            Reference(inner) => match self.expr(&inner.expr, Place) {
                Number => NumberRef,
                _ => Known::Reference,
            },
            RawAddr(inner) => {
                self.expr(&inner.expr, Place);
                Plain
            }
            Cast(cast) => {
                self.expr(&cast.expr, Moved);
                self.type_known(&cast.ty)
            }
            Block(block) => self.expr_block(block, fate),
            Unsafe(block) => {
                self.gap(Reason::Unsafe, "unsafe", &block.unsafe_token);
                self.block_of(&block.block, fate)
            }
            Const(block) => {
                let was_const = std::mem::replace(&mut self.is_const, true);
                self.block_of(&block.block, Moved);
                self.is_const = was_const;
                self.made(Other, fate, block, "the value of a const")
            }
            Async(block) => {
                let returns = std::mem::replace(&mut self.returns_reference, true);
                self.block_of(&block.block, Returned);
                self.returns_reference = returns;
                self.made(Other, fate, &block.async_token, "a future")
            }
            Loop(inner) => {
                self.block_of(&inner.body, Moved);
                self.made(Other, fate, &inner.loop_token, "the value of a loop")
            }
            While(inner) => {
                let known = self.locals.len();
                self.condition(&inner.cond);
                self.block_of(&inner.body, Moved);
                self.locals.truncate(known);
                Plain
            }
            ForLoop(inner) => {
                let known = self.locals.len();
                let item = match &*inner.expr {
                    // The one iterator that can be named without types.
                    Range(range) if self.is_number_range(range) => {
                        self.expr(&inner.expr, Moved);
                        let name = "std::ops::Range::next".to_string();
                        self.push(
                            Seen::Path {
                                name,
                                is_call: true,
                            },
                            inner.for_token.bytes(),
                        );
                        Number
                    }
                    value => {
                        self.expr(value, Moved);
                        self.gap(Reason::ForLoop, "for", &inner.for_token);
                        self.gap(Reason::Drop, "the iterator", &inner.for_token);
                        Other
                    }
                };
                self.pattern(&inner.pat, item);
                self.block_of(&inner.body, Moved);
                self.locals.truncate(known);
                Plain
            }
            If(inner) => {
                let known = self.locals.len();
                self.condition(&inner.cond);
                // Without `else` it is `()`
                let own = if inner.else_branch.is_some() {
                    fate
                } else {
                    Moved
                };
                let first = self.block_of(&inner.then_branch, own);
                self.locals.truncate(known);
                match &inner.else_branch {
                    Some((_, other)) => joined(first, self.expr(other, fate)),
                    None => Plain,
                }
            }
            Match(inner) => {
                let of = self.expr(&inner.expr, Place);
                let mut result = None;
                for arm in &inner.arms {
                    self.within(&arm.attrs, arm, |this| {
                        let known = this.locals.len();
                        this.pattern(&arm.pat, of);
                        if let Some((_, guard)) = &arm.guard {
                            this.condition(guard);
                        }
                        let one = this.expr(&arm.body, fate);
                        result = Some(result.map_or(one, |before| joined(before, one)));
                        this.locals.truncate(known);
                    });
                }
                result.unwrap_or(Plain)
            }
            Let(inner) => {
                let of = self.expr(&inner.expr, Place);
                self.pattern(&inner.pat, of);
                Number
            }
            Closure(closure) => {
                self.closure(closure, fate);
                Other
            }
            Struct(new) => {
                let start = new.path.bytes().start;
                for field in &new.fields {
                    self.within(&field.attrs, field, |this| {
                        let known = this.expr(&field.expr, Moved);
                        let syn::Member::Named(name) = &field.member else {
                            return;
                        };
                        if this.around.may_change(start, &name.to_string()) {
                            this.adjusted(&field.expr, known);
                        }
                    });
                }
                if let Some(rest) = &new.rest {
                    self.expr(rest, Ends);
                }
                self.made(Other, fate, &new.path, "a new value")
            }
            Tuple(all) => {
                let is_plain = self.parts_of(all.elems.iter());
                self.made(plain_if(is_plain), fate, value, "a tuple")
            }
            Array(all) => {
                let is_plain = self.parts_of(all.elems.iter());
                self.made(plain_if(is_plain), fate, value, "an array")
            }
            Repeat(all) => {
                let known = self.expr(&all.expr, Moved);
                self.made(plain_if(known != Other), fate, value, "an array")
            }
            Try(inner) => {
                self.expr(&inner.expr, Moved);
                self.gap(Reason::Question, "?", &inner.question_token);
                self.made(Other, fate, value, "the result of `?`")
            }
            Await(inner) => {
                self.expr(&inner.base, Moved);
                self.gap(Reason::Await, ".await", &inner.await_token);
                self.made(Other, fate, value, "the result of `.await`")
            }
            Return(inner) => {
                if let Some(value) = &inner.expr {
                    self.expr(value, Returned);
                }
                Plain
            }
            Break(inner) => {
                if let Some(value) = &inner.expr {
                    self.expr(value, Moved);
                }
                Plain
            }
            Continue(_) | Infer(_) => Plain,
            other => {
                self.gap(Reason::Unread, "syntax that is not known", other);
                Other
            }
        }
    }

    /// Whether no part of a list or tuple has a `Drop`.
    fn parts_of<'e>(&mut self, values: impl Iterator<Item = &'e syn::Expr>) -> bool {
        let mut is_plain = true;
        for value in values {
            let known = self.expr(value, Moved);
            self.adjusted(value, known);
            is_plain &= known != Other;
        }
        is_plain
    }

    /// It is a `bool`.
    fn condition(&mut self, value: &syn::Expr) {
        self.expr(value, Moved);
    }

    fn is_number_range(&self, range: &syn::ExprRange) -> bool {
        let is_number = |end: &Option<Box<syn::Expr>>| {
            end.as_ref().is_some_and(|end| match &**end {
                syn::Expr::Lit(value) => matches!(value.lit, syn::Lit::Int(_)),
                syn::Expr::Path(path) => path
                    .path
                    .get_ident()
                    .and_then(|name| self.local(name))
                    .is_some_and(|(known, _)| known == Number),
                _ => false,
            })
        };
        is_number(&range.start) && (range.end.is_none() || is_number(&range.end))
    }

    fn binary(&mut self, both: &syn::ExprBinary, fate: Fate) -> Known {
        use syn::BinOp::*;
        if matches!(both.op, And(_) | Or(_)) {
            self.condition(&both.left);
            self.condition(&both.right);
            return Number;
        }
        let compares = matches!(both.op, Eq(_) | Ne(_) | Lt(_) | Le(_) | Gt(_) | Ge(_));
        let assigns = matches!(
            both.op,
            AddAssign(_)
                | SubAssign(_)
                | MulAssign(_)
                | DivAssign(_)
                | RemAssign(_)
                | BitXorAssign(_)
                | BitAndAssign(_)
                | BitOrAssign(_)
                | ShlAssign(_)
                | ShrAssign(_)
        );
        let left = self.expr(&both.left, if compares || assigns { Place } else { Moved });
        let right = self.expr(&both.right, if compares { Place } else { Moved });
        let is_built_in = match (left, right) {
            (Number, Number) => {
                if !compares && !matches!(both.op, BitXor(_) | BitAnd(_) | BitOr(_)) {
                    self.push(Seen::Panic, both.op.bytes());
                }
                true
            }
            // `std` has the code for `&u8` and `&str`.
            (NumberRef, NumberRef) if compares => {
                let name = "std::cmp::PartialOrd".to_string();
                self.push(
                    Seen::Path {
                        name,
                        is_call: true,
                    },
                    both.op.bytes(),
                );
                true
            }
            _ => false,
        };
        if !is_built_in {
            let name = operator(&both.op);
            self.gap(Reason::Operator, name, &both.op);
        }
        match (compares, assigns) {
            (true, _) => Number,
            (_, true) => Plain,
            _ => self.made(
                if is_built_in { Number } else { Other },
                fate,
                both,
                "the result of an operator",
            ),
        }
    }

    /// An item in the code. It runs only if something names it or its type, and the graph has no node for it, so its code
    /// counts for this piece.
    fn item(&mut self, item: &syn::Item) {
        use syn::Item::*;
        match item {
            Fn(item) => self.behind_wall(&item.attrs, item, |this| {
                this.function(&item.sig, &item.block);
            }),
            Impl(item) => self.behind_wall(&item.attrs, item, |this| {
                for item in &item.items {
                    match item {
                        syn::ImplItem::Fn(item) => {
                            this.within(&item.attrs, item, |this| {
                                this.function(&item.sig, &item.block)
                            });
                        }
                        syn::ImplItem::Const(item) => this.constant(&item.expr),
                        syn::ImplItem::Type(_) => {}
                        other => this.gap(Reason::CodeMacro, "a macro call in an impl", other),
                    }
                }
            }),
            Trait(item) => self.behind_wall(&item.attrs, item, |this| {
                for item in &item.items {
                    match item {
                        syn::TraitItem::Fn(item) => {
                            if let Some(block) = &item.default {
                                this.function(&item.sig, block);
                            }
                        }
                        syn::TraitItem::Const(item) => {
                            if let Some((_, value)) = &item.default {
                                this.constant(value);
                            }
                        }
                        syn::TraitItem::Type(_) => {}
                        other => this.gap(Reason::CodeMacro, "a macro call in a trait", other),
                    }
                }
            }),
            Const(item) => self.behind_wall(&item.attrs, item, |this| this.constant(&item.expr)),
            Static(item) => self.behind_wall(&item.attrs, item, |this| this.constant(&item.expr)),
            Mod(item) => self.behind_wall(&item.attrs, item, |this| match &item.content {
                Some((_, items)) => items.iter().for_each(|item| this.item(item)),
                None => this.gap(Reason::Unread, "a module in code", &item.ident),
            }),
            Macro(item) if item.ident.is_some() => {}
            Macro(item) => self.within(&item.attrs, item, |this| this.macro_call(&item.mac)),
            Use(item) => {
                if !is_off(&item.attrs, self.names) {
                    self.imports(&item.tree, String::new());
                }
            }
            Struct(_) | Enum(_) | Union(_) | Type(_) | ExternCrate(_) | ForeignMod(_)
            | TraitAlias(_) => {}
            other => self.gap(Reason::Unread, "an item in code", other),
        }
    }

    fn behind_wall(
        &mut self,
        attributes: &[syn::Attribute],
        at: &impl syn::spanned::Spanned,
        read: impl FnOnce(&mut Self),
    ) {
        let known = self.locals.len();
        self.locals.push(Local::Wall);
        let before = (self.is_const, self.returns_reference, self.owns_self);
        self.is_const = false;
        self.owns_self = false;
        self.within(attributes, at, read);
        (self.is_const, self.returns_reference, self.owns_self) = before;
        self.locals.truncate(known);
    }

    fn constant(&mut self, value: &syn::Expr) {
        let was_const = std::mem::replace(&mut self.is_const, true);
        self.expr(value, Moved);
        self.is_const = was_const;
    }

    fn imports(&mut self, tree: &syn::UseTree, before: String) {
        match tree {
            syn::UseTree::Path(tree) => {
                self.imports(&tree.tree, format!("{before}{}::", tree.ident));
            }
            syn::UseTree::Group(tree) => {
                tree.items
                    .iter()
                    .for_each(|tree| self.imports(tree, before.clone()));
            }
            syn::UseTree::Glob(tree) => self.push(Seen::GlobImport(before), tree.bytes()),
            syn::UseTree::Name(_) | syn::UseTree::Rename(_) => {}
        }
    }
}

fn joined(one: Known, other: Known) -> Known {
    match one == other {
        true => one,
        false => plain_if(one != Other && other != Other),
    }
}

fn operator(op: &syn::BinOp) -> String {
    use syn::BinOp::*;
    let text = match op {
        Add(_) => "+",
        Sub(_) => "-",
        Mul(_) => "*",
        Div(_) => "/",
        Rem(_) => "%",
        BitXor(_) => "^",
        BitAnd(_) => "&",
        BitOr(_) => "|",
        Shl(_) => "<<",
        Shr(_) => ">>",
        Eq(_) => "==",
        Ne(_) => "!=",
        Lt(_) => "<",
        Le(_) => "<=",
        Gt(_) => ">",
        Ge(_) => ">=",
        AddAssign(_) => "+=",
        SubAssign(_) => "-=",
        MulAssign(_) => "*=",
        DivAssign(_) => "/=",
        RemAssign(_) => "%=",
        BitXorAssign(_) => "^=",
        BitAndAssign(_) => "&=",
        BitOrAssign(_) => "|=",
        ShlAssign(_) => "<<=",
        ShrAssign(_) => ">>=",
        _ => "an operator",
    };
    text.to_string()
}

fn attributes_of(value: &syn::Expr) -> &[syn::Attribute] {
    macro_rules! attributes {
        ($($kind:ident)*) => {
            match value {
                $(syn::Expr::$kind(value) => &value.attrs,)*
                _ => &[],
            }
        };
    }
    attributes!(
        Array Assign Async Await Binary Block Break Call Cast Closure Const Continue Field ForLoop
        Group If Index Infer Let Lit Loop Macro Match MethodCall Paren Path Range RawAddr Reference
        Repeat Return Struct Try TryBlock Tuple Unary Unsafe While Yield
    )
}

/// The primitive names that this piece gives to something else.
pub fn taken_names(code: &Code) -> Vec<String> {
    struct Find(Vec<String>);
    impl Find {
        fn take(&mut self, name: &syn::Ident) {
            let name = name.to_string();
            if NUMBERS.contains(&&name[..]) {
                self.0.push(name);
            }
        }
    }
    impl<'a> syn::visit::Visit<'a> for Find {
        fn visit_item_struct(&mut self, item: &'a syn::ItemStruct) {
            self.take(&item.ident);
        }
        fn visit_item_enum(&mut self, item: &'a syn::ItemEnum) {
            self.take(&item.ident);
        }
        fn visit_item_union(&mut self, item: &'a syn::ItemUnion) {
            self.take(&item.ident);
        }
        fn visit_item_type(&mut self, item: &'a syn::ItemType) {
            self.take(&item.ident);
        }
        fn visit_use_path(&mut self, path: &'a syn::UsePath) {
            // `use std::str` is a module, which leaves the type its name.
            if path.ident != "std" && path.ident != "core" {
                syn::visit::visit_use_path(self, path);
            }
        }
        fn visit_use_rename(&mut self, item: &'a syn::UseRename) {
            self.take(&item.rename);
        }
        fn visit_use_name(&mut self, item: &'a syn::UseName) {
            self.take(&item.ident);
        }
        fn visit_type_param(&mut self, param: &'a syn::TypeParam) {
            self.take(&param.ident);
        }
    }
    let mut find = Find(Vec::new());
    match code {
        Code::Function(item) => syn::visit::visit_item_fn(&mut find, item),
        Code::Method(item) => syn::visit::visit_impl_item_fn(&mut find, item),
        Code::TraitMethod(item) => syn::visit::visit_trait_item_fn(&mut find, item),
        Code::Value(_, value) => syn::visit::visit_expr(&mut find, value),
        Code::Nothing => {}
    }
    find.0
}

/// Whether `main` returns something that the start of the program looks at: `Termination`, and `Debug` of an error.
pub fn has_result(signature: &syn::Signature) -> bool {
    !matches!(&signature.output, syn::ReturnType::Default)
}

/// The aliases in the code of a piece.
pub fn alias_names(code: &Code) -> Vec<String> {
    struct Find(Vec<String>);
    impl<'a> syn::visit::Visit<'a> for Find {
        fn visit_item_type(&mut self, item: &'a syn::ItemType) {
            self.0.push(item.ident.to_string());
        }
    }
    let mut find = Find(Vec::new());
    match code {
        Code::Function(item) => syn::visit::visit_item_fn(&mut find, item),
        Code::Method(item) => syn::visit::visit_impl_item_fn(&mut find, item),
        Code::TraitMethod(item) => syn::visit::visit_trait_item_fn(&mut find, item),
        Code::Value(_, value) => syn::visit::visit_expr(&mut find, value),
        Code::Nothing => {}
    }
    find.0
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
                may_be_reference(&field.ty, names),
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
}

pub fn header(text: &str) -> Option<Header> {
    let item: syn::ItemImpl = syn::parse_str(text).ok()?;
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
            start: item.bytes().start,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `Names` has the features of all packages together, so one that is on in some package can be off in the one with the
    /// condition, and the other way round.
    #[test]
    fn only_a_feature_that_no_package_can_have_is_off_for_sure() {
        let names = Names {
            features: HashSet::from(["loud".to_string()]),
            ..Names::default()
        };
        let is_off = |condition: &str| {
            let item: syn::ItemFn = syn::parse_str(&format!("#[cfg({condition})] fn f() {{}}"))
                .expect("a function");
            is_off(&item.attrs, &names)
        };
        assert!(is_off("feature = \"nobody\""));
        assert!(is_off("all(feature = \"loud\", feature = \"nobody\")"));
        for condition in [
            "feature = \"loud\"",
            "not(feature = \"loud\")",
            "not(feature = \"nobody\")",
            "any(feature = \"loud\", feature = \"nobody\")",
        ] {
            assert!(!is_off(condition), "{condition}");
        }
    }
}

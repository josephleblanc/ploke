//! What stands between `<` and `>`, and which constant it is. `design-outside-signatures.md`, section 12, has the rules.

use syn::visit::Visit;

use super::ty::{Arg, Const, OpenId, Ty};
use crate::parser::{
    nodes::{AnyTypeId, GenericParamNodeId},
    type_nodes::{GenericArg, GenericArgs, SegmentArgs},
};

/// Where a constant is written in a signature. Equal texts in one item have one place, and one value: a text that can have two is
/// [`OpenId::Unread`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum ConstPlace {
    /// `MAX` in `Lamp<MAX>`, which has a node like a type.
    Word(AnyTypeId),
    /// The argument with this number of a type or trait, as `{ MAX }` in `Lamp<{ MAX }>`. An array has one, its length.
    Argument(AnyTypeId, u32),
    /// The default of a parameter.
    Default(GenericParamNodeId),
}

/// An integer, `bool` or `char` that is written as such. Only [`Self::read`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstValue {
    pub(super) value: Literal,
    /// Whether the type of the parameter has this value. If not, a lint refuses it, but where that is allowed `255` is `-1`
    /// for an `i8`.
    pub(super) fits: bool,
}

/// What is written. `b'a'` is a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Literal {
    /// Zero is never negative.
    Int {
        is_negative: bool,
        size: u128,
    },
    Bool(bool),
    Char(char),
}

impl Literal {
    pub fn int(is_negative: bool, size: u128) -> Self {
        Self::Int {
            is_negative: is_negative && size != 0,
            size,
        }
    }

    /// The number with a `-` before it. `None` for what has none.
    pub fn negative(self) -> Option<Self> {
        match self {
            Self::Int {
                is_negative: false,
                size,
            } => Some(Self::int(true, size)),
            Self::Int {
                is_negative: true, ..
            }
            | Self::Bool(_)
            | Self::Char(_) => None,
        }
    }

    fn of_syn(literal: &syn::Lit) -> Option<Self> {
        match literal {
            syn::Lit::Int(own) => Some(Self::int(false, own.base10_parse().ok()?)),
            syn::Lit::Byte(own) => Some(Self::int(false, own.value().into())),
            syn::Lit::Bool(own) => Some(Self::Bool(own.value)),
            syn::Lit::Char(own) => Some(Self::Char(own.value())),
            _ => None,
        }
    }

    /// Whether the built-in type `of` has it. `usize` and `isize` count with 32 bits, as nobody says for which
    /// computer the code is.
    fn fits(self, of: &str) -> bool {
        let (is_signed, bits) = match (self, of) {
            (Self::Bool(_), "bool") | (Self::Char(_), "char") => return true,
            (Self::Bool(_) | Self::Char(_), _) => return false,
            (_, "u8") => (false, 8),
            (_, "u16") => (false, 16),
            (_, "u32" | "usize") => (false, 32),
            (_, "u64") => (false, 64),
            (_, "u128") => (false, 128),
            (_, "i8") => (true, 8),
            (_, "i16") => (true, 16),
            (_, "i32" | "isize") => (true, 32),
            (_, "i64") => (true, 64),
            (_, "i128") => (true, 128),
            _ => return false,
        };
        let Self::Int { is_negative, size } = self else {
            return false;
        };
        match (is_signed, is_negative) {
            (false, true) => false,
            (false, false) => size <= u128::MAX >> (128 - bits),
            (true, true) => size <= 1 << (bits - 1),
            (true, false) => size < 1 << (bits - 1),
        }
    }
}

impl ConstValue {
    /// `of`: the type of the parameter, if that is written as a built-in one.
    pub fn read(value: Literal, of: Option<&str>) -> Self {
        Self {
            value,
            fits: of.is_some_and(|of| value.fits(of)),
        }
    }

    /// Whether both are the same value. `None`: nobody here knows.
    pub(crate) fn compare(&self, other: &Self) -> Option<bool> {
        let is_one_kind =
            std::mem::discriminant(&self.value) == std::mem::discriminant(&other.value);
        match self.value == other.value {
            true => Some(true),
            false => (self.fits && other.fits && is_one_kind).then_some(false),
        }
    }

    /// The length of an array that is written out, or `0`.
    pub(crate) fn length(count: usize) -> Self {
        Self::read(Literal::int(false, count as u128), Some("usize"))
    }

    pub(super) fn is_zero(&self) -> bool {
        self.value == Literal::int(false, 0)
    }
}

impl std::fmt::Display for ConstValue {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.value {
            Literal::Int { is_negative, size } => {
                let sign = if is_negative { "-" } else { "" };
                write!(out, "{sign}{size}")
            }
            Literal::Bool(value) => write!(out, "{value}"),
            Literal::Char(value) => write!(out, "{value:?}"),
        }
    }
}

/// A constant that no node stands for, such as the length of an array.
pub(crate) enum ConstText {
    /// `_`
    Hole,
    Literal(Literal),
    /// A word or path without arguments, that does not start with `::`. Which crate that is, only the edition says.
    Path(Vec<String>),
    /// A sum, a call and so on. Nobody here works it out.
    Other,
    /// The same with a macro in it, or text that cannot be read. `{ line!() }` is another number on the next line, so the same
    /// text in the same item can have two values.
    Changing,
}

/// Whether a macro is called in an expression.
#[derive(Default)]
struct HasMacro(bool);

impl<'ast> Visit<'ast> for HasMacro {
    fn visit_macro(&mut self, _: &'ast syn::Macro) {
        self.0 = true;
    }
}

impl ConstText {
    pub(crate) fn read(text: &str) -> Self {
        let read = syn::parse_str::<syn::Expr>(text);
        read.map_or(Self::Changing, |expr| Self::of(&expr))
    }

    pub(super) fn of(expr: &syn::Expr) -> Self {
        match expr {
            syn::Expr::Infer(_) => Self::Hole,
            expr => match Self::inside(expr) {
                Self::Other => {
                    let mut found = HasMacro::default();
                    found.visit_expr(expr);
                    if found.0 { Self::Changing } else { Self::Other }
                }
                known => known,
            },
        }
    }

    /// Braces around it change nothing.
    fn inside(expr: &syn::Expr) -> Self {
        let literal = |own: &syn::ExprLit| Literal::of_syn(&own.lit);
        let found = match expr {
            syn::Expr::Block(own) if own.label.is_none() && own.attrs.is_empty() => {
                return match &own.block.stmts[..] {
                    [syn::Stmt::Expr(expr, None)] => Self::inside(expr),
                    _ => Self::Other,
                };
            }
            syn::Expr::Lit(own) => literal(own),
            syn::Expr::Unary(own) if matches!(own.op, syn::UnOp::Neg(_)) => match &*own.expr {
                syn::Expr::Lit(own) => literal(own).and_then(Literal::negative),
                _ => None,
            },
            syn::Expr::Path(own) if own.qself.is_none() && own.path.leading_colon.is_none() => {
                let names = &own.path.segments;
                return match names.iter().all(|name| name.arguments.is_none()) {
                    true => Self::Path(names.iter().map(|name| name.ident.to_string()).collect()),
                    false => Self::Other,
                };
            }
            _ => None,
        };
        found.map_or(Self::Other, Self::Literal)
    }
}

/// All arguments of a path, each with the number that [`ConstPlace::Argument`] has.
pub(crate) fn angle(args: &[SegmentArgs]) -> impl Iterator<Item = (u32, &GenericArg)> {
    let args = args.iter().flat_map(|of| match &of.args {
        GenericArgs::Angle(args) => &args[..],
        GenericArgs::Fn { .. } => &[],
    });
    (0..).zip(args)
}

/// What the parameter says that an argument is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    Type,
    /// With its type, if that is written as a built-in one.
    Const(Option<&'static str>),
    /// The item was not found, or its package has no record.
    Unknown,
}

/// An argument as it is written, with all that it can mean there. What it is, only the parameter says: [`Self::for_param`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenArg {
    form: Form,
    place: OpenId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Form {
    /// `_` and `(_)`, with the type that it is for a type parameter.
    Hole(Ty),
    /// `MAX`: the type and the constant that this path is, each open if there is none.
    Path(Ty, Const),
    /// `&u8`
    Type(Ty),
    Literal(Literal),
    /// `{ MAX }`, or what nobody works out
    Const(Const),
}

impl ParamKind {
    /// For a parameter as it stands in types, such as `N`. What type a constant has is not in there.
    pub(super) fn of(param: &Arg) -> Self {
        match param {
            Arg::Type(_) => Self::Type,
            Arg::Const(_) => Self::Const(None),
            Arg::Open(_) => Self::Unknown,
        }
    }
}

impl WrittenArg {
    pub(crate) fn hole(ty: Ty, place: OpenId) -> Self {
        let form = Form::Hole(ty);
        Self { form, place }
    }

    /// One word without arguments.
    pub(crate) fn path(ty: Ty, value: Const, place: OpenId) -> Self {
        let form = Form::Path(ty, value);
        Self { form, place }
    }

    /// What can only be a type.
    pub(crate) fn of_type(ty: Ty, place: OpenId) -> Self {
        let form = Form::Type(ty);
        Self { form, place }
    }

    /// What can only be a constant. `named` says which one a path is.
    pub(crate) fn of_text<E>(
        text: ConstText,
        place: OpenId,
        named: impl FnOnce(&[String]) -> Result<Const, E>,
    ) -> Result<Self, E> {
        // A place in a signature is the same for equal texts in one item. One in a body is not.
        let place = match (&text, place) {
            (ConstText::Changing, OpenId::Const(_)) => OpenId::Unread,
            (_, place) => place,
        };
        let form = match text {
            ConstText::Hole => Form::Hole(Ty::Open(None)),
            ConstText::Literal(value) => Form::Literal(value),
            ConstText::Path(path) => Form::Const(named(&path)?),
            ConstText::Other | ConstText::Changing => Form::Const(Const::Open(Some(place))),
        };
        Ok(Self { form, place })
    }

    /// The parameter says what it is. For a type parameter this gives a type, and for a const parameter a constant.
    pub(crate) fn for_param(&self, kind: ParamKind) -> Arg {
        let open = Some(self.place);
        match kind {
            ParamKind::Type => Arg::Type(match &self.form {
                Form::Hole(ty) | Form::Path(ty, _) | Form::Type(ty) => ty.clone(),
                Form::Literal(_) | Form::Const(_) => Ty::Open(open),
            }),
            ParamKind::Const(of) => Arg::Const(self.as_const(of)),
            ParamKind::Unknown => match &self.form {
                Form::Hole(_) => Arg::Open(None),
                // rustc takes a word for a type if there is one (`visit_generic_arg`, `rustc_resolve/src/late.rs`).
                Form::Path(ty, _) if !matches!(ty, Ty::Open(_) | Ty::Outside { .. }) => {
                    Arg::Type(ty.clone())
                }
                Form::Path(..) => Arg::Open(open),
                Form::Type(ty) => Arg::Type(ty.clone()),
                Form::Literal(_) | Form::Const(_) => Arg::Const(self.as_const(None)),
            },
        }
    }

    /// For a parameter of the type `of`.
    pub(crate) fn as_const(&self, of: Option<&'static str>) -> Const {
        match &self.form {
            Form::Hole(_) => Const::Open(None),
            Form::Path(_, value) | Form::Const(value) => value.clone(),
            Form::Literal(value) => Const::Value(ConstValue::read(*value, of)),
            Form::Type(_) => Const::Open(Some(self.place)),
        }
    }

    /// For the length of an array.
    pub(crate) fn as_length(&self) -> Const {
        self.as_const(Some("usize"))
    }
}

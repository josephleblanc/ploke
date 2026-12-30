//! The code of a derived method, as rustc writes it. The measure is what `rustc -Zunpretty=expanded` shows, without the
//! declarations in `clone` that only check types.

use super::{BuiltinDerive, Data, DeriveItem, Param};

/// The releases for which `tests/derives.rs` has compared the code here with that of rustc, word for word. Each has its
/// text in `tests/rustc/derives_<release>.txt`.
pub const COMPARED: [&str; 1] = ["1.101.0"];

/// A release of rustc whose derives write the code that is here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComparedRustc(&'static str);

impl ComparedRustc {
    /// By what `rustc --version` prints, without the `rustc` in front: `1.101.0 (4fe83d837 2026-12-22)`. `None` for a
    /// release that was not compared: its derives can call something else.
    pub fn find(version: &str) -> Option<Self> {
        let release = version.split(' ').next()?;
        let found = COMPARED.into_iter().find(|it| *it == release);
        found.map(Self)
    }

    pub fn release(self) -> &'static str {
        self.0
    }
}

/// What the code of a derived method follows from, beside its item.
#[derive(Debug, Clone, Copy)]
pub struct Around<'a> {
    pub compiler: ComparedRustc,
    /// The derives of `std` in the same `#[derive(..)]`, and in those above it. With `Copy` among them, rustc writes
    /// another `clone`, and with `Ord` another `partial_cmp`.
    pub known: &'a [BuiltinDerive],
}

const EQUAL: &str = "::core::cmp::Ordering::Equal";
const DISCRIMINANT: &str = "::core::intrinsics::discriminant_value";
const UNREACHABLE: &str = "_ => unsafe { ::core::intrinsics::unreachable() }";

/// What rustc compares first, because it is cheap: `TyKind::maybe_scalar`, which has no `usize` and `isize`.
const SCALARS: [&str; 16] = [
    "bool", "char", "i8", "i16", "i32", "i64", "i128", "u8", "u16", "u32", "u64", "u128", "f16",
    "f32", "f64", "f128",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Braces,
    Tuple,
    Unit,
}

/// A variant, or a struct with its own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Variant {
    pub(super) name: String,
    pub(super) shape: Shape,
    pub(super) fields: Vec<Field>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Field {
    /// The name, or the number in a tuple.
    pub(super) name: String,
    pub(super) is_scalar: bool,
}

/// By the name alone, as rustc does.
pub(super) fn is_scalar(mut ty: &syn::Type) -> bool {
    loop {
        ty = match ty {
            syn::Type::Reference(outer) => &outer.elem,
            syn::Type::Ptr(outer) => &outer.elem,
            _ => break,
        };
    }
    match ty {
        syn::Type::Tuple(parts) => parts.elems.is_empty(),
        syn::Type::Path(path) => {
            let name = path.path.get_ident();
            name.is_some_and(|name| SCALARS.iter().any(|scalar| name == scalar))
        }
        _ => false,
    }
}

fn plain(name: &str) -> &str {
    name.trim_start_matches("r#")
}

fn joined(parts: impl Iterator<Item = String>, between: &str) -> String {
    parts.collect::<Vec<_>>().join(between)
}

/// A field in `self` and in `other`, as a method names it: a reference.
struct Value<'f> {
    field: &'f Field,
    own: String,
    other: String,
}

impl Value<'_> {
    fn is_equal(&self) -> String {
        let of = |text: &str| match text.trim_start_matches('&') {
            block if block.starts_with('{') => format!("({block})"),
            place => place.to_string(),
        };
        format!("{} == {}", of(&self.own), of(&self.other))
    }
}

impl Variant {
    /// The fields of a struct. Those of a packed one are copied, since a reference to them is not allowed.
    fn fields_of_struct(&self, is_packed: bool) -> Vec<Value<'_>> {
        let values = self.fields.iter().map(|field| {
            let of = |value: &str| match is_packed {
                true => format!("&{{ {value}.{} }}", field.name),
                false => format!("&{value}.{}", field.name),
            };
            Value {
                field,
                own: of("self"),
                other: of("other"),
            }
        });
        values.collect()
    }

    /// The names that the patterns of a variant bind.
    fn bound(&self) -> Vec<Value<'_>> {
        let values = self.fields.iter().enumerate().map(|(at, field)| Value {
            field,
            own: format!("__self_{at}"),
            other: format!("__arg1_{at}"),
        });
        values.collect()
    }

    /// `path { name: value }`, `path(value)` or `path`: an expression or a pattern.
    fn with(&self, path: &str, values: impl Iterator<Item = String>) -> String {
        match self.shape {
            Shape::Unit => path.to_string(),
            Shape::Tuple => format!("{path}({})", joined(values, ", ")),
            Shape::Braces => {
                let parts = self.fields.iter().zip(values);
                let parts = parts.map(|(field, value)| format!("{}: {value}", field.name));
                format!("{path} {{ {} }}", joined(parts, ", "))
            }
        }
    }

    fn pattern(&self, start: &str) -> String {
        let names = (0..self.fields.len()).map(|at| format!("{start}_{at}"));
        self.with(&format!("Self::{}", self.name), names)
    }

    /// What the method does with these fields. `path` makes the item or variant.
    fn code(&self, derive: BuiltinDerive, path: &str, values: &[Value<'_>]) -> String {
        match derive {
            BuiltinDerive::Clone => {
                let of = |value: &Value<'_>| format!("::core::clone::Clone::clone({})", value.own);
                self.with(path, values.iter().map(of))
            }
            BuiltinDerive::Default if values.is_empty() => format!("{path} {{}}"),
            BuiltinDerive::Default => {
                let of = |_: &Value<'_>| "::core::default::Default::default()".to_string();
                self.with(path, values.iter().map(of))
            }
            BuiltinDerive::Debug => self.shown(values),
            BuiltinDerive::Hash => {
                let of =
                    |value: &Value<'_>| format!("::core::hash::Hash::hash({}, state)", value.own);
                joined(values.iter().map(of), "; ")
            }
            BuiltinDerive::PartialEq if values.is_empty() => "true".to_string(),
            BuiltinDerive::PartialEq => {
                let (first, then): (Vec<_>, Vec<_>) =
                    values.iter().partition(|value| value.field.is_scalar);
                joined(first.into_iter().chain(then).map(Value::is_equal), " && ")
            }
            BuiltinDerive::Ord => Order::Whole.in_turn(values),
            BuiltinDerive::PartialOrd => Order::Partial.in_turn(values),
            // They have no methods.
            BuiltinDerive::Copy | BuiltinDerive::Eq => String::new(),
        }
    }

    /// `fmt`: up to five fields go to a function for that many, and more in a list.
    fn shown(&self, values: &[Value<'_>]) -> String {
        let name = plain(&self.name);
        let [before @ .., last] = values else {
            return format!("::core::fmt::Formatter::write_str(f, {name:?})");
        };
        let mut names = vec![name];
        if self.shape == Shape::Braces {
            names.extend(self.fields.iter().map(|field| plain(&field.name)));
        }
        let names = format!("{:?}", names.join(" "));
        // The last one can be of a type without a size, so it is handed over as a reference to the reference.
        let handed = before.iter().map(|value| value.own.clone());
        let handed = joined(handed.chain([format!("&{}", last.own)]), ", ");
        let count = values.len();
        if count <= 5 {
            return format!(
                "::core::fmt::Formatter::debug_struct_field{count}_finish(f, {names}, {handed})"
            );
        }
        let (declared, names) = match self.shape {
            Shape::Braces => (format!("let names: &'static _ = {names}; "), "names"),
            _ => (String::new(), &names[..]),
        };
        format!(
            "{declared}let values: &[&dyn ::core::fmt::Debug] = &[{handed}]; \
             ::core::fmt::Formatter::debug_struct_fields_finish(f, {names}, values)"
        )
    }
}

/// What `cmp` or `partial_cmp` calls and gives.
#[derive(Clone, Copy)]
enum Order {
    Whole,
    Partial,
}

impl Order {
    fn call(self, own: &str, other: &str) -> String {
        match self {
            Self::Whole => format!("::core::cmp::Ord::cmp({own}, {other})"),
            Self::Partial => format!("::core::cmp::PartialOrd::partial_cmp({own}, {other})"),
        }
    }

    fn equal(self) -> String {
        match self {
            Self::Whole => EQUAL.to_string(),
            Self::Partial => format!("::core::option::Option::Some({EQUAL})"),
        }
    }

    /// `inner` counts if the first is equal.
    fn then(self, first: &str, inner: &str) -> String {
        format!(
            "match {first} {{ {} => {inner}, cmp => cmp, }}",
            self.equal()
        )
    }

    fn in_turn(self, values: &[Value<'_>]) -> String {
        let mut calls = values
            .iter()
            .map(|value| self.call(&value.own, &value.other));
        let Some(last) = calls.next_back() else {
            return self.equal();
        };
        calls.rfold(last, |inner, call| self.then(&call, &inner))
    }
}

impl DeriveItem {
    /// What stands between the braces of the method.
    pub(super) fn code(&self, derive: BuiltinDerive, around: Around) -> String {
        use BuiltinDerive::{Clone, Copy, Default, Ord, PartialOrd};
        let has_types = self
            .params
            .iter()
            .any(|it| matches!(it, Param::Type { .. }));
        let is_with = |other| !has_types && around.known.contains(&other);
        match (&self.data, derive) {
            (Data::Union, _) => "*self".to_string(),
            (_, Clone) if is_with(Copy) => "*self".to_string(),
            (_, PartialOrd) if is_with(Ord) && !self.is_unit() => {
                "::core::option::Option::Some(::core::cmp::Ord::cmp(self, other))".to_string()
            }
            (Data::Struct(own), _) => {
                let values = own.fields_of_struct(self.packed.is_some());
                own.code(derive, &own.name, &values)
            }
            (Data::Enum { default, .. }, Default) => {
                let marked = default.as_ref().ok();
                marked.map_or(String::new(), |name| format!("Self::{name}"))
            }
            (Data::Enum { variants, .. }, _) => self.code_of_enum(derive, variants),
        }
    }

    /// Whether it has only one value and no list of fields.
    fn is_unit(&self) -> bool {
        match &self.data {
            Data::Struct(own) => own.shape == Shape::Unit,
            Data::Union => false,
            Data::Enum { variants, .. } => match &variants[..] {
                [] => true,
                [only] => only.shape == Shape::Unit,
                _ => false,
            },
        }
    }

    fn code_of_enum(&self, derive: BuiltinDerive, variants: &[Variant]) -> String {
        use BuiltinDerive::{Clone, Debug, Hash, Ord, PartialEq, PartialOrd};
        let of = |variant: &Variant| {
            let path = format!("{}::{}", self.name, variant.name);
            variant.code(derive, &path, &variant.bound())
        };
        let has_fields = variants.iter().any(|it| !it.fields.is_empty());
        match variants {
            [] => return "match *self {}".to_string(),
            [only] if !has_fields => return of(only),
            _ if !has_fields && derive == Debug => return self.name_of(variants),
            _ => {}
        }

        // The others compare or hash the number of the variant, and need no arm for one without fields.
        let is_each = matches!(derive, Clone | Debug);
        let is_pair = matches!(derive, PartialEq | PartialOrd | Ord);
        let is_only = variants.len() == 1;
        let arm = |variant: &Variant| {
            let own = variant.pattern("__self");
            let pattern = match is_pair {
                true => format!("({own}, {})", variant.pattern("__arg1")),
                false => own,
            };
            let code = of(variant);
            match code.contains(';') {
                true => format!("{pattern} => {{ {code} }} "),
                false => format!("{pattern} => {code}, "),
            }
        };
        let armed = variants
            .iter()
            .filter(|it| is_each || !it.fields.is_empty());
        let arms = joined(armed.map(arm), "");
        let empty = variants.iter().find(|it| it.fields.is_empty());
        let rest = match empty {
            _ if is_each => String::new(),
            Some(_) if derive == Hash => "_ => {}".to_string(),
            Some(empty) => format!("_ => {},", of(empty)),
            None if is_pair && !is_only => UNREACHABLE.to_string(),
            None => String::new(),
        };
        let on = if is_pair { "(self, other)" } else { "self" };
        let by_fields = |rest: &str| format!("match {on} {{ {arms}{rest} }}");
        if is_each || is_only {
            return by_fields(&rest);
        }

        let [own, other] = ["self", "other"].map(|of| format!("&{DISCRIMINANT}({of})"));
        let order = match derive {
            Hash => {
                let number = format!("::core::hash::Hash::hash({own}, state)");
                return match has_fields {
                    true => format!("{number}; {}", by_fields(&rest)),
                    false => number,
                };
            }
            Ord => Order::Whole,
            PartialOrd => Order::Partial,
            _ => {
                let same = format!("{DISCRIMINANT}(self) == {DISCRIMINANT}(other)");
                return match has_fields {
                    true => format!("{same} && {}", by_fields(&rest)),
                    false => same,
                };
            }
        };
        let number = order.call(&own, &other);
        match has_fields {
            false => number,
            true if is_number_first(variants) => order.then(&number, &by_fields(&rest)),
            true => by_fields(&format!("_ => {number},")),
        }
    }

    /// `fmt` of an enum without fields. From five variants on, all names are in one text, and each has its start there.
    fn name_of(&self, variants: &[Variant]) -> String {
        let is_long = variants.len() >= 5;
        let mut start = 0;
        let arms = variants.iter().map(|variant| {
            let name = plain(&variant.name);
            let path = variant.with(&format!("{}::{}", self.name, variant.name), [].into_iter());
            let arm = match is_long {
                true => format!("{path} => {start}usize, "),
                false => format!("{path} => {name:?}, "),
            };
            start += name.len() + 1;
            arm
        });
        let arms = joined(arms, "");
        let names = variants
            .iter()
            .map(|variant| plain(&variant.name).to_string());
        match is_long {
            true => format!(
                "::core::fmt::Formatter::debug_c_like_enum_write_str(f, {:?}, match self {{ {arms} }})",
                joined(names, " ")
            ),
            false => format!("::core::fmt::Formatter::write_str(f, match self {{ {arms} }})"),
        }
    }
}

/// Whether the numbers of the variants are compared before the fields, and not in the last arm: `discr_data_order` in
/// rustc.
fn is_number_first(variants: &[Variant]) -> bool {
    let full = variants.iter().enumerate();
    let full: Vec<_> = full
        .filter(|(_, it)| !it.fields.is_empty())
        .map(|(at, _)| at)
        .collect();
    full.len() > 2 && full.windows(2).any(|pair| pair[1] - pair[0] > 2)
}

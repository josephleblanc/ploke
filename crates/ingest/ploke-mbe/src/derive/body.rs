//! The code of a derived method, as rustc writes it.

use super::{BuiltinDerive, DeriveItem, ItemKind};

const EQUAL: &str = "::core::cmp::Ordering::Equal";
const NUMBERS: [&str; 18] = [
    "bool", "char", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16",
    "f32", "f64", "f128",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Braces,
    Tuple,
    Unit,
}

/// A struct has one, with its own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Variant {
    pub(super) name: String,
    pub(super) shape: Shape,
    pub(super) fields: Vec<Field>,
    pub(super) is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Field {
    pub(super) name: Option<String>,
    pub(super) ty: String,
    pub(super) is_number: bool,
}

pub(super) fn is_number(mut ty: &syn::Type) -> bool {
    while let syn::Type::Reference(it) = ty {
        ty = &it.elem;
    }
    if matches!(ty, syn::Type::Tuple(it) if it.elems.is_empty()) {
        return true;
    }
    let syn::Type::Path(it) = ty else { return false };
    it.path.get_ident().is_some_and(|name| NUMBERS.iter().any(|it| name == it))
}

fn plain(name: &str) -> &str {
    name.trim_start_matches("r#")
}

/// How a field is named in a method.
struct Value<'f> {
    field: &'f Field,
    own: String,
    other: String,
}

fn form() -> &'static str {
    static FORM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FORM.get_or_init(|| std::env::var("PLOKE_DERIVED").unwrap_or("rustc".into()))
}

/// `<Field as Trait>::method`, or `Trait::method`.
fn method(value: &Field, path: &str, name: &str) -> String {
    match form() {
        "typed" => format!("<{} as {path}>::{name}", value.ty),
        _ => format!("{path}::{name}"),
    }
}

impl Variant {
    fn values(&self, is_packed: bool) -> Vec<Value<'_>> {
        let values = self.fields.iter().enumerate().map(|(at, field)| {
            let name = field.name.clone().unwrap_or(at.to_string());
            let of = |value: &str| match is_packed {
                true => format!("&{{ {value}.{name} }}"),
                false => format!("&{value}.{name}"),
            };
            Value {
                field,
                own: of("self"),
                other: of("other"),
            }
        });
        values.collect()
    }

    fn bound_values(&self) -> Vec<Value<'_>> {
        let values = self.fields.iter().enumerate();
        let values = values.map(|(at, field)| Value {
            field,
            own: format!("__self_{at}"),
            other: format!("__arg1_{at}"),
        });
        values.collect()
    }

    fn built(&self, path: &str, values: impl Iterator<Item = String>) -> String {
        match self.shape {
            Shape::Unit => path.to_string(),
            Shape::Tuple => format!("{path}({})", values.collect::<Vec<_>>().join(", ")),
            Shape::Braces => {
                let named = self.fields.iter().zip(values);
                let named = named.map(|(field, value)| {
                    format!("{}: {value}", field.name.as_ref().expect("a name"))
                });
                format!("{path} {{ {} }}", named.collect::<Vec<_>>().join(", "))
            }
        }
    }

    fn pattern(&self, prefix: &str) -> String {
        let path = format!("Self::{}", self.name);
        let names = (0..self.fields.len()).map(|at| format!("{prefix}_{at}"));
        match self.shape {
            Shape::Braces => {
                let named = self.fields.iter().zip(names);
                let named = named.map(|(field, name)| {
                    format!("{}: {name}", field.name.as_ref().expect("a name"))
                });
                format!("{path} {{ {} }}", named.collect::<Vec<_>>().join(", "))
            }
            _ => self.built(&path, names),
        }
    }
}

/// `match { .. }` for all but the last field, which stands inside.
fn in_turn(values: &[Value<'_>], derive: BuiltinDerive) -> String {
    let (path, name, wrap) = match derive {
        BuiltinDerive::Ord => ("::core::cmp::Ord", "cmp", false),
        _ => ("::core::cmp::PartialOrd", "partial_cmp", true),
    };
    let equal = some(EQUAL, wrap);
    let folded = values.iter().rfold(None, |inner: Option<String>, value| {
        let call = format!("{}({}, {})", method(value.field, path, name), value.own, value.other);
        Some(match inner {
            None => call,
            Some(inner) => format!("match {call} {{ {equal} => {inner}, cmp => cmp, }}"),
        })
    });
    folded.unwrap_or(equal)
}

fn some(value: &str, wrap: bool) -> String {
    match wrap {
        true => format!("::core::option::Option::Some({value})"),
        false => value.to_string(),
    }
}

fn same(values: &[Value<'_>]) -> String {
    let of = |value: &Value<'_>| match form() {
        "typed" => format!(
            "<{} as ::core::cmp::PartialEq>::eq({}, {})",
            value.field.ty, value.own, value.other
        ),
        _ => {
            let bare = |text: &str| match text.trim_start_matches('&') {
                block if block.starts_with('{') => format!("({block})"),
                other => other.to_string(),
            };
            format!("{} == {}", bare(&value.own), bare(&value.other))
        }
    };
    let (first, second): (Vec<_>, Vec<_>) = values.iter().partition(|it| it.field.is_number);
    let all: Vec<_> = first.into_iter().chain(second).map(of).collect();
    match all.is_empty() {
        true => "true".to_string(),
        false => all.join(" && "),
    }
}

fn hashed(values: &[Value<'_>]) -> String {
    let of = |value: &Value<'_>| {
        let path = method(value.field, "::core::hash::Hash", "hash");
        format!("{path}({}, state)", value.own)
    };
    values.iter().map(of).collect::<Vec<_>>().join("; ")
}

const DISCRIMINANT: &str = "::core::intrinsics::discriminant_value";

impl DeriveItem {
    fn has_types(&self) -> bool {
        self.params.iter().any(|it| matches!(it, super::Param::Type { .. }))
    }

    /// The code inside of `{}`.
    pub(super) fn body(&self, derive: BuiltinDerive) -> String {
        use BuiltinDerive::*;
        if ["none", "old"].contains(&form()) {
            return String::new();
        }
        let is_packed = self.packed.is_some();
        let simple = !self.has_types();
        match (self.kind, derive) {
            (_, Copy | Eq) => return String::new(),
            (ItemKind::Union, _) => return "*self".to_string(),
            (_, Clone) if simple && self.has_copy => return "*self".to_string(),
            (ItemKind::Enum, Default) => {
                let mut marked = self.variants.iter().filter(|it| it.is_default);
                return format!("Self::{}", marked.next().expect("it was checked").name);
            }
            (_, PartialOrd) if simple && self.has_ord && !self.is_unit() => {
                return "::core::option::Option::Some(::core::cmp::Ord::cmp(self, other))".into();
            }
            (ItemKind::Struct, _) => {
                let own = &self.variants[0];
                return self.code_for(derive, own, &self.name, &own.values(is_packed));
            }
            (ItemKind::Enum, _) => {}
        }
        let [first, rest @ ..] = &self.variants[..] else {
            return "match *self {}".to_string();
        };
        let has_no_fields = self.variants.iter().all(|it| it.fields.is_empty());
        let is_one = rest.is_empty();
        let of = |variant: &Variant| {
            let path = format!("{}::{}", self.name, variant.name);
            self.code_for(derive, variant, &path, &variant.bound_values())
        };
        if has_no_fields && is_one {
            return of(first);
        }
        if has_no_fields && derive == Debug {
            return self.word();
        }
        let unify = !matches!(derive, Clone | Debug);
        let two = matches!(derive, PartialEq | PartialOrd | Ord);
        let mut arms = String::new();
        let mut last = String::new();
        if !(has_no_fields && unify) {
            for variant in self.variants.iter().filter(|it| !(unify && it.fields.is_empty())) {
                let pattern = variant.pattern("__self");
                let pattern = match two {
                    true => format!("({pattern}, {})", variant.pattern("__arg1")),
                    false => pattern,
                };
                let code = of(variant);
                match derive == Hash && variant.fields.len() > 1 {
                    true => arms += &format!("{pattern} => {{ {code} }} "),
                    false => arms += &format!("{pattern} => {code}, "),
                }
            }
            let empty = self.variants.iter().find(|it| it.fields.is_empty());
            last = match empty {
                Some(_) if derive == Hash => "_ => {}".to_string(),
                Some(empty) if unify => format!("_ => {},", of(empty)),
                _ if two && !is_one => "_ => unsafe { ::core::intrinsics::unreachable() }".into(),
                _ => String::new(),
            };
        }
        let on = if two { "(self, other)" } else { "self" };
        let matched = |last: &str| format!("match {on} {{ {arms}{last} }}");
        if !unify || is_one {
            return matched(&last);
        }
        let numbers = format!("&{DISCRIMINANT}(self), &{DISCRIMINANT}(other)");
        match derive {
            PartialEq => {
                let same = match form() {
                    "typed" => format!("<isize as ::core::cmp::PartialEq>::eq({numbers})"),
                    _ => format!("{DISCRIMINANT}(self) == {DISCRIMINANT}(other)"),
                };
                match has_no_fields {
                    true => same,
                    false => format!("{same} && {}", matched(&last)),
                }
            }
            Hash => {
                let path = match form() {
                    "typed" => "<isize as ::core::hash::Hash>::hash",
                    _ => "::core::hash::Hash::hash",
                };
                let number = format!("{path}(&{DISCRIMINANT}(self), state)");
                match has_no_fields {
                    true => number,
                    false => format!("{number}; {}", matched(&last)),
                }
            }
            _ => {
                let (path, wrap) = match derive {
                    Ord => ("::core::cmp::Ord::cmp", false),
                    _ => ("::core::cmp::PartialOrd::partial_cmp", true),
                };
                let path = match form() {
                    "typed" => format!("<isize as {}", path.replace("Ord::", "Ord>::")),
                    _ => path.to_string(),
                };
                let number = format!("{path}({numbers})");
                if has_no_fields {
                    number
                } else if self.has_number_first() || last.is_empty() {
                    let equal = some(EQUAL, wrap);
                    format!("match {number} {{ {equal} => {}, cmp => cmp, }}", matched(&last))
                } else {
                    matched(&format!("_ => {number},"))
                }
            }
        }
    }

    fn is_unit(&self) -> bool {
        match (self.kind, &self.variants[..]) {
            (_, []) => true,
            (_, [only]) => only.shape == Shape::Unit,
            _ => false,
        }
    }

    /// `discr_data_order` of rustc.
    fn has_number_first(&self) -> bool {
        let full: Vec<bool> = self.variants.iter().map(|it| !it.fields.is_empty()).collect();
        match full.iter().filter(|it| **it).count() {
            0 => true,
            1..=2 => false,
            _ => (0..full.len() - 1).any(|at| {
                full[at]
                    && full[at + 1..].iter().position(|it| *it).is_some_and(|next| next >= 2)
            }),
        }
    }

    /// `fmt` of an enum without fields.
    fn word(&self) -> String {
        let mut names = String::new();
        let mut arms = String::new();
        let is_long = self.variants.len() >= 5;
        for (at, variant) in self.variants.iter().enumerate() {
            let name = plain(&variant.name);
            let start = names.len();
            names += name;
            if at + 1 < self.variants.len() {
                names += " ";
            }
            let pattern = variant.pattern("").replacen("Self", &self.name, 1);
            arms += &match is_long {
                true => format!("{pattern} => {start}usize, "),
                false => format!("{pattern} => {name:?}, "),
            };
        }
        match is_long {
            true => format!(
                "::core::fmt::Formatter::debug_c_like_enum_write_str(f, {names:?}, match self {{ {arms} }})"
            ),
            false => format!("::core::fmt::Formatter::write_str(f, match self {{ {arms} }})"),
        }
    }

    fn code_for(
        &self,
        derive: BuiltinDerive,
        variant: &Variant,
        path: &str,
        values: &[Value<'_>],
    ) -> String {
        match derive {
            BuiltinDerive::Clone => {
                let of = |value: &Value<'_>| {
                    let path = method(value.field, "::core::clone::Clone", "clone");
                    format!("{path}({})", value.own)
                };
                variant.built(path, values.iter().map(of))
            }
            BuiltinDerive::Default if values.is_empty() => format!("{path} {{}}"),
            BuiltinDerive::Default => {
                let of = |value: &Value<'_>| {
                    format!("{}()", method(value.field, "::core::default::Default", "default"))
                };
                variant.built(path, values.iter().map(of))
            }
            BuiltinDerive::PartialEq => same(values),
            BuiltinDerive::Hash => hashed(values),
            BuiltinDerive::Ord | BuiltinDerive::PartialOrd => in_turn(values, derive),
            BuiltinDerive::Debug => shown(variant, values),
            BuiltinDerive::Copy | BuiltinDerive::Eq => unreachable!("they have no code"),
        }
    }
}

fn shown(variant: &Variant, values: &[Value<'_>]) -> String {
    let name = plain(&variant.name);
    let Some(last) = values.len().checked_sub(1) else {
        return format!("::core::fmt::Formatter::write_str(f, {name:?})");
    };
    let mut names = name.to_string();
    for field in &variant.fields {
        if let Some(name) = &field.name {
            names += " ";
            names += plain(name);
        }
    }
    let handed = values.iter().enumerate().map(|(at, value)| match at == last {
        true => format!("&{}", value.own),
        false => value.own.clone(),
    });
    let handed = handed.collect::<Vec<_>>().join(", ");
    let mut asked = String::new();
    if form() == "typed" {
        for field in &variant.fields {
            asked += &format!("let _ = <{} as ::core::fmt::Debug>::fmt; ", field.ty);
        }
    }
    let count = values.len();
    let code = match count <= 5 {
        true => format!("::core::fmt::Formatter::debug_struct_field{count}_finish(f, {names:?}, {handed})"),
        false => {
            let (first, second) = match variant.shape {
                Shape::Braces => (format!("let names: &'static _ = {names:?}; "), "names".to_string()),
                _ => (String::new(), format!("{names:?}")),
            };
            format!(
                "{first}let values: &[&dyn ::core::fmt::Debug] = &[{handed}]; \
                 ::core::fmt::Formatter::debug_struct_fields_finish(f, {second}, values)"
            )
        }
    };
    // An arm of a `match` is one expression.
    match (count > 5 || !asked.is_empty()) && values[0].own.starts_with("__self") {
        true => format!("{{ {asked}{code} }}"),
        false => format!("{asked}{code}"),
    }
}

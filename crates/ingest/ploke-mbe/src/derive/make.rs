//! The text of an impl.

use super::{BuiltinDerive, DeriveError, DeriveItem, ItemKind, Param};
use crate::error::DeriveFault;

const COPY: &str = "::core::marker::Copy";
/// The parameter of `hash`, the only method here that has one.
pub(super) const HASHER: &str = "__H";

/// The path of the trait, and its methods. rustc writes the body of a method in a way that changes from release to
/// release. It follows from the fields, and the graph has no bodies, so it is left out, with a word in its place.
fn text_of(derive: BuiltinDerive) -> (&'static str, &'static str) {
    match derive {
        BuiltinDerive::Clone => (
            "::core::clone::Clone",
            "fn clone(&self) -> Self { /* by the compiler */ }",
        ),
        BuiltinDerive::Copy => (COPY, ""),
        BuiltinDerive::Debug => (
            "::core::fmt::Debug",
            "fn fmt(&self, f: &mut ::core::fmt::Formatter) -> ::core::fmt::Result { /* by the compiler */ }",
        ),
        BuiltinDerive::Default => (
            "::core::default::Default",
            "fn default() -> Self { /* by the compiler */ }",
        ),
        BuiltinDerive::Eq => ("::core::cmp::Eq", ""),
        BuiltinDerive::Hash => (
            "::core::hash::Hash",
            "fn hash<__H: ::core::hash::Hasher>(&self, state: &mut __H) { /* by the compiler */ }",
        ),
        BuiltinDerive::Ord => (
            "::core::cmp::Ord",
            "fn cmp(&self, other: &Self) -> ::core::cmp::Ordering { /* by the compiler */ }",
        ),
        BuiltinDerive::PartialEq => (
            "::core::cmp::PartialEq",
            "fn eq(&self, other: &Self) -> bool { /* by the compiler */ }",
        ),
        BuiltinDerive::PartialOrd => (
            "::core::cmp::PartialOrd",
            "fn partial_cmp(&self, other: &Self) \
             -> ::core::option::Option<::core::cmp::Ordering> { /* by the compiler */ }",
        ),
    }
}

/// `<a, b>`, or nothing without a part.
fn angles(parts: impl IntoIterator<Item = String>) -> String {
    let parts: Vec<_> = parts.into_iter().collect();
    match parts.is_empty() {
        true => String::new(),
        false => format!("<{}>", parts.join(", ")),
    }
}

impl Param {
    fn name(&self) -> &str {
        match self {
            Self::Lifetime { name, .. } | Self::Type { name, .. } | Self::Const { name, .. } => {
                name
            }
        }
    }

    /// As the impl declares it. `made`: the traits that the derive asks of a type.
    fn declared(&self, made: &[&str]) -> String {
        let (name, bounds) = match self {
            Self::Const { name, ty } => return format!("const {name}: {ty}"),
            Self::Lifetime { name, bounds } => (name, bounds.clone()),
            Self::Type { name, bounds } => {
                let made = made.iter().map(|made| made.to_string());
                (name, made.chain(bounds.iter().cloned()).collect())
            }
        };
        match bounds.is_empty() {
            true => name.clone(),
            false => format!("{name}: {}", bounds.join(" + ")),
        }
    }
}

impl BuiltinDerive {
    /// The trait that it implements.
    pub fn implements(self) -> &'static str {
        text_of(self).0
    }
}

impl DeriveItem {
    /// The item as `self`, which has the types that macro calls made, with what rustc says to the text with the calls:
    /// a derive comes before the calls inside its item, and refuses some.
    pub fn as_written(self, written: Self) -> Self {
        let projections = written.projections.and(self.projections);
        Self {
            projections,
            ..self
        }
    }

    /// The impl that rustc makes for the derive, as one item.
    pub fn expand(&self, derive: BuiltinDerive) -> Result<String, DeriveError> {
        use BuiltinDerive::{Clone, Copy, Default, Eq};
        let refuse = |fault| Err(DeriveError { at: None, fault });
        let is_union = self.kind == ItemKind::Union;
        if is_union && !matches!(derive, Clone | Copy | Eq) {
            return refuse(DeriveFault::Union);
        }
        if self.packed.is_some() && self.kind == ItemKind::Enum {
            let fault = DeriveFault::PackedEnum;
            return Err(DeriveError {
                at: self.packed,
                fault,
            });
        }
        let (path, methods) = text_of(derive);
        let mut bounds = vec![path];
        if derive == Default && self.default.clone()? {
            bounds.clear();
        }
        if is_union && derive == Clone {
            bounds.insert(0, COPY);
        }
        // The methods of a packed type copy its fields, since a reference to one is not allowed.
        if self.packed.is_some() && !matches!(derive, Copy | Default) {
            bounds.push(COPY);
        }
        let mut predicates = self.predicates.clone();
        let projections = self.projections.as_ref().map_err(|error| error.clone())?;
        // Without a bound there is nothing to say about the type.
        for projection in projections.iter().filter(|_| !bounds.is_empty()) {
            let lifetimes = angles(projection.lifetimes.iter().cloned());
            let binder = if lifetimes.is_empty() { "" } else { "for" };
            let (ty, bounds) = (&projection.ty, bounds.join(" + "));
            predicates.push(format!("{binder}{lifetimes} {ty}: {bounds}"));
        }
        let predicates = match predicates.is_empty() {
            true => String::new(),
            false => format!(" where {}", predicates.join(", ")),
        };
        let params = angles(self.params.iter().map(|param| param.declared(&bounds)));
        let names = angles(self.params.iter().map(|param| param.name().to_string()));
        let methods = methods.replace("/* by the compiler */", &self.body(derive));
        let name = &self.name;
        Ok(format!(
            "impl{params} {path} for {name}{names}{predicates} {{ {methods} }}"
        ))
    }
}

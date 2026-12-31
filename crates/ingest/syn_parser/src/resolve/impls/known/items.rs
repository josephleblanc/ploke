//! The record as a list of names, for a comparison with what another reader of the source sees.

use super::{
    super::{StdRecord, TraitKey, Ty, ty::TypeKey},
    Known, Record,
};

impl StdRecord {
    /// A line for each trait, type, impl, function and const, with the names in it, for a comparison with another reader.
    /// Of a path only the last name is there, as the other reader can have it from somewhere else.
    pub fn items(&self) -> Vec<String> {
        self.0.items(self.0.std())
    }
}

impl Known {
    /// See [`StdRecord::items`]. `known`: the record of one package.
    pub(super) fn items(&self, known: &Record) -> Vec<String> {
        let last = |path: &str| path.rsplit("::").next().expect("a name").to_string();
        let mut lines = Vec::new();
        for of in known.traits.iter() {
            let names = of.methods.iter().map(|own| own.name.clone());
            let names = names.chain(of.consts.iter().map(|own| own.name.clone()));
            let names = names.chain(of.assoc.keys().cloned());
            lines.push(format!("trait {}{}", last(&of.path), sorted(names)));
        }
        for of in known.types.iter() {
            let kind = if of.alias.is_some() { "alias" } else { "type" };
            lines.push(format!("{kind} {}", last(&of.path)));
        }
        for (def, items) in known.impls.iter().zip(known.items.iter()) {
            let of_trait = def.of_trait.as_ref().map(|of| match &of.key {
                TraitKey::Std(id) => last(&self.trait_of(*id).path),
                TraitKey::Outside { path } => path.last().cloned().unwrap_or_default(),
                TraitKey::Unnamed(_) => "?".to_string(),
                TraitKey::Own(_) => unreachable!("a record has no items of a package"),
            });
            let of_trait = of_trait.map(|name| {
                let sign = if def.is_negative { "!" } else { "" };
                format!("{sign}{name} for ")
            });
            let names = items.methods.iter().map(|own| own.name.clone());
            let names = names.chain(items.consts.iter().map(|own| own.name.clone()));
            let names = names.chain(def.assoc.keys().cloned());
            lines.push(format!(
                "impl {}{}{}",
                of_trait.unwrap_or_default(),
                self.head(&def.self_type),
                sorted(names)
            ));
        }
        let functions = known.functions.iter();
        lines.extend(functions.map(|(.., own)| format!("fn {}", own.name)));
        let consts = known.consts.iter();
        lines.extend(consts.map(|(.., own)| format!("const {}", own.name)));
        lines
    }

    fn head(&self, ty: &Ty) -> String {
        let last = |path: &str| path.rsplit("::").next().expect("a name").to_string();
        match ty {
            Ty::Item(TypeKey::Std(id), _) => last(&self.type_of(*id).path),
            Ty::Outside { path, .. } => path.last().cloned().unwrap_or_default(),
            Ty::Builtin(name) => name.to_string(),
            Ty::Never => "!".to_string(),
            Ty::Param(_) => "parameter".to_string(),
            Ty::Reference(true, _) => "&mut".to_string(),
            Ty::Reference(false, _) => "&".to_string(),
            Ty::Pointer(true, _) => "*mut".to_string(),
            Ty::Pointer(false, _) => "*const".to_string(),
            Ty::Slice(_) => "slice".to_string(),
            Ty::Array(..) => "array".to_string(),
            Ty::Tuple(parts) => format!("tuple {}", parts.len()),
            Ty::Function { .. } => "fn".to_string(),
            Ty::Object(_) => "dyn".to_string(),
            Ty::Assoc(_) => "projection".to_string(),
            Ty::Item(TypeKey::Own(_), _) | Ty::Var(_) | Ty::Opaque(..) | Ty::Open(_) => {
                "?".to_string()
            }
        }
    }
}

fn sorted(names: impl Iterator<Item = String>) -> String {
    let mut names: Vec<_> = names.collect();
    names.sort();
    match names.is_empty() {
        true => String::new(),
        false => format!(" {{ {} }}", names.join(", ")),
    }
}

//! Types as Rust writes them, for whoever checks or shows an answer.

use super::{
    known::{Home, Known},
    ty::{Arg, AssocOf, CodeOf, Const, Goal, OpaqueId, ParamKey, TraitKey, TraitRef, Ty, TypeKey},
    *,
};

/// Writes types that are of `std` with their full path, and `_` for what is not known.
pub(super) struct Text<'n> {
    pub(super) known: &'n Known,
    /// The name of an item or parameter of the package.
    pub(super) own: &'n dyn Fn(AnyNodeId) -> String,
}

fn joined(parts: Vec<String>) -> String {
    parts.join(", ")
}

fn in_brackets(parts: Vec<String>) -> String {
    match parts.is_empty() {
        true => String::new(),
        false => format!("<{}>", parts.join(", ")),
    }
}

fn mutable(is_mutable: bool) -> &'static str {
    if is_mutable { "mut " } else { "" }
}

impl Text<'_> {
    pub(super) fn ty(&self, ty: &Ty) -> String {
        match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                let id = match *id {
                    OrdinaryTypeDefId::Struct(id) => AnyNodeId::from(id),
                    OrdinaryTypeDefId::Enum(id) => id.into(),
                    OrdinaryTypeDefId::Union(id) => id.into(),
                    OrdinaryTypeDefId::TypeAlias(id) => id.into(),
                };
                format!("{}{}", (self.own)(id), in_brackets(self.args(args)))
            }
            Ty::Item(TypeKey::Std(id), args) => {
                let of = self.known.type_of(*id);
                let args = in_brackets(self.args(args));
                format!("{}{args}", of.home_path())
            }
            Ty::Param(key) => self.param(key),
            Ty::Var(_) | Ty::Open(_) => "_".to_string(),
            Ty::Builtin(name) => name.to_string(),
            Ty::Outside { path, args, .. } => {
                format!("{}{}", path.join("::"), in_brackets(self.args(args)))
            }
            Ty::Reference(is_mutable, inner) => {
                format!("&{}{}", mutable(*is_mutable), self.behind(inner))
            }
            Ty::Pointer(is_mutable, inner) => {
                let kind = if *is_mutable { "mut" } else { "const" };
                format!("*{kind} {}", self.behind(inner))
            }
            Ty::Slice(inner) => format!("[{}]", self.ty(inner)),
            Ty::Array(inner, length) => format!("[{}; {}]", self.ty(inner), self.value(length)),
            Ty::Tuple(parts) => match &parts[..] {
                [one] => format!("({},)", self.ty(one)),
                parts => format!("({})", self.types(parts)),
            },
            Ty::Function {
                parameters,
                output,
                is_unsafe,
                is_variadic,
                abi,
                lives: _,
            } => {
                let start = if *is_unsafe { "unsafe " } else { "" };
                let abi = abi.iter().map(|abi| format!("extern \"{abi}\" "));
                let abi: String = abi.collect();
                let more = if *is_variadic { ", ..." } else { "" };
                let inputs = self.types(parameters);
                format!("{start}{abi}fn({inputs}{more}){}", self.given(output))
            }
            Ty::Code(own) => {
                let (inputs, output) = (self.types(&own.inputs), self.given(&own.output));
                let of = match own.id.of {
                    CodeOf::Closure => "closure",
                    CodeOf::Async { .. } => return format!("{{async{output}}}"),
                    CodeOf::Function { .. } => "fn",
                };
                format!("{{{of}({inputs}){output}}}")
            }
            Ty::Never => "!".to_string(),
            Ty::Object(goals) => format!("dyn {}", self.bounds(goals)),
            Ty::Opaque(id, goals) => match id {
                OpaqueId::Async(_) | OpaqueId::Written(_) | OpaqueId::Std(_) => {
                    format!("impl {}", self.bounds(goals))
                }
            },
            Ty::Assoc(of) => {
                let AssocOf {
                    subject,
                    of_trait,
                    name,
                } = &**of;
                format!(
                    "<{} as {}>::{name}",
                    self.ty(subject),
                    self.of_trait(of_trait, &[])
                )
            }
        }
    }

    /// ` -> u8`, or nothing for `()`.
    pub(super) fn given(&self, output: &Ty) -> String {
        match output {
            Ty::Tuple(parts) if parts.is_empty() => String::new(),
            output => format!(" -> {}", self.ty(output)),
        }
    }

    pub(super) fn types(&self, types: &[Ty]) -> String {
        joined(types.iter().map(|ty| self.ty(ty)).collect())
    }

    /// `dyn Shape + Send` needs parentheses behind `&`.
    fn behind(&self, ty: &Ty) -> String {
        let text = self.ty(ty);
        match ty {
            Ty::Object(_) | Ty::Opaque(..) if text.contains(" + ") => format!("({text})"),
            _ => text,
        }
    }

    fn param(&self, key: &ParamKey) -> String {
        match key {
            ParamKey::Own(id) => (self.own)((*id).into()),
            ParamKey::Std(number) => self.known.param_name(*number).to_string(),
            ParamKey::SelfOf(_) | ParamKey::Object => "Self".to_string(),
        }
    }

    fn value(&self, value: &Const) -> String {
        match value {
            Const::Param(key) => self.param(key),
            Const::Var(_) | Const::Open(_) | Const::Item(_) => "_".to_string(),
            // An expression can have names that mean nothing outside of its item.
            Const::Value(value) => value.to_string(),
        }
    }

    pub(super) fn args(&self, args: &[Arg]) -> Vec<String> {
        let args = args.iter().map(|arg| match arg {
            Arg::Type(ty) => self.ty(ty),
            Arg::Const(value) => self.value(value),
            Arg::Open(_) => "_".to_string(),
        });
        args.collect()
    }

    fn path_of(&self, key: &TraitKey) -> String {
        match key {
            TraitKey::Own(id) => (self.own)((*id).into()),
            TraitKey::Std(id) => self.known.trait_of(*id).home_path(),
            TraitKey::Outside { path } => path.join("::"),
            TraitKey::Unnamed(_) => "?".to_string(),
        }
    }

    /// `Shape<u8, Unit = u8>`
    fn of_trait(&self, of: &TraitRef, equal: &[(&str, &Ty)]) -> String {
        let equal = equal
            .iter()
            .map(|(name, ty)| format!("{name} = {}", self.ty(ty)));
        let args = self.args(&of.args).into_iter().chain(equal);
        format!("{}{}", self.path_of(&of.key), in_brackets(args.collect()))
    }

    /// The bounds of `dyn` and `impl`, without the `Sized` that is always there.
    fn bounds(&self, goals: &[Goal]) -> String {
        let bounds = goals.iter().filter_map(|goal| {
            let Goal::Has(_, of_trait) = goal else {
                return None;
            };
            if of_trait.key == TraitKey::Std(self.known.sized()) {
                return None;
            }
            let equal = goals.iter().filter_map(|goal| match goal {
                Goal::Equal(of, ty) if of.of_trait == *of_trait => Some((&of.name[..], ty)),
                _ => None,
            });
            Some(self.of_trait(of_trait, &equal.collect::<Vec<_>>()))
        });
        bounds.collect::<Vec<_>>().join(" + ")
    }

    /// `T: Shape`
    pub(super) fn goal(&self, goal: &Goal) -> String {
        match goal {
            Goal::Has(ty, of) => format!("{}: {}", self.ty(ty), self.of_trait(of, &[])),
            Goal::Equal(of, ty) => {
                let of_trait = self.of_trait(&of.of_trait, &[(&of.name, ty)]);
                format!("{}: {of_trait}", self.ty(&of.subject))
            }
            Goal::Unknown(_) => "_".to_string(),
        }
    }
}

impl<'a> Impls<'a> {
    /// `ty` as Rust writes it: items of `std` with their full path, those of the package with their name, and `_` for what
    /// is not known.
    pub fn text(&self, ty: &Ty) -> String {
        self.texts(|text| text.ty(ty))
    }

    pub fn text_of_goal(&self, goal: &Goal) -> String {
        self.texts(|text| text.goal(goal))
    }

    fn texts(&self, of: impl FnOnce(&Text<'_>) -> String) -> String {
        let name = |id: AnyNodeId| self.name_of(id).unwrap_or_else(|| id.to_string());
        let text = Text {
            known: self.links.known,
            own: &name,
        };
        of(&text)
    }

    /// The same with other names for the items and parameters of the package.
    pub fn text_with(&self, ty: &Ty, own: &dyn Fn(AnyNodeId) -> String) -> String {
        let known = self.links.known;
        Text { known, own }.ty(ty)
    }

    fn name_of(&self, id: AnyNodeId) -> Option<String> {
        let defs = self.links.defs.values();
        let mut names = defs.filter(|node| node.any_id() == id);
        if let Some(node) = names.next() {
            return Some(node.name().to_string());
        }
        if let AnyNodeId::Trait(id) = id {
            return Some(self.links.trait_nodes.get(&id)?.name.clone());
        }
        None
    }
}

impl StdRecord {
    /// The names of all methods, some of them several times. That reads all of it.
    pub fn method_names(&self) -> impl Iterator<Item = &str> {
        let of_impls = self.0.std().items.iter().flat_map(|items| &items.methods);
        let of_traits = self.0.std().traits.iter().flat_map(|of| &of.methods);
        of_impls.chain(of_traits).map(|own| &own.name[..])
    }

    /// The path of each public trait, how many parameters it has, and the names of its associated types.
    pub fn traits(&self) -> impl Iterator<Item = (String, usize, Vec<&str>)> {
        let traits = self.0.std().traits.iter();
        let traits = traits.filter(|of| matches!(of.home, Home::Public(_)));
        traits.map(|of| {
            let path = of.home_path();
            (path, of.params_len(), of.assoc_names().collect())
        })
    }

    /// How many arguments a call of the item has, without `self`.
    pub fn takes(&self, item: StdItem) -> usize {
        self.0.signature_of(item).inputs.map_or(0, <[Ty]>::len)
    }

    /// What the item at `path` takes, gives and asks for, as Rust writes it: `["std", "vec", "Vec", "push"]`. One line for each,
    /// as several impls can have the name. For a type or trait the names of what it has.
    pub fn signatures(&self, path: &[&str]) -> Vec<String> {
        let known = &self.0;
        let own = |id: AnyNodeId| id.to_string();
        let text = Text { known, own: &own };
        let mut found = known.items_at(path);
        found.sort_unstable();
        let lines = found.into_iter().map(|item| {
            let of = known.signature_of(item);
            let mut asks: Vec<_> = known.asks_around(item).iter().chain(of.asks).collect();
            asks.dedup();
            let asks: Vec<_> = asks.into_iter().map(|goal| text.goal(goal)).collect();
            let asks = match asks.is_empty() {
                true => String::new(),
                false => format!(" where {}", asks.join(", ")),
            };
            let name = known.name_of(item);
            let params = in_brackets(text.args(&known.params_of(item)));
            let Some(inputs) = of.inputs else {
                return format!("{name}{params}: ?");
            };
            let own = known.self_of(item).map(|ty| format!("{} | ", text.ty(ty)));
            let own = own.unwrap_or_default();
            if let StdItem::Const(_) | StdItem::ConstOfImpl(..) | StdItem::ConstOfTrait(..) = item {
                return format!("{own}{name}: {}{asks}", text.ty(of.output));
            }
            let receiver = of.receiver.map(|ty| format!("self: {}", text.ty(ty)));
            let inputs = receiver
                .into_iter()
                .chain(inputs.iter().map(|ty| text.ty(ty)));
            let inputs = joined(inputs.collect());
            format!(
                "{own}{name}{params}({inputs}){}{asks}",
                text.given(of.output)
            )
        });
        lines.collect()
    }
}

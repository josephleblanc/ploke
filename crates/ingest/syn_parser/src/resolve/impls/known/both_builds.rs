//! A package can have other features once tests are built, and then it is there in two forms. Rust asks one of them for each
//! build. ploke reads the code of a member once for both, with the form that the tests use. So whatever is another thing in
//! the other form is left open here, as it is done for the items of the code itself: see [`crate::resolve::builds`].
//!
//! What only the form of the tests has stays as it is, if normal code cannot even name it.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use super::{
    super::{
        ImplDef, ImplKey,
        in_code::{Header, Of},
        lives::Lives,
        ty::{Arg, OpenId, PackageId, StdId, TraitKey, TraitRef, Ty, TypeKey},
    },
    Index, Items, Known, KnownTrait, Record, home_path,
    tree::NamedItem,
};

/// A record, and what is known by whoever can name all that is in it.
pub(super) struct Form<'r> {
    pub(super) package: PackageId,
    pub(super) record: &'r Record,
    pub(super) known: &'r Arc<Known>,
}

/// By the path of each item, what it says. A path can be there twice, in private modules.
type Texts = BTreeMap<String, HashSet<Vec<u8>>>;

impl Form<'_> {
    fn types(&self) -> Texts {
        let types = self.record.types.iter();
        texts(types.map(|of| (of.home_path(), self.known.text_of(of))))
    }

    /// Of a trait, all but its methods and constants.
    fn trait_head(&self, of: &KnownTrait) -> Vec<u8> {
        let flags = (of.is_auto, of.is_unsafe, of.is_open);
        let mut text = self.known.text_of(&flags);
        text.extend(self.known.text_of(&of.params));
        text.extend(self.known.text_of(&of.above));
        text.extend(self.known.text_of(&of.assoc));
        text.extend(self.known.text_of(&of.hidden_for));
        text
    }

    fn trait_heads(&self) -> Texts {
        let traits = self.record.traits.iter();
        texts(traits.map(|of| (of.home_path(), self.trait_head(of))))
    }

    fn trait_items(&self) -> Texts {
        let traits = self.record.traits.iter();
        texts(traits.flat_map(|of| {
            let methods = of.methods.iter().map(|one| self.known.text_of(one));
            let consts = of.consts.iter().map(|one| self.known.text_of(one));
            let all: Vec<_> = methods.chain(consts).collect();
            all.into_iter().map(|text| (of.home_path(), text))
        }))
    }

    fn traits(&self) -> Texts {
        let traits = self.record.traits.iter();
        texts(traits.map(|of| (of.home_path(), self.known.text_of(of))))
    }

    fn functions(&self) -> Texts {
        let all = self.record.functions.iter();
        texts(all.map(|of| (home_path(&of.0, &of.1), self.known.text_of(of))))
    }

    fn consts(&self) -> Texts {
        let all = self.record.consts.iter();
        texts(all.map(|of| (home_path(&of.0, &of.1), self.known.text_of(of))))
    }

    /// Each impl with its items, and its header alone.
    fn impls(&self) -> impl Iterator<Item = (Vec<u8>, Vec<u8>, (&ImplDef, &Items))> {
        let impls = self.record.impls.iter().zip(self.record.items.iter());
        impls.map(|(def, items)| {
            let header = self
                .known
                .text_of(&(def.self_type.clone(), def.of_trait.clone()));
            let mut all = self.known.text_of(def);
            all.extend(self.known.text_of(items));
            (all, header, (def, items))
        })
    }

    /// Whether the header names a type or trait of this package that `other` does not have.
    fn is_about_new(&self, def: &ImplDef, [types, traits]: [&Texts; 2]) -> bool {
        let is_new = |id: StdId, path: String, there: &Texts| {
            id.package == self.package && !there.contains_key(&path)
        };
        let mut is_new_type = |ty: &Ty| match ty {
            Ty::Item(TypeKey::Std(id), _) => {
                is_new(*id, self.known.type_of(*id).home_path(), types)
            }
            _ => false,
        };
        let of_trait = def.of_trait.as_ref();
        let is_new_trait = of_trait.is_some_and(|of| match of.key {
            TraitKey::Std(id) => is_new(id, self.known.trait_of(id).home_path(), traits),
            _ => false,
        });
        is_new_trait
            || def.self_type.any(&mut is_new_type)
            || of_trait.is_some_and(|of| of.any(&mut is_new_type))
    }

    /// What a name stands for, without numbers.
    fn text_of_item(&self, item: &NamedItem) -> String {
        let of_type = |id: StdId| self.known.type_of(id);
        match *item {
            NamedItem::Module(_) => "module".to_string(),
            NamedItem::Type(id) => format!("type {}", of_type(id).home_path()),
            NamedItem::Trait(id) => format!("trait {}", self.known.trait_of(id).home_path()),
            NamedItem::Constructor(id, variant) => {
                let of = of_type(id);
                let variant = variant.map(|at| &of.variants[at as usize]);
                format!("value {} {variant:?}", of.home_path())
            }
            NamedItem::Function(id) => {
                let (home, path, _) = &self.known.record(id).functions[id.at()];
                format!("function {}", home_path(home, path))
            }
            NamedItem::Value(id) => {
                let (home, path, _) = &self.known.record(id).consts[id.at()];
                format!("const {}", home_path(home, path))
            }
            NamedItem::Macro => "macro".to_string(),
        }
    }
}

/// Where the types and traits of the other form are in this one, by their numbers there. Of a package below that has two forms
/// too, nothing is here.
struct Same<'f> {
    own: &'f Form<'f>,
    other: PackageId,
    types: HashMap<StdId, StdId>,
    traits: HashMap<StdId, StdId>,
}

impl<'f> Same<'f> {
    fn of(own: &'f Form<'f>, other: &Form<'_>) -> Self {
        fn pairs(
            (own, own_paths): (PackageId, impl Iterator<Item = String>),
            (other, other_paths): (PackageId, impl Iterator<Item = String>),
        ) -> HashMap<StdId, StdId> {
            let mut by_path: HashMap<String, Option<StdId>> = HashMap::new();
            for (at, path) in own_paths.enumerate() {
                let id = Some(StdId::new(own, at));
                by_path
                    .entry(path)
                    .and_modify(|several| *several = None)
                    .or_insert(id);
            }
            let ids = other_paths.enumerate().filter_map(|(at, path)| {
                let id = by_path.get(&path).copied().flatten()?;
                Some((StdId::new(other, at), id))
            });
            ids.collect()
        }
        let types = |form: &Form<'_>| -> Vec<String> {
            form.record.types.iter().map(|of| of.home_path()).collect()
        };
        let traits = |form: &Form<'_>| -> Vec<String> {
            form.record.traits.iter().map(|of| of.home_path()).collect()
        };
        Self {
            own,
            other: other.package,
            types: pairs(
                (own.package, types(own).into_iter()),
                (other.package, types(other).into_iter()),
            ),
            traits: pairs(
                (own.package, traits(own).into_iter()),
                (other.package, traits(other).into_iter()),
            ),
        }
    }

    fn id(&self, id: StdId, own: &HashMap<StdId, StdId>) -> Option<StdId> {
        match id.package {
            package if package == self.other => own.get(&id).copied(),
            package => self.own.known.record_of(package).map(|_| id),
        }
    }

    /// The type as this form has it. What can be anything, or cannot be said here, is open.
    fn ty(&self, ty: &Ty) -> Ty {
        let types = |types: &[Ty]| types.iter().map(|ty| self.ty(ty)).collect();
        match ty {
            Ty::Item(TypeKey::Std(id), args) => match self.id(*id, &self.types) {
                Some(id) => Ty::Item(TypeKey::Std(id), self.args(args)),
                None => open(),
            },
            Ty::Builtin(name) => Ty::Builtin(name),
            Ty::Never => Ty::Never,
            Ty::Reference(is_mutable, inner) => {
                Ty::Reference(*is_mutable, Box::new(self.ty(inner)))
            }
            Ty::Pointer(is_mutable, inner) => Ty::Pointer(*is_mutable, Box::new(self.ty(inner))),
            Ty::Slice(inner) => Ty::Slice(Box::new(self.ty(inner))),
            Ty::Tuple(parts) => Ty::Tuple(types(parts)),
            _ => open(),
        }
    }

    fn args(&self, args: &[Arg]) -> Vec<Arg> {
        let args = args.iter().map(|arg| match arg {
            Arg::Type(ty) => Arg::Type(self.ty(ty)),
            // It has the place of a value, and an open type there fits each of them.
            Arg::Const(_) | Arg::Open(_) => Arg::Type(open()),
        });
        args.collect()
    }

    /// The header of an impl. A trait that this form does not have can be any.
    fn header(&self, def: &ImplDef) -> Of {
        let ty = self.ty(&def.self_type);
        let Some(of_trait) = &def.of_trait else {
            return Of::Type(ty);
        };
        let key = match of_trait.key {
            TraitKey::Std(id) => self.id(id, &self.traits).map(TraitKey::Std),
            _ => None,
        };
        let of_trait = key.map(|key| TraitRef {
            key,
            args: self.args(&of_trait.args),
            lives: Lives::NONE,
        });
        Of::Trait(of_trait, ty)
    }
}

fn open() -> Ty {
    Ty::Open(Some(OpenId::Unread))
}

/// Of its items. The other form can have more.
fn names_of(items: &Items) -> Vec<String> {
    let methods = items.methods.iter().map(|own| own.name.clone());
    methods
        .chain(items.consts.iter().map(|own| own.name.clone()))
        .collect()
}

fn texts(all: impl Iterator<Item = (String, Vec<u8>)>) -> Texts {
    let mut texts = Texts::new();
    for (path, text) in all {
        texts.entry(path).or_default().insert(text);
    }
    texts
}

/// The places in `own` of what is something else in `other`.
fn changed<'t>(
    own: impl Iterator<Item = (String, Vec<u8>)>,
    other: &'t Texts,
) -> impl Iterator<Item = (usize, String)> {
    own.enumerate().filter_map(|(at, (path, text))| {
        let there = other.get(&path)?;
        (!there.contains(&text)).then_some((at, path))
    })
}

impl Record {
    /// Leaves open what differs between `own`, which is this record, and `other`. Whether that is anything.
    pub(super) fn leave_open(&mut self, own: &Form<'_>, other: &Form<'_>) -> bool {
        let mut is_changed = false;
        let known = own.known;

        let types = other.types();
        let all = own.record.types.iter();
        let all = all.map(|of| (of.home_path(), known.text_of(of)));
        for (at, _) in changed(all, &types) {
            is_changed = true;
            let ty = &mut self.types[at];
            ty.is_partial = true;
            ty.alias = ty.alias.take().map(|_| open());
            ty.fields.iter_mut().for_each(|field| field.ty = open());
        }

        // A name that leads to one of these leads to nothing that is known.
        let mut gone: HashSet<NamedItem> = HashSet::new();
        let id = |at: usize| StdId::new(own.package, at);
        let all = own.record.functions.iter();
        let all = all.map(|of| (home_path(&of.0, &of.1), known.text_of(of)));
        gone.extend(changed(all, &other.functions()).map(|(at, _)| NamedItem::Function(id(at))));
        let all = own.record.consts.iter();
        let all = all.map(|of| (home_path(&of.0, &of.1), known.text_of(of)));
        gone.extend(changed(all, &other.consts()).map(|(at, _)| NamedItem::Value(id(at))));
        is_changed |= self.leave_names_open((own, other), &gone);

        let mut unread: BTreeSet<String> = BTreeSet::new();
        let traits = other.traits();
        let heads = other.trait_heads();
        let items = other.trait_items();
        let all = own.record.traits.iter();
        let all = all.map(|of| (of.home_path(), known.text_of(of)));
        for (at, path) in changed(all, &traits) {
            is_changed = true;
            let one = &mut self.traits[at];
            if !heads[&path].contains(&own.trait_head(one)) {
                unread.insert(format!(
                    "trait {path}, which is another one in the other build"
                ));
                continue;
            }
            one.is_partial = true;
            // Without its name nobody finds it. It keeps its place, since others are known by theirs.
            let there = items.get(&path);
            let is_there = |text| there.is_some_and(|all| all.contains(&text));
            for method in &mut one.methods {
                if !is_there(known.text_of(&*method)) {
                    method.name.clear();
                }
            }
            for value in &mut one.consts {
                if !is_there(known.text_of(&*value)) {
                    value.name.clear();
                }
            }
        }

        let in_other: Vec<_> = other.impls().collect();
        let there: HashSet<_> = in_other.iter().map(|(all, ..)| all).collect();
        let mut here = HashSet::new();
        let mut hidden = HashSet::new();
        let mut hidden_impls: HashSet<StdId> = HashSet::new();
        for (at, (all, header, (def, items))) in own.impls().enumerate() {
            let is_same = there.contains(&all);
            here.insert(all);
            if is_same || own.is_about_new(def, [&types, &traits]) {
                continue;
            }
            hidden.insert(header);
            self.hidden.push(Header {
                of: match &def.of_trait {
                    Some(of_trait) => Of::Trait(Some(of_trait.clone()), def.self_type.clone()),
                    None => Of::Type(def.self_type.clone()),
                },
                names: names_of(items),
                has_unread: true,
            });
            if let ImplKey::Std(id) = def.key {
                hidden_impls.insert(id);
            }
            if def.of_trait.is_none() {
                self.items[at] = Items::default();
            }
        }
        if !hidden_impls.is_empty() {
            self.index = Index::without(&self.impls, &hidden_impls);
        }
        let (own_types, own_traits) = (own.types(), own.traits());
        let same = Same::of(own, other);
        let mut has_more = false;
        for (all, header, (def, items)) in &in_other {
            let is_known = here.contains(all) || hidden.contains(header);
            if is_known || other.is_about_new(def, [&own_types, &own_traits]) {
                continue;
            }
            has_more = true;
            self.hidden.push(Header {
                of: same.header(def),
                names: names_of(items),
                has_unread: true,
            });
        }

        let headers = own.record.hidden.iter();
        let headers: HashSet<_> = headers.map(|of| known.text_of(of)).collect();
        let mut others = other.record.hidden.iter();
        if others.any(|of| !headers.contains(&other.known.text_of(of))) {
            unread.insert("code that only the build without tests has".to_string());
        }
        unread.extend(other.record.unread.iter().cloned());
        for line in unread {
            if !self.unread.contains(&line) {
                self.unread.push(line);
                is_changed = true;
            }
        }
        is_changed || has_more || !hidden.is_empty()
    }

    /// The same for the names in its modules.
    fn leave_names_open(
        &mut self,
        (own, other): (&Form<'_>, &Form<'_>),
        gone: &HashSet<NamedItem>,
    ) -> bool {
        let mut is_changed = false;
        for module in 0..self.tree.modules.len() {
            for items in self.tree.modules[module].names.values_mut() {
                if items.iter().any(|item| gone.contains(item)) {
                    items.clear();
                    is_changed = true;
                }
            }
        }
        let roots = own.record.tree.roots.iter();
        let mut next: Vec<(StdId, StdId)> = roots
            .filter_map(|(name, id)| Some((*id, *other.record.tree.roots.get(name)?)))
            .collect();
        let mut seen = HashSet::new();
        while let Some(pair) = next.pop() {
            if !seen.insert(pair) {
                continue;
            }
            let (here, there) = (own.known.module(pair.0), other.known.module(pair.1));
            // What is in a module of another package is left open there.
            let is_own = pair.0.package == own.package;
            for (name, items) in &there.names {
                let known = here.names.get(name);
                let text = |form: &Form<'_>, items: &[NamedItem]| -> BTreeSet<String> {
                    items.iter().map(|item| form.text_of_item(item)).collect()
                };
                let is_same = known.is_some_and(|known| text(own, known) == text(other, items));
                if is_same {
                    let module = |items: &[NamedItem]| {
                        items.iter().find_map(|item| match item {
                            NamedItem::Module(id) => Some(*id),
                            _ => None,
                        })
                    };
                    next.extend(known.and_then(|known| module(known).zip(module(items))));
                } else if is_own {
                    let module = &mut self.tree.modules[pair.0.at()];
                    module.names.insert(name.clone(), Vec::new());
                    is_changed = true;
                }
            }
            if is_own {
                let module = &mut self.tree.modules[pair.0.at()];
                is_changed |= there.is_open && !module.is_open;
                is_changed |= there.more_macros && !module.more_macros;
                module.is_open |= there.is_open;
                module.more_macros |= there.more_macros;
            }
        }
        is_changed
    }
}

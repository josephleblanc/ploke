//! What ploke knows of a program, translated for the solver.
//!
//! Where ploke does not know something, the solver has no word for it. But a clause about a feature that is not on leaves an
//! answer open, and the clause is a goal like any other. So an impl that can exist and was not read is an impl for each type
//! that asks for the feature "why it was not read", and a type that is not known is an associated type of such an impl.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt::{self, Debug};
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use rustc_type_ir::elaborate;
use rustc_type_ir::fast_reject::{SimplifiedType, TreatParams, simplify_type};
use rustc_type_ir::inherent::{self, GenericArg as _, IntoKind, SliceLike, Ty as _};
use rustc_type_ir::lang_items::SolverTraitLangItem as Lang;
use rustc_type_ir::predicates::Clause;
use rustc_type_ir::solve::{AdtDestructorKind, SizedTraitKind};
use rustc_type_ir::{
    self as ty, Binder, Const, EarlyBinder, IsRigid, Mutability, Region, RegionKind, TyKind,
    Upcast as _,
};
use syn_parser::resolve::impls::view;
use syn_parser::resolve::impls::{
    self as ploke, Arg, Doubt, Goal, OpaqueId, OpenId, ParamKey, TraitKey, TypeKey,
};

use super::interner::Cx;
use super::types::*;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeName {
    Known(TypeKey),
    /// A type of another package.
    Outside(Vec<String>),
    /// Stands for a type that is not known, in [`Program::open_type`].
    Open(Symbol, u32),
}

pub struct TypeOf {
    number: u32,
    pub name: TypeName,
    pub path: Symbol,
    pub params: List<GenericArg>,
    fields: OnceCell<List<Ty>>,
    is_struct: bool,
    is_partial: bool,
}

#[derive(Clone, Copy)]
pub struct Adt(pub &'static TypeOf);

impl PartialEq for Adt {
    fn eq(&self, other: &Self) -> bool {
        // Not by number: the tables of types stay when the next program comes.
        std::ptr::eq(self.0, other.0)
    }
}
impl Eq for Adt {}
impl Hash for Adt {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.number.hash(state);
    }
}
impl Debug for Adt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.path.0)
    }
}

impl Adt {
    fn fields(self) -> List<Ty> {
        self.0.fields.get().copied().unwrap_or_default()
    }

    fn last(self) -> Option<EarlyBinder<Cx, Ty>> {
        let last = self.0.is_struct.then(|| self.fields().last()).flatten()?;
        Some(EarlyBinder::bind_unchecked(last))
    }
}

impl inherent::AdtDef<Cx> for Adt {
    fn def_id(self) -> Def {
        Def::Type(self.0.number)
    }
    fn is_struct(self) -> bool {
        self.0.is_struct
    }
    fn is_packed(self) -> bool {
        false
    }
    fn struct_tail_ty(self, _: Cx) -> Option<EarlyBinder<Cx, Ty>> {
        self.last()
    }
    fn is_phantom_data(self) -> bool {
        self.0.path.0 == "marker::PhantomData"
    }
    fn is_manually_drop(self) -> bool {
        self.0.path.0 == "mem::ManuallyDrop"
    }
    fn field_representing_type_info(self, _: Cx, _: List<GenericArg>) -> Option<ty::FieldInfo<Cx>> {
        None
    }
    fn all_field_tys(self, _: Cx) -> EarlyBinder<Cx, impl IntoIterator<Item = Ty>> {
        EarlyBinder::bind_unchecked(self.fields().iter())
    }
    fn sizedness_constraint(self, _: Cx, _: SizedTraitKind) -> Option<EarlyBinder<Cx, Ty>> {
        self.last()
    }
    fn is_fundamental(self) -> bool {
        false
    }
    fn destructor(self, _: Cx) -> Option<AdtDestructorKind> {
        None
    }
}

pub struct Assoc {
    pub name: String,
    pub bounds: OnceCell<List<Clause<Cx>>>,
    pub default: OnceCell<Option<Ty>>,
}

pub struct TraitOf {
    pub key: TraitKey,
    pub path: Symbol,
    /// `Self` and the parameters.
    pub params: List<GenericArg>,
    pub lang: Option<Lang>,
    pub is_auto: bool,
    is_partial: bool,
    pub above: OnceCell<List<Clause<Cx>>>,
    pub assoc: RefCell<Vec<&'static Assoc>>,
    of_head: RefCell<HashMap<SimplifiedType<Def>, Vec<Def>>>,
    pub blanket: RefCell<Vec<Def>>,
}

pub struct ImplOf {
    pub params: List<GenericArg>,
    pub header: ty::TraitRef<Cx>,
    pub is_negative: bool,
    pub asks: List<Clause<Cx>>,
    /// By the number that the trait gives them.
    pub assoc: Vec<(u32, Ty)>,
    /// It stands for all that was not read.
    pub is_hidden: bool,
}

pub struct OpaqueOf {
    pub params: List<GenericArg>,
    keys: Vec<ParamKey>,
    pub bounds: OnceCell<List<Clause<Cx>>>,
}

type Column<T> = RefCell<Vec<&'static T>>;

fn add<T>(column: &Column<T>, make: impl FnOnce(u32) -> T) -> &'static T {
    let number = column.borrow().len() as u32;
    let new: &'static T = Box::leak(Box::new(make(number)));
    column.borrow_mut().push(new);
    new
}

#[derive(Default)]
pub struct Program {
    types: Column<TypeOf>,
    traits: Column<TraitOf>,
    impls: Column<ImplOf>,
    opaques: Column<OpaqueOf>,
    type_names: RefCell<HashMap<TypeName, u32>>,
    trait_keys: RefCell<HashMap<TraitKey, u32>>,
    opaque_keys: RefCell<HashMap<(OpaqueId, Vec<Goal>), u32>>,
    opaque_ids: RefCell<HashMap<OpaqueId, u32>>,
    hidden: RefCell<HashMap<(u32, Symbol), u32>>,
    langs: RefCell<Vec<(Lang, u32)>>,
    symbols: RefCell<HashMap<String, Symbol>>,
    expressions: Cell<u32>,
    unread: OnceCell<Option<Symbol>>,
    /// The trait whose only associated type is the type that nobody knows.
    open: Cell<u32>,
    /// What each trait of another package asks of a type, as its own supertraits were not read: a type that has it can
    /// have any other trait.
    loose: Cell<u32>,
    /// Whether impls that were not read are there: see [`super::Newer`].
    pub has_hidden: Cell<bool>,
    /// What had no translation, with how often.
    pub lost: RefCell<HashMap<String, usize>>,
}

const LANGS: [(&str, Lang); 14] = [
    ("marker::Sized", Lang::Sized),
    ("marker::MetaSized", Lang::MetaSized),
    ("marker::Copy", Lang::Copy),
    ("clone::Clone", Lang::Clone),
    ("ops::Fn", Lang::Fn),
    ("ops::FnMut", Lang::FnMut),
    ("ops::FnOnce", Lang::FnOnce),
    ("ops::FnPtr", Lang::FnPtrTrait),
    ("marker::FnPtr", Lang::FnPtrTrait),
    ("marker::Tuple", Lang::Tuple),
    ("marker::Destruct", Lang::Destruct),
    ("marker::Send", Lang::Send),
    ("marker::Sync", Lang::Sync),
    ("marker::Unpin", Lang::Unpin),
];

/// Bounds on these say nothing, as each type has them.
const EMPTY: [&str; 2] = ["marker::PointeeSized", "marker::Destruct"];

/// The names of the traits that `std` gives to tuples and to `fn(u8) -> u8` by macros.
const OF_TUPLES: [&str; 7] = [
    "fmt::Debug",
    "cmp::PartialEq",
    "cmp::Eq",
    "cmp::PartialOrd",
    "cmp::Ord",
    "hash::Hash",
    "default::Default",
];
const OF_FUNCTIONS: [&str; 7] = [
    "fmt::Debug",
    "fmt::Pointer",
    "cmp::PartialEq",
    "cmp::Eq",
    "cmp::PartialOrd",
    "cmp::Ord",
    "hash::Hash",
];

pub fn static_region() -> Region<Cx> {
    Region(RegionKind::ReStatic.stored())
}

/// `args` as parameters by their place.
fn numbered(args: &[Arg], from: u32) -> Vec<GenericArg> {
    let args = args.iter().zip(from..);
    let args = args.map(|(arg, at)| match arg {
        Arg::Type(_) => Ty::new(TyKind::Param(Param(at))).into(),
        Arg::Const(_) => Const::new(Cx, ty::ConstKind::Param(Param(at))).into(),
    });
    args.collect()
}

fn keys(args: &[Arg]) -> Vec<ParamKey> {
    let keys = args.iter().map(|arg| match arg {
        Arg::Type(ploke::Ty::Param(key)) | Arg::Const(ploke::Const::Param(key)) => key.clone(),
        other => unreachable!("a parameter, and not {other:?}"),
    });
    keys.collect()
}

fn trait_keys(of: &view::TraitView) -> Vec<ParamKey> {
    let own = ParamKey::SelfOf(Box::new(of.key.clone()));
    [own].into_iter().chain(keys(&of.params)).collect()
}

impl Program {
    pub fn new(view: &view::Program, reason: &dyn Fn(&Doubt) -> String) -> &'static Self {
        let own: &'static Self = Box::leak(Box::default());
        Cx.set(own);
        own.unread
            .set(view.unread.as_ref().map(|doubt| own.symbol(&reason(doubt))))
            .expect("the first");
        for of in &view.types {
            let name = TypeName::Known(of.key);
            own.add_type(name, &of.path, &numbered(&of.params, 0), |new| {
                new.is_struct = of.is_struct;
                new.is_partial = of.is_partial;
            });
        }
        for of in &view.traits {
            own.add_trait(of);
        }
        own.open.set(own.add_plain("not known", &["Type"]));
        own.loose
            .set(own.add_plain("a trait that was not read", &[]));
        // Now each name is known.
        for of in &view.types {
            let place = own.within(&keys(&of.params));
            let fields: Vec<_> = of.fields.iter().map(|field| place.ty(field)).collect();
            let def = own.type_at(own.type_names.borrow()[&TypeName::Known(of.key)]);
            let _ = def.fields.set(list(&fields));
        }
        for of in &view.traits {
            let keys = trait_keys(of);
            let place = own.within(&keys);
            let def = own.trait_at(own.trait_keys.borrow()[&of.key]);
            let _ = def.above.set(place.clauses(&of.above));
            for (at, one) in of.assoc.iter().enumerate() {
                let new = def.assoc.borrow()[at];
                let _ = new.bounds.set(place.clauses(&one.bounds));
                let _ = new.default.set(one.default.as_ref().map(|ty| place.ty(ty)));
            }
        }
        for of in &view.impls {
            own.add_impl(of);
        }
        own.add_made();
        own
    }

    pub fn symbol(&self, text: &str) -> Symbol {
        if let Some(known) = self.symbols.borrow().get(text) {
            return *known;
        }
        let new = Symbol(Box::leak(text.to_string().into_boxed_str()));
        self.symbols.borrow_mut().insert(text.to_string(), new);
        new
    }

    pub fn lose(&self, what: &str) {
        *self.lost.borrow_mut().entry(what.to_string()).or_default() += 1;
    }

    pub fn type_at(&self, number: u32) -> &'static TypeOf {
        self.types.borrow()[number as usize]
    }
    pub fn trait_at(&self, number: u32) -> &'static TraitOf {
        self.traits.borrow()[number as usize]
    }
    pub fn impl_at(&self, number: u32) -> &'static ImplOf {
        self.impls.borrow()[number as usize]
    }
    pub fn opaque_at(&self, number: u32) -> &'static OpaqueOf {
        self.opaques.borrow()[number as usize]
    }

    pub fn lang(&self, lang: Lang) -> Def {
        let langs = self.langs.borrow();
        let found = langs.iter().find(|(own, _)| *own == lang);
        Def::Trait(found.unwrap_or_else(|| panic!("no trait {lang:?}")).1)
    }

    fn add_type(
        &self,
        name: TypeName,
        path: &str,
        params: &[GenericArg],
        change: impl FnOnce(&mut TypeOf),
    ) -> &'static TypeOf {
        let path = self.symbol(path);
        let new = add(&self.types, |number| {
            let mut new = TypeOf {
                number,
                name: name.clone(),
                path,
                params: list(params),
                fields: OnceCell::new(),
                is_struct: false,
                is_partial: false,
            };
            change(&mut new);
            new
        });
        self.type_names.borrow_mut().insert(name, new.number);
        new
    }

    fn add_trait(&self, of: &view::TraitView) -> u32 {
        let own = Ty::new(TyKind::Param(Param(0))).into();
        let params: Vec<_> = [own].into_iter().chain(numbered(&of.params, 1)).collect();
        let is_std = matches!(of.key, TraitKey::Std(_));
        let lang = LANGS.iter().find(|(path, _)| is_std && *path == of.path);
        let lang = lang.map(|(_, lang)| lang);
        let path = self.symbol(&of.path);
        let number = self.traits.borrow().len() as u32;
        let assoc = of.assoc.iter().map(|one| new_assoc(&one.name));
        add(&self.traits, |_| TraitOf {
            key: of.key.clone(),
            path,
            params: list(&params),
            lang,
            is_auto: of.is_auto,
            is_partial: of.is_partial,
            above: OnceCell::new(),
            assoc: RefCell::new(assoc.collect()),
            of_head: RefCell::default(),
            blanket: RefCell::default(),
        });
        self.trait_keys.borrow_mut().insert(of.key.clone(), number);
        if let Some(lang) = lang {
            self.langs.borrow_mut().push((lang, number));
        }
        number
    }

    /// A trait that no program has.
    fn add_plain(&self, name: &str, assoc: &[&str]) -> u32 {
        let assoc = assoc.iter().map(|name| view::AssocView {
            name: name.to_string(),
            bounds: Vec::new(),
            default: None,
        });
        self.add_trait(&view::TraitView {
            key: TraitKey::Outside {
                id: None,
                path: vec![name.to_string()],
            },
            path: name.to_string(),
            params: Vec::new(),
            above: Vec::new(),
            assoc: assoc.collect(),
            is_auto: false,
            is_partial: false,
        })
    }

    fn add_impl_of(&self, new: ImplOf) -> Def {
        let Def::Trait(of) = new.header.def_id else {
            unreachable!("the ID of a trait");
        };
        let head = simplify_type(Cx, new.header.self_ty(), TreatParams::InstantiateWithInfer);
        let number = self.impls.borrow().len() as u32;
        let is_hidden = new.is_hidden;
        add(&self.impls, |_| new);
        let def = Def::Impl(number);
        let of = self.trait_at(of);
        match head {
            _ if is_hidden => {}
            Some(head) => of.of_head.borrow_mut().entry(head).or_default().push(def),
            None => of.blanket.borrow_mut().push(def),
        }
        def
    }

    fn add_impl(&self, of: &view::ImplView) {
        let place = self.within(&keys(&of.params));
        if let (ploke::Ty::Open(_), true) = (&of.self_type, self.is_auto(&of.of_trait.key)) {
            // ploke itself passes over it, as only an impl for the type decides about an auto trait.
            self.lose("an impl of an auto trait for a type that is not known");
            return;
        }
        let header = place.trait_ref(&of.self_type, &of.of_trait);
        let Def::Trait(number) = header.def_id else {
            unreachable!("the ID of a trait");
        };
        let assoc = of.assoc.iter();
        let assoc = assoc.map(|(name, ty)| (self.assoc_at(number, name), place.ty(ty)));
        self.add_impl_of(ImplOf {
            params: list(&numbered(&of.params, 0)),
            header,
            is_negative: of.is_negative,
            asks: place.clauses(&of.asks),
            assoc: assoc.collect(),
            is_hidden: false,
        });
    }

    /// The impls that `std` makes by macros or that the compiler has, if no impl is there yet.
    fn add_made(&self) {
        let find = |path: &str| {
            let traits = self.traits.borrow();
            let found = traits
                .iter()
                .position(|of| of.path.0 == path && matches!(of.key, TraitKey::Std(_)));
            found.map(|at| at as u32)
        };
        let has = |ty: Ty, of: Def, own: Ty| {
            let count = self.count_of(of);
            let args = std::iter::once(ty).chain((1..count).map(|_| own));
            ty::TraitRef::new(Cx, of, args)
        };
        let param = |at: u32| Ty::new(TyKind::Param(Param(at)));
        for path in OF_TUPLES {
            let Some(number) = find(path) else { continue };
            for len in 1..=12 {
                let head = SimplifiedType::Tuple(len as usize);
                if self.trait_at(number).of_head.borrow().contains_key(&head) {
                    continue;
                }
                let parts: Vec<_> = (0..len).map(param).collect();
                let whole = Ty::new_tup(Cx, &parts);
                let asks = parts.iter().flat_map(|part| {
                    let own = has(*part, Def::Trait(number), *part).upcast(Cx);
                    [own, has(*part, self.lang(Lang::Sized), *part).upcast(Cx)]
                });
                self.add_impl_of(ImplOf {
                    params: list(&parts.iter().map(|part| (*part).into()).collect::<Vec<_>>()),
                    header: has(whole, Def::Trait(number), whole),
                    is_negative: false,
                    asks: list(&asks.collect::<Vec<_>>()),
                    assoc: Vec::new(),
                    is_hidden: false,
                });
            }
        }
        let is_pointer = self
            .langs
            .borrow()
            .iter()
            .any(|(own, _)| *own == Lang::FnPtrTrait);
        if !is_pointer {
            self.lose("no trait `FnPtr`");
            return;
        }
        for path in OF_FUNCTIONS {
            let Some(number) = find(path) else { continue };
            let pointer = self.lang(Lang::FnPtrTrait);
            let blanket = self.trait_at(number).blanket.borrow().clone();
            let is_there = blanket.iter().any(|def| {
                let asks = self.impl_of(*def).asks.iter();
                let mut traits = asks.filter_map(|clause| clause.as_trait_clause());
                traits.any(|clause| clause.skip_binder().def_id() == pointer)
            });
            if is_there {
                continue;
            }
            self.add_impl_of(ImplOf {
                params: list(&[param(0).into()]),
                header: has(param(0), Def::Trait(number), param(0)),
                is_negative: false,
                asks: list(&[has(param(0), pointer, param(0)).upcast(Cx)]),
                assoc: Vec::new(),
                is_hidden: false,
            });
        }
    }

    pub fn trait_of(&self, def: Def) -> &'static TraitOf {
        match def {
            Def::Trait(number) | Def::Assoc(number, _) => self.trait_at(number),
            other => panic!("not of a trait: {other:?}"),
        }
    }
    pub fn impl_of(&self, def: Def) -> &'static ImplOf {
        match def {
            Def::Impl(number) | Def::Given(number, _) => self.impl_at(number),
            other => panic!("not of an impl: {other:?}"),
        }
    }

    pub fn params_of(&self, def: Def) -> List<GenericArg> {
        match def {
            Def::Type(number) => self.type_at(number).params,
            Def::Trait(_) | Def::Assoc(..) => self.trait_of(def).params,
            Def::Impl(_) | Def::Given(..) => self.impl_of(def).params,
            Def::Opaque(number) => self.opaque_at(number).params,
            Def::Expression(_) => List::default(),
        }
    }

    fn is_auto(&self, key: &TraitKey) -> bool {
        let number = self.trait_keys.borrow().get(key).copied();
        number.is_some_and(|number| self.trait_at(number).is_auto)
    }

    fn count_of(&self, def: Def) -> usize {
        self.params_of(def).len()
    }

    /// The number of the associated type `name` in a trait. One of another package gets it here.
    fn assoc_at(&self, of: u32, name: &str) -> u32 {
        let of = self.trait_at(of);
        let found = of.assoc.borrow().iter().position(|own| own.name == name);
        let at = found.unwrap_or_else(|| {
            if !matches!(of.key, TraitKey::Outside { .. }) {
                self.lose("an associated type that the trait does not declare");
            }
            of.assoc.borrow_mut().push(new_assoc(name));
            of.assoc.borrow().len() - 1
        });
        at as u32
    }

    fn trait_number(&self, of: &ploke::TraitRef) -> u32 {
        if let Some(known) = self.trait_keys.borrow().get(&of.key) {
            return *known;
        }
        let TraitKey::Outside { path, .. } = &of.key else {
            unreachable!("each trait of the program has a number");
        };
        let number = self.add_trait(&view::TraitView {
            key: of.key.clone(),
            path: path.join("::"),
            params: of.args.clone(),
            above: Vec::new(),
            assoc: Vec::new(),
            is_auto: false,
            is_partial: true,
        });
        let own = self.trait_at(number).params.0[0];
        let loose = ty::TraitRef::new(Cx, Def::Trait(self.loose.get()), [own]);
        let _ = self.trait_at(number).above.set(list(&[loose.upcast(Cx)]));
        number
    }

    /// `<X as NotKnown>::Type`, which has no value for the reason `why`.
    pub fn open_type(&self, why: Symbol, number: u32) -> Ty {
        let name = TypeName::Open(why, number);
        let known = self.type_names.borrow().get(&name).copied();
        let of = match known {
            Some(known) => self.type_at(known),
            None => self.add_type(name, why.0, &[], |_| {}),
        };
        let subject = Ty::new_adt(Cx, Adt(of), List::default());
        Ty::new_projection(Cx, IsRigid::No, Def::Assoc(self.open.get(), 0), [subject])
    }

    pub fn within<'p>(&'p self, params: &[ParamKey]) -> Place<'p> {
        Place {
            program: self,
            params: params.to_vec(),
            object: None,
        }
    }

    // ---- What was not read ----

    /// The impls that can be about the type of `of`.
    pub fn each_impl(&self, of: ty::TraitRef<Cx>) -> Vec<Def> {
        let Def::Trait(number) = of.def_id else {
            unreachable!("the ID of a trait");
        };
        let def = self.trait_at(number);
        if number == self.open.get() {
            let TyKind::Adt(subject, _) = of.self_ty().kind() else {
                return Vec::new();
            };
            let TypeName::Open(why, _) = subject.0.name else {
                return Vec::new();
            };
            return vec![self.hidden_impl(number, why, false)];
        }
        if number == self.loose.get() {
            return Vec::new();
        }
        let mut found = match simplify_type(Cx, of.self_ty(), TreatParams::AsRigid) {
            Some(head) => def.of_head.borrow().get(&head).cloned().unwrap_or_default(),
            None => def.of_head.borrow().values().flatten().copied().collect(),
        };
        found.extend(def.blanket.borrow().iter());
        if self.has_hidden.get() {
            // A type with an impl of an auto trait is not looked into any more, so there is none for those with parts.
            let is_bare = matches!(
                of.self_ty().kind(),
                TyKind::Placeholder(_) | TyKind::Param(_) | TyKind::Alias(..)
            );
            if is_bare || !def.is_auto {
                let why = self.symbol("the supertraits of a trait of another package");
                found.push(self.hidden_impl(number, why, true));
            }
            if let Some(why) = self.unread_for(def, of) {
                found.push(self.hidden_impl(number, why, false));
            }
        }
        found
    }

    /// `impl<T> Shape for T`, only for those with a trait of another package if it `is_loose`.
    fn hidden_impl(&self, of: u32, why: Symbol, is_loose: bool) -> Def {
        if let Some(known) = self.hidden.borrow().get(&(of, why)) {
            return Def::Impl(*known);
        }
        let params = self.trait_at(of).params;
        let mut asks = Vec::new();
        if is_loose {
            let loose = ty::TraitRef::new(Cx, Def::Trait(self.loose.get()), [params.0[0]]);
            asks.push(loose.upcast(Cx));
        }
        asks.push(ty::ClauseKind::UnstableFeature(why).upcast(Cx));
        let new = self.add_impl_of(ImplOf {
            params,
            header: ty::TraitRef::new_from_args(Cx, Def::Trait(of), params),
            is_negative: false,
            asks: list(&asks),
            assoc: Vec::new(),
            is_hidden: true,
        });
        let Def::Impl(number) = new else {
            unreachable!("the ID of an impl");
        };
        self.hidden.borrow_mut().insert((of, why), number);
        new
    }

    /// Why there can be an impl for `of` that is not known: a short form of `Impls::places_unread`.
    fn unread_for(&self, def: &TraitOf, of: ty::TraitRef<Cx>) -> Option<Symbol> {
        let named = |kind: &str, path: Symbol| Some(self.symbol(&format!("{kind} {}", path.0)));
        if let TraitKey::Outside { .. } = def.key {
            return named("the impls of the trait", def.path);
        }
        if matches!(def.lang, Some(Lang::Sized | Lang::MetaSized)) {
            // A type of another package may have no size.
            return match of.self_ty().kind() {
                TyKind::Adt(of, _) if matches!(of.0.name, TypeName::Outside(_)) => {
                    named("the type", of.0.path)
                }
                _ => None,
            };
        }
        // The solver itself knows these.
        let is_function = matches!(
            def.lang,
            Some(Lang::Fn | Lang::FnMut | Lang::FnOnce | Lang::FnPtrTrait | Lang::Tuple)
        );
        let is_own = matches!(def.key, TraitKey::Own(_));
        if let (true, Some(Some(why))) = (is_own, self.unread.get()) {
            return Some(*why);
        }
        if is_function {
            return None;
        }
        let types = of.args.iter().filter_map(|arg| arg.as_type());
        if is_own {
            // It can be another name of a type that has an impl.
            let mut types = types.map(without_wrappers);
            return types.find_map(|ty| match ty.kind() {
                TyKind::Adt(of, _) if matches!(of.0.name, TypeName::Outside(_)) => {
                    named("another name of the type", of.0.path)
                }
                _ => None,
            });
        }
        let mut std_only = true;
        for ty in types.map(without_wrappers) {
            let TyKind::Adt(of, _) = ty.kind() else {
                std_only &= !matches!(ty.kind(), TyKind::Alias(..) | TyKind::Placeholder(_));
                continue;
            };
            match (&of.0.name, self.unread.get()) {
                (TypeName::Outside(_), _) => return named("the impls for the type", of.0.path),
                (TypeName::Known(TypeKey::Own(_)), Some(Some(why))) => return Some(*why),
                (TypeName::Known(TypeKey::Own(_)), _) => std_only = false,
                (TypeName::Known(TypeKey::Std(_)), _) if of.0.is_partial => {
                    return named("the impls for the type", of.0.path);
                }
                _ => {}
            }
        }
        (def.is_partial && std_only)
            .then(|| named("the impls of the trait", def.path))
            .flatten()
    }
}

fn without_wrappers(ty: Ty) -> Ty {
    match ty.kind() {
        TyKind::Ref(_, inner, _) => without_wrappers(inner),
        TyKind::Adt(of, args) if matches!(of.0.path.0, "boxed::Box" | "pin::Pin") => {
            match args.0.first() {
                Some(GenericArg::Type(inner)) => without_wrappers(*inner),
                _ => ty,
            }
        }
        _ => ty,
    }
}

fn new_assoc(name: &str) -> &'static Assoc {
    Box::leak(Box::new(Assoc {
        name: name.to_string(),
        bounds: OnceCell::new(),
        default: OnceCell::new(),
    }))
}

/// The item whose parameters a type names.
pub struct Place<'p> {
    program: &'p Program,
    params: Vec<ParamKey>,
    /// What [`ParamKey::Object`] stands for.
    object: Option<Ty>,
}

impl Place<'_> {
    fn number(&self, key: &ParamKey) -> Option<u32> {
        let found = self.params.iter().position(|own| own == key);
        found.map(|at| at as u32)
    }

    fn change(is_mut: bool) -> Mutability {
        match is_mut {
            true => Mutability::Mut,
            false => Mutability::Not,
        }
    }

    pub fn ty(&self, ty: &ploke::Ty) -> Ty {
        let program = self.program;
        let kind = match ty {
            ploke::Ty::Item(key, args) => {
                let name = TypeName::Known(*key);
                let known = program.type_names.borrow().get(&name).copied();
                let Some(number) = known else {
                    program.lose("a type without a number");
                    return program.open_type(program.symbol("a type without a number"), 0);
                };
                TyKind::Adt(Adt(program.type_at(number)), self.args(args))
            }
            ploke::Ty::Outside { path, args } => {
                let name = TypeName::Outside(path.clone());
                let known = program.type_names.borrow().get(&name).copied();
                let of = match known {
                    Some(known) => program.type_at(known),
                    None => {
                        let path = path.join("::");
                        let of = program.add_type(name, &path, &numbered(args, 0), |_| {});
                        // What is in it decides about auto traits.
                        let why = program.symbol(&format!("the fields of the type {path}"));
                        let _ = of.fields.set(list(&[program.open_type(why, 0)]));
                        of
                    }
                };
                TyKind::Adt(Adt(of), self.args(args))
            }
            ploke::Ty::Param(ParamKey::Object) if self.object.is_some() => {
                return self.object.expect("just seen");
            }
            ploke::Ty::Param(key) => match self.number(key) {
                Some(at) => TyKind::Param(Param(at)),
                None => {
                    program.lose("a parameter of another item");
                    return program.open_type(program.symbol("a parameter of another item"), 0);
                }
            },
            ploke::Ty::Var(_) => unreachable!("no unknowns in what is declared"),
            ploke::Ty::Builtin(name) => return self.builtin(name),
            ploke::Ty::Reference(is_mut, inner) => {
                TyKind::Ref(static_region(), self.ty(inner), Self::change(*is_mut))
            }
            ploke::Ty::Pointer(is_mut, inner) => {
                TyKind::RawPtr(self.ty(inner), Self::change(*is_mut))
            }
            ploke::Ty::Slice(inner) => TyKind::Slice(self.ty(inner)),
            ploke::Ty::Array(inner, len) => TyKind::Array(self.ty(inner), self.value(len)),
            ploke::Ty::Tuple(parts) => {
                let parts: Vec<_> = parts.iter().map(|part| self.ty(part)).collect();
                TyKind::Tuple(list(&parts))
            }
            ploke::Ty::Function {
                parameters,
                output,
                is_unsafe,
                is_variadic,
                abi,
            } => {
                let parts = parameters.iter().chain([&**output]);
                let parts: Vec<_> = parts.map(|part| self.ty(part)).collect();
                let abi = abi.as_deref().map(|abi| abi.trim_matches('"'));
                let abi = rustc_abi::ExternAbi::from_str(abi.unwrap_or("Rust"));
                let kind = ty::FnSigKind::dummy()
                    .set_safety(IsSafe(!is_unsafe))
                    .set_c_variadic(*is_variadic)
                    .set_abi(abi.unwrap_or(rustc_abi::ExternAbi::Rust));
                let sig = ty::FnSig {
                    inputs_and_output: list(&parts),
                    fn_sig_kind: kind,
                };
                return Ty::new_fn_ptr(Cx, Binder::dummy(sig));
            }
            ploke::Ty::Never => TyKind::Never,
            ploke::Ty::Object(goals) => match self.bounds_of_object(goals) {
                Some(bounds) => TyKind::Dynamic(bounds, static_region()),
                None => {
                    program.lose(&format!("a `dyn` with other bounds: {goals:?}"));
                    return program.open_type(program.symbol("a `dyn` with other bounds"), 0);
                }
            },
            ploke::Ty::Opaque(id, goals) => return self.opaque(*id, goals),
            ploke::Ty::Assoc(of) => {
                let header = self.trait_ref(&of.subject, &of.of_trait);
                let Def::Trait(number) = header.def_id else {
                    unreachable!("the ID of a trait");
                };
                let def = Def::Assoc(number, program.assoc_at(number, &of.name));
                return Ty::new_projection_from_args(Cx, IsRigid::No, def, header.args);
            }
            ploke::Ty::Open(id) => {
                let (why, number) = match id {
                    Some(OpenId::Written(id)) => (format!("the type {id}"), 0),
                    Some(OpenId::Code(at)) => ("a type in the code".to_string(), *at),
                    None => ("a type that is not known".to_string(), 0),
                };
                return program.open_type(program.symbol(&why), number);
            }
        };
        Ty::new(kind)
    }

    fn builtin(&self, name: &str) -> Ty {
        use ty::{FloatTy::*, IntTy::*, UintTy::*};
        Ty::new(match name {
            "bool" => TyKind::Bool,
            "char" => TyKind::Char,
            "str" => TyKind::Str,
            "i8" => TyKind::Int(I8),
            "i16" => TyKind::Int(I16),
            "i32" => TyKind::Int(I32),
            "i64" => TyKind::Int(I64),
            "i128" => TyKind::Int(I128),
            "isize" => TyKind::Int(Isize),
            "u8" => TyKind::Uint(U8),
            "u16" => TyKind::Uint(U16),
            "u32" => TyKind::Uint(U32),
            "u64" => TyKind::Uint(U64),
            "u128" => TyKind::Uint(U128),
            "usize" => TyKind::Uint(Usize),
            "f16" => TyKind::Float(F16),
            "f32" => TyKind::Float(F32),
            "f64" => TyKind::Float(F64),
            "f128" => TyKind::Float(F128),
            other => {
                self.program.lose(&format!("the built-in type `{other}`"));
                return self.program.open_type(self.program.symbol(other), 0);
            }
        })
    }

    fn value(&self, value: &ploke::Const) -> Const<Cx> {
        let text = match value {
            ploke::Const::Param(key) => match self.number(key) {
                Some(at) => return Const::new(Cx, ty::ConstKind::Param(Param(at))),
                None => "_",
            },
            ploke::Const::Var(_) => unreachable!("no unknowns in what is declared"),
            ploke::Const::Written(text) => text,
        };
        match literal(text) {
            Some(text) => {
                let leaf = Leaf(self.program.symbol(&text));
                Const::new_value(Cx, leaf, Ty::new_usize(Cx))
            }
            // Whether two of them are the same is not known, also of two that are written alike.
            None => {
                let number = self.program.expressions.get();
                self.program.expressions.set(number + 1);
                let def_id = Def::Expression(number);
                let kind = ty::AliasConstKind::Anon { def_id };
                let alias = ty::AliasConst::new(Cx, kind, List::default());
                Const::new_alias(Cx, IsRigid::No, alias)
            }
        }
    }

    pub fn args(&self, args: &[Arg]) -> List<GenericArg> {
        let args = args.iter().map(|arg| self.arg(arg));
        list(&args.collect::<Vec<_>>())
    }

    fn arg(&self, arg: &Arg) -> GenericArg {
        match arg {
            Arg::Type(ty) => self.ty(ty).into(),
            Arg::Const(value) => self.value(value).into(),
        }
    }

    pub fn trait_ref(&self, subject: &ploke::Ty, of: &ploke::TraitRef) -> ty::TraitRef<Cx> {
        let number = self.program.trait_number(of);
        let args = of.args.iter().map(|arg| self.arg(arg));
        let args = std::iter::once(self.ty(subject).into()).chain(args);
        let args = list(&args.collect::<Vec<_>>());
        if args.len() != self.program.trait_at(number).params.len() {
            self.program
                .lose("a trait with another number of arguments");
        }
        ty::TraitRef::new_from_args(Cx, Def::Trait(number), args)
    }

    /// `None` if the bound says nothing.
    pub fn clause(&self, goal: &Goal) -> Option<Clause<Cx>> {
        Some(match goal {
            Goal::Has(subject, of) => {
                let header = self.trait_ref(subject, of);
                if EMPTY.contains(&self.program.trait_of(header.def_id).path.0) {
                    return None;
                }
                header.upcast(Cx)
            }
            Goal::Equal(of, value) => {
                let whole = self.ty(&ploke::Ty::Assoc(Box::new(of.clone())));
                let TyKind::Alias(_, alias) = whole.kind() else {
                    unreachable!("an associated type");
                };
                let clause = ty::ProjectionClause {
                    projection_term: alias.into(),
                    term: self.ty(value).into(),
                };
                clause.upcast(Cx)
            }
            Goal::Unknown(doubt) => {
                let why = self.program.symbol(&format!("a bound: {doubt:?}"));
                ty::ClauseKind::UnstableFeature(why).upcast(Cx)
            }
        })
    }

    pub fn clauses(&self, goals: &[Goal]) -> List<Clause<Cx>> {
        let clauses = goals.iter().filter_map(|goal| self.clause(goal));
        list(&clauses.collect::<Vec<_>>())
    }

    /// The bounds of a `dyn`, which are about [`ParamKey::Object`].
    fn bounds_of_object(&self, goals: &[Goal]) -> Option<List<Existential>> {
        let is_object = |ty: &ploke::Ty| *ty == ploke::Ty::Param(ParamKey::Object);
        // The `Self` in them is left out again.
        let place = Place {
            program: self.program,
            params: self.params.clone(),
            object: Some(Ty::new_unit(Cx)),
        };
        let (mut first, mut values, mut autos) = (Vec::new(), Vec::new(), Vec::new());
        for goal in goals {
            match goal {
                Goal::Has(subject, of) if is_object(subject) => {
                    let header = place.trait_ref(subject, of);
                    let def = self.program.trait_of(header.def_id);
                    if def.is_auto {
                        autos.push(header.def_id);
                    } else if !EMPTY.contains(&def.path.0) && def.lang != Some(Lang::MetaSized) {
                        let args = list(&header.args.0[1..]);
                        let of = ty::ExistentialTraitRef::new_from_args(Cx, header.def_id, args);
                        first.push(ty::ExistentialPredicate::Trait(of));
                    }
                }
                Goal::Equal(of, value) if is_object(&of.subject) => {
                    let header = place.trait_ref(&of.subject, &of.of_trait);
                    let Def::Trait(number) = header.def_id else {
                        unreachable!("the ID of a trait");
                    };
                    let def = Def::Assoc(number, self.program.assoc_at(number, &of.name));
                    let args = list(&header.args.0[1..]);
                    let term = place.ty(value).into();
                    let of = ty::ExistentialProjection::new_from_args(Cx, def, args, term);
                    values.push(ty::ExistentialPredicate::Projection(of));
                }
                _ => return None,
            }
        }
        if first.len() > 1 {
            return None;
        }
        // `trait Sleep: Future<Output = ()>` fixes the value for `dyn Sleep` too.
        if let Some(ty::ExistentialPredicate::Trait(of)) = first.first() {
            let own: ty::TraitRef<Cx> = of.with_self_ty(Cx, Ty::new_unit(Cx));
            for clause in elaborate::elaborate(Cx, [own.upcast(Cx)]) {
                let clause: Clause<Cx> = clause;
                let Some(fixed) = clause.as_projection_clause() else {
                    continue;
                };
                let of = ty::ExistentialProjection::erase_self_ty(Cx, fixed.skip_binder());
                let is_there = values.iter().any(|own| match own {
                    ty::ExistentialPredicate::Projection(own) => {
                        (own.def_id, own.args) == (of.def_id, of.args)
                    }
                    _ => false,
                });
                if !is_there {
                    values.push(ty::ExistentialPredicate::Projection(of));
                }
            }
        }
        let key = |def: &Def| match def {
            Def::Trait(number) => *number,
            _ => u32::MAX,
        };
        autos.sort_by_key(key);
        autos.dedup();
        let autos = autos.into_iter().map(ty::ExistentialPredicate::AutoTrait);
        let all = first.into_iter().chain(values).chain(autos);
        Some(list(&all.map(Binder::dummy).collect::<Vec<_>>()))
    }

    /// `impl Shape`. Its own parameters are those of the item that its bounds name.
    fn opaque(&self, id: OpaqueId, goals: &[Goal]) -> Ty {
        let program = self.program;
        let key = (id, goals.to_vec());
        // In its own bounds it stands without them.
        let known = match goals {
            [] => program.opaque_ids.borrow().get(&id).copied(),
            _ => program.opaque_keys.borrow().get(&key).copied(),
        };
        let number = known.unwrap_or_else(|| {
            let mut found: Vec<Arg> = Vec::new();
            for goal in goals {
                for arg in goal.params() {
                    if !found.contains(&arg) {
                        found.push(arg);
                    }
                }
            }
            let number = program.opaques.borrow().len() as u32;
            let new = add(&program.opaques, |_| OpaqueOf {
                params: list(&numbered(&found, 0)),
                keys: keys(&found),
                bounds: OnceCell::new(),
            });
            program.opaque_keys.borrow_mut().insert(key, number);
            program.opaque_ids.borrow_mut().insert(id, number);
            let bounds = program.within(&new.keys).clauses(goals);
            let _ = new.bounds.set(bounds);
            number
        });
        let of = program.opaque_at(number);
        let args =
            of.keys
                .iter()
                .zip(of.params.0)
                .map(|(key, param)| match (param, self.number(key)) {
                    (_, None) => self.ty(&ploke::Ty::Param(key.clone())).into(),
                    (GenericArg::Const(_), Some(at)) => {
                        Const::new(Cx, ty::ConstKind::Param(Param(at))).into()
                    }
                    (_, Some(at)) => GenericArg::from(Ty::new(TyKind::Param(Param(at)))),
                });
        let args = list(&args.collect::<Vec<_>>());
        let def_id = Def::Opaque(number);
        let alias = ty::AliasTy::new_from_args(Cx, ty::AliasTyKind::Opaque { def_id }, args);
        Ty::new_alias(Cx, IsRigid::No, alias)
    }

    /// The bounds around a question with all that they imply.
    pub fn env(&self, goals: &[Goal]) -> Env {
        let clauses = self.clauses(goals);
        let all: Vec<_> = elaborate::elaborate(Cx, clauses.iter()).collect();
        Env(Clauses::new(&all))
    }
}

/// A number, `bool` or `char` as it is written, without the name of its type.
fn literal(text: &str) -> Option<String> {
    let bare = text.trim_matches(|c: char| c == '{' || c == '}' || c.is_whitespace());
    if matches!(bare, "true" | "false") || (bare.starts_with('\'') && bare.ends_with('\'')) {
        return Some(bare.to_string());
    }
    let (digits, base) = match bare.get(..2) {
        Some("0x") => (&bare[2..], 16),
        Some("0b") => (&bare[2..], 2),
        Some("0o") => (&bare[2..], 8),
        _ => (bare, 10),
    };
    if !digits.starts_with(|c: char| c.is_digit(base)) {
        return None;
    }
    let digits = match base {
        16 => digits,
        _ => &digits[..digits.find(['u', 'i']).unwrap_or(digits.len())],
    };
    let digits = digits.replace('_', "");
    let value = u128::from_str_radix(&digits, base).ok()?;
    Some(value.to_string())
}

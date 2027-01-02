//! Types as small keys: `design-inference.md`, section 4. A table has each type once, with the keys of the types in it.

use std::hash::Hash;
use std::sync::Arc;

use fxhash::FxHashMap;

use super::ty::{Arg, CodeId, CodeTy, Const, OpenId, Parts, Ty, TypeKey};

/// A type, by its place in a [`Table`]. In one table two types are the same only if their keys are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TyAt(u32);

/// What stands in a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Type(TyAt),
    Const(ConstAt),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstAt(u32);

/// A type without what stands in it. That is given for each kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The arguments.
    Item(TypeKey),
    Builtin(&'static str),
    Reference(bool),
    Pointer(bool),
    Slice,
    /// The type, then the length.
    Array,
    Tuple,
    Never,
    /// The arguments, what it returns, then what it takes: [`CodeTy`].
    Code(CodeId),
    /// What the body does not know, by its number there.
    Unknown(u32),
    /// Every other type. [`Table::rest`] is the type with unknowns in place of its parts.
    Other(RestAt),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RestAt(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Form {
    kind: Kind,
    /// In `lists`.
    parts: u32,
}

/// The types of a table, to read them.
#[derive(Debug, Clone, Default)]
pub struct Types {
    forms: Vec<Form>,
    lists: Vec<Arc<[Part]>>,
    consts: Vec<Const>,
    rests: Vec<Arc<Ty>>,
}

/// Has each type once. New ones can be added.
#[derive(Debug, Default)]
pub struct Table {
    types: Types,
    forms: Numbers<Form>,
    lists: Numbers<Arc<[Part]>>,
    consts: Numbers<Const>,
    rests: Numbers<Arc<Ty>>,
}

type Numbers<T> = FxHashMap<T, u32>;

fn number<T: Clone + Eq + Hash>(all: &mut Vec<T>, numbers: &mut Numbers<T>, value: T) -> u32 {
    *numbers.entry(value).or_insert_with_key(|value| {
        all.push(value.clone());
        all.len() as u32 - 1
    })
}

impl std::ops::Deref for Table {
    type Target = Types;

    fn deref(&self) -> &Types {
        &self.types
    }
}

impl Ty {
    /// Its parts, and itself with the number of each part in place of it.
    fn taken_apart(&self) -> (Ty, Vec<Arg>) {
        let parts = std::cell::RefCell::new(Vec::new());
        let add = |arg: Arg| {
            let mut parts = parts.borrow_mut();
            parts.push(arg);
            parts.len() as u32 - 1
        };
        let rest = self.rebuild(&Parts {
            ty: &|ty| Ty::Var(add(Arg::Type(ty.clone()))),
            value: &|value| Const::Var(add(Arg::Const(value.clone()))),
            is_same: true,
        });
        (rest, parts.into_inner())
    }
}

impl Types {
    pub fn kind(&self, ty: TyAt) -> Kind {
        self.forms[ty.0 as usize].kind
    }

    pub fn parts(&self, ty: TyAt) -> &Arc<[Part]> {
        &self.lists[self.forms[ty.0 as usize].parts as usize]
    }

    /// The types that stand directly in `ty`.
    pub fn types(&self, ty: TyAt) -> impl DoubleEndedIterator<Item = TyAt> {
        self.parts(ty).iter().filter_map(|part| match part {
            Part::Type(ty) => Some(*ty),
            Part::Const(_) => None,
        })
    }

    pub fn rest(&self, at: RestAt) -> &Ty {
        &self.rests[at.0 as usize]
    }

    pub fn length(&self, at: ConstAt) -> &Const {
        &self.consts[at.0 as usize]
    }

    /// The type itself, with [`OpenId::Code`] for what is unknown.
    pub fn tree(&self, ty: TyAt) -> Ty {
        self.tree_with(ty, &|_| None)
    }

    /// The same with what `known` gives for the unknowns of the body, types and constants.
    pub fn tree_with(&self, ty: TyAt, known: &dyn Fn(u32) -> Option<Arg>) -> Ty {
        let types = || self.types(ty).map(|ty| self.tree_with(ty, known));
        let inner = || Box::new(types().next().expect("this kind has a part"));
        match self.kind(ty) {
            Kind::Item(key) => {
                let args = self.parts(ty).iter();
                Ty::Item(key, args.map(|part| self.arg(*part, known)).collect())
            }
            Kind::Builtin(name) => Ty::Builtin(name),
            Kind::Reference(is_mut) => Ty::Reference(is_mut, inner()),
            Kind::Pointer(is_mut) => Ty::Pointer(is_mut, inner()),
            Kind::Slice => Ty::Slice(inner()),
            Kind::Array => match self.arg(self.parts(ty)[1], known) {
                Arg::Const(length) => Ty::Array(inner(), length),
                Arg::Type(_) | Arg::Open(_) => {
                    unreachable!("the length stands behind the type")
                }
            },
            Kind::Tuple => Ty::Tuple(types().collect()),
            Kind::Never => Ty::Never,
            Kind::Code(id) => {
                let (args, types) = self.parts(ty).split_at(id.first_type());
                let mut types = types.iter().map(|part| match self.arg(*part, known) {
                    Arg::Type(ty) => ty,
                    Arg::Const(_) | Arg::Open(_) => unreachable!("only an argument is a value"),
                });
                Ty::Code(Box::new(CodeTy {
                    id,
                    args: args.iter().map(|part| self.arg(*part, known)).collect(),
                    output: types.next().expect("it gives something"),
                    inputs: types.collect(),
                }))
            }
            Kind::Unknown(number) => match known(number) {
                Some(Arg::Type(ty)) => ty,
                _ => Ty::Open(Some(OpenId::Code(number))),
            },
            Kind::Other(rest) => {
                let parts = self.parts(ty);
                let part = |at: u32| self.arg(parts[at as usize], known);
                self.rest(rest).rebuild(&Parts {
                    ty: &|own| match own {
                        Ty::Var(at) => match part(*at) {
                            Arg::Type(ty) => ty,
                            Arg::Const(_) | Arg::Open(_) => {
                                unreachable!("a type was taken out there")
                            }
                        },
                        own => unreachable!("a part that was not taken out: {own:?}"),
                    },
                    value: &|own| match own {
                        Const::Var(at) => match part(*at) {
                            Arg::Const(value) => value,
                            Arg::Type(_) | Arg::Open(_) => {
                                unreachable!("a value was taken out there")
                            }
                        },
                        own => unreachable!("a part that was not taken out: {own:?}"),
                    },
                    is_same: true,
                })
            }
        }
    }

    fn arg(&self, part: Part, known: &dyn Fn(u32) -> Option<Arg>) -> Arg {
        match part {
            Part::Type(ty) => Arg::Type(self.tree_with(ty, known)),
            Part::Const(at) => {
                let value = self.length(at);
                match value.number_in_code().and_then(known) {
                    Some(Arg::Const(value)) => Arg::Const(value),
                    _ => Arg::Const(value.clone()),
                }
            }
        }
    }

    /// Says for each hole in the type which one it is: the number of the unknown, or `None` for a constant that is not known.
    pub fn each_unknown(&self, ty: TyAt, say: &mut dyn FnMut(Option<u32>)) {
        if let Kind::Unknown(number) = self.kind(ty) {
            return say(Some(number));
        }
        for part in self.parts(ty).iter() {
            if let Part::Const(value) = part {
                match self.length(*value) {
                    Const::Open(Some(OpenId::Code(number))) => say(Some(*number)),
                    Const::Open(_) => say(None),
                    Const::Param(_) | Const::Var(_) | Const::Value(_) | Const::Item(_) => {}
                }
            }
        }
        self.types(ty).for_each(|ty| self.each_unknown(ty, say));
    }

    pub fn has_unknown(&self, ty: TyAt) -> bool {
        let mut found = false;
        self.each_unknown(ty, &mut |_| found = true);
        found
    }
}

impl Table {
    pub fn make(&mut self, kind: Kind, parts: &[Part]) -> TyAt {
        let parts = match self.lists.get(parts) {
            Some(known) => *known,
            None => number(&mut self.types.lists, &mut self.lists, parts.into()),
        };
        let form = Form { kind, parts };
        TyAt(number(&mut self.types.forms, &mut self.forms, form))
    }

    /// `ty` with other parts, where more is known. `dyn Fn(T)` with `&'a u8` for `T` has a lifetime of somebody else.
    pub fn with_parts(&mut self, ty: TyAt, new: &[Part]) -> TyAt {
        let Kind::Other(_) = self.kind(ty) else {
            return self.make(self.kind(ty), new);
        };
        let at = std::cell::Cell::new(0);
        let next = || self.arg(new[at.replace(at.get() + 1)], &|_| None);
        let whole = self.tree(ty).rebuild(&Parts {
            ty: &|_| match next() {
                Arg::Type(ty) => ty,
                Arg::Const(_) | Arg::Open(_) => unreachable!("the parts are in the same order"),
            },
            value: &|_| match next() {
                Arg::Const(value) => value,
                Arg::Type(_) | Arg::Open(_) => unreachable!("the parts are in the same order"),
            },
            is_same: false,
        });
        let (rest, _) = whole.taken_apart();
        let rest = RestAt(self.add_rest(rest.into()));
        self.make(Kind::Other(rest), new)
    }

    pub fn add_const(&mut self, value: &Const) -> ConstAt {
        ConstAt(match self.consts.get(value) {
            Some(known) => *known,
            None => number(&mut self.types.consts, &mut self.consts, value.clone()),
        })
    }

    pub fn builtin(&mut self, name: &'static str) -> TyAt {
        self.make(Kind::Builtin(name), &[])
    }

    pub fn never(&mut self) -> TyAt {
        self.make(Kind::Never, &[])
    }

    pub fn unknown(&mut self, number: u32) -> TyAt {
        self.make(Kind::Unknown(number), &[])
    }

    pub fn reference(&mut self, is_mut: bool, of: TyAt) -> TyAt {
        self.make(Kind::Reference(is_mut), &[Part::Type(of)])
    }

    pub fn tuple(&mut self, types: impl IntoIterator<Item = TyAt>) -> TyAt {
        let parts: Vec<_> = types.into_iter().map(Part::Type).collect();
        self.make(Kind::Tuple, &parts)
    }

    pub fn unit(&mut self) -> TyAt {
        self.make(Kind::Tuple, &[])
    }

    /// `ty` as a key. `open` says what stands where it is open.
    pub fn add(
        &mut self,
        ty: &Ty,
        open: &mut dyn FnMut(&mut Self, Option<OpenId>) -> TyAt,
    ) -> TyAt {
        let kind = match ty {
            Ty::Open(id) => return open(self, *id),
            Ty::Item(key, _) => Kind::Item(*key),
            Ty::Builtin(name) => Kind::Builtin(name),
            Ty::Reference(is_mut, _) => Kind::Reference(*is_mut),
            Ty::Pointer(is_mut, _) => Kind::Pointer(*is_mut),
            Ty::Slice(_) => Kind::Slice,
            Ty::Array(..) => Kind::Array,
            Ty::Tuple(_) => Kind::Tuple,
            Ty::Never => Kind::Never,
            Ty::Code(own) => Kind::Code(own.id),
            Ty::Param(_)
            | Ty::Var(_)
            | Ty::Outside { .. }
            | Ty::Function { .. }
            | Ty::Object(_)
            | Ty::Opaque(..)
            | Ty::Assoc(_) => {
                let (rest, args) = ty.taken_apart();
                let parts: Vec<_> = args.iter().map(|arg| self.add_arg(arg, open)).collect();
                let rest = RestAt(self.add_rest(rest.into()));
                return self.make(Kind::Other(rest), &parts);
            }
        };
        let parts: Vec<_> = match ty {
            Ty::Item(_, args) => args.iter().map(|arg| self.add_arg(arg, open)).collect(),
            Ty::Reference(_, of) | Ty::Pointer(_, of) | Ty::Slice(of) => {
                vec![Part::Type(self.add(of, open))]
            }
            Ty::Array(of, length) => {
                vec![
                    Part::Type(self.add(of, open)),
                    Part::Const(self.add_const(length)),
                ]
            }
            Ty::Tuple(types) => {
                let types = types.iter().map(|ty| Part::Type(self.add(ty, open)));
                types.collect()
            }
            Ty::Code(own) => {
                let args = own.args.iter().map(|arg| self.add_arg(arg, open));
                let mut parts: Vec<_> = args.collect();
                let types = std::iter::once(&own.output).chain(&own.inputs);
                parts.extend(types.map(|ty| Part::Type(self.add(ty, open))));
                parts
            }
            _ => Vec::new(),
        };
        self.make(kind, &parts)
    }

    fn add_arg(
        &mut self,
        arg: &Arg,
        open: &mut dyn FnMut(&mut Self, Option<OpenId>) -> TyAt,
    ) -> Part {
        match arg {
            Arg::Type(ty) => Part::Type(self.add(ty, open)),
            Arg::Const(value) => Part::Const(self.add_const(value)),
            Arg::Open(id) => Part::Type(open(self, *id)),
        }
    }

    /// The key that `ty` of the table `from` has here. `known` are those that were asked before.
    pub fn take(&mut self, from: &Types, ty: TyAt, known: &mut FxHashMap<TyAt, TyAt>) -> TyAt {
        if let Some(own) = known.get(&ty) {
            return *own;
        }
        let parts = from.parts(ty).iter().map(|part| match part {
            Part::Type(ty) => Part::Type(self.take(from, *ty, known)),
            Part::Const(value) => Part::Const(self.add_const(from.length(*value))),
        });
        let parts: Vec<_> = parts.collect();
        let kind = match from.kind(ty) {
            Kind::Other(rest) => {
                Kind::Other(RestAt(self.add_rest(from.rests[rest.0 as usize].clone())))
            }
            kind => kind,
        };
        let own = self.make(kind, &parts);
        known.insert(ty, own);
        own
    }

    fn add_rest(&mut self, rest: Arc<Ty>) -> u32 {
        number(&mut self.types.rests, &mut self.rests, rest)
    }

    /// The types alone. No more can be added.
    pub fn closed(self) -> Types {
        self.types
    }
}

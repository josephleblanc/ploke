//! Types and traits with their names looked up, and what can be asked about them.

use std::cell::Cell;

use super::{
    args::{ConstPlace, ConstValue},
    in_code::Within,
    known::StdItem,
    lives::Lives,
    lower::IfThere,
};
use crate::parser::{
    code::{ExprId, PatId, TypeRefId},
    nodes::{
        AnyNodeId, AnyTypeId, ConstNodeId, GenericParamNodeId, MacroCallNodeId, OrdinaryTypeDefId,
        TraitNodeId,
    },
};

/// A package of which ploke has a record. The number holds for one run only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PackageId(pub(super) u16);

impl PackageId {
    pub(super) const STD: Self = Self(0);
}

/// Something in the record of a package: a type, a trait, an impl, a parameter and so on, by its place among these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StdId {
    pub(super) package: PackageId,
    number: u32,
}

impl StdId {
    pub(super) fn new(package: PackageId, at: usize) -> Self {
        let number = u32::try_from(at).expect("a record is small");
        Self { package, number }
    }

    pub(super) fn std(at: usize) -> Self {
        Self::new(PackageId::STD, at)
    }

    pub(super) fn at(self) -> usize {
        self.number as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKey {
    Own(OrdinaryTypeDefId),
    Std(StdId),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TraitKey {
    Own(TraitNodeId),
    Std(StdId),
    /// A trait of another package. As for [`Ty::Outside`], another path can mean the same trait. It has at least one name.
    Outside {
        path: Vec<String>,
    },
    /// Any trait: what is written here has no end that is known, or several. The record of `std` does not keep the place.
    Unnamed(Option<AnyTypeId>),
}

impl TraitKey {
    /// Whether nobody here has read what the trait declares.
    pub fn is_unread(&self) -> bool {
        matches!(self, Self::Outside { .. } | Self::Unnamed(_))
    }

    /// The question whether such a trait has a method, by its name in the place that asks.
    pub(super) fn has_method(&self) -> Option<Doubt> {
        match self {
            Self::Outside { path } => Some(Doubt::Names(path.clone())),
            Self::Unnamed(id) => Some(Doubt::Unnamed(*id)),
            Self::Own(_) | Self::Std(_) => None,
        }
    }
}

/// A parameter as the item that declares it sees it: some type that nobody knows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ParamKey {
    Own(GenericParamNodeId),
    Std(StdId),
    /// `Self` in this trait.
    SelfOf(Box<TraitKey>),
    /// The type behind `dyn Shape`, in the bounds of [`Ty::Object`].
    Object,
}

/// A type with its names looked up and its aliases replaced. Lifetimes are left out: rustc does not look at them either when
/// it chooses an impl, but for what [`Lives`] keeps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ty {
    /// A struct, enum or union, with an argument for each parameter but the lifetimes.
    Item(TypeKey, Vec<Arg>),
    Param(ParamKey),
    /// A type that is still looked for.
    Var(u32),
    Builtin(&'static str),
    /// A type of another package. Its name says little: it can be an alias, or renamed by an import.
    Outside {
        path: Vec<String>,
        args: Vec<Arg>,
    },
    Reference(bool, Box<Ty>),
    Pointer(bool, Box<Ty>),
    Slice(Box<Ty>),
    Array(Box<Ty>, Const),
    Tuple(Vec<Ty>),
    Function {
        parameters: Vec<Ty>,
        output: Box<Ty>,
        is_unsafe: bool,
        is_variadic: bool,
        abi: Option<String>,
        /// What it takes for every lifetime.
        lives: Lives,
    },
    Never,
    /// A closure, or a function that is used as a value, in the body that is read.
    Code(Box<CodeTy>),
    /// `dyn Shape + Send`. The bounds are about [`ParamKey::Object`].
    Object(Vec<Goal>),
    /// `impl Shape`, some type of which only the bounds are known. They are about the type itself.
    Opaque(OpaqueId, Vec<Goal>),
    /// `<T as Shape>::Unit`.
    Assoc(Box<AssocOf>),
    /// The source does not say what it is: a macro call, or a name without a link. Without an ID, whoever asks does not
    /// know it.
    Open(Option<OpenId>),
}

/// A type that belongs to one piece of code, and that nobody can write. Each part can be open.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodeTy {
    pub id: CodeId,
    /// Of a closure two, as in `ClosureArgs` (`rustc_type_ir/src/ty_kind/closure.rs`): how it can be called, as
    /// [`CallKind::builtin`], and a tuple of the types that it takes from the code around it. Of a function those that it is
    /// used with. Of an `async` block the second one of a closure.
    pub args: Vec<Arg>,
    pub output: Ty,
    pub inputs: Vec<Ty>,
}

impl CodeTy {
    /// As [`CallKind::builtin`]. `None` for an `unsafe fn` and an `async` block, which have none of these traits.
    pub(super) fn kind(&self) -> Option<Ty> {
        match (self.id.of, &self.args[..]) {
            (CodeOf::Closure, [Arg::Type(kind), _]) => Some(kind.clone()),
            (CodeOf::Closure, _) => unreachable!("a closure has these parts"),
            (CodeOf::Async { .. }, _) => None,
            (CodeOf::Function { is_safe, .. }, _) => {
                is_safe.then(|| Ty::Builtin(CallKind::Fn.builtin()))
            }
        }
    }

    /// What is in a value of this type: what a closure or `async` block takes from around it.
    pub(super) fn held(&self) -> Option<&Ty> {
        match (self.id.of, &self.args[..]) {
            (CodeOf::Closure, [_, Arg::Type(captures)])
            | (CodeOf::Async { .. }, [Arg::Type(captures)]) => Some(captures),
            (CodeOf::Closure | CodeOf::Async { .. }, _) => unreachable!("it has these parts"),
            (CodeOf::Function { .. }, _) => None,
        }
    }

    /// The pointer that it becomes beside another function or closure. `None` if the name of its ABI is not known.
    pub(crate) fn pointer(&self) -> Option<Ty> {
        let is_unsafe = match self.id.of {
            CodeOf::Closure => false,
            CodeOf::Async { .. } | CodeOf::Function { is_rust: false, .. } => return None,
            CodeOf::Function { is_safe, .. } => !is_safe,
        };
        Some(Ty::Function {
            parameters: self.inputs.clone(),
            output: Box::new(self.output.clone()),
            is_unsafe,
            is_variadic: false,
            abi: None,
            lives: self.id.lives,
        })
    }
}

/// Which closure or function it is. No two have the same type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeId {
    pub of: CodeOf,
    /// Its number in the body, among those of its kind.
    pub number: u32,
    /// How many [`CodeTy::args`] it has.
    pub(super) args: u32,
    /// Of a closure those of the bound that says what it takes, of a function its own.
    pub(super) lives: Lives,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeOf {
    Closure,
    /// An `async` block.
    Async {
        /// Whether it can have an `.await`. Then it keeps more than what it takes from around it.
        waits: bool,
    },
    Function {
        is_safe: bool,
        /// Whether it is known to have the ABI of Rust.
        is_rust: bool,
    },
}

fn small(number: usize) -> u32 {
    u32::try_from(number).expect("a body is small")
}

impl CodeId {
    pub fn closure(number: usize, asked: &CallAsked) -> Self {
        Self {
            of: CodeOf::Closure,
            number: small(number),
            args: 2,
            lives: asked.lives,
        }
    }

    pub fn async_block(number: usize, waits: bool) -> Self {
        Self {
            of: CodeOf::Async { waits },
            number: small(number),
            args: 1,
            lives: Lives::NONE,
        }
    }

    pub fn function(number: usize, args: usize, head: Head) -> Self {
        let Head {
            is_safe,
            is_rust,
            lives,
        } = head;
        Self {
            of: CodeOf::Function { is_safe, is_rust },
            number: small(number),
            args: small(args),
            lives,
        }
    }

    pub(crate) fn is_async(self) -> bool {
        matches!(self.of, CodeOf::Async { .. })
    }

    /// The types behind the arguments: what it gives, then what it takes.
    pub(crate) fn first_type(self) -> usize {
        self.args as usize
    }
}

/// What stands before and in a function and is no type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub is_safe: bool,
    pub is_rust: bool,
    pub(super) lives: Lives,
}

impl Head {
    /// `inputs`: what the function takes. Which lifetimes are in there is not known.
    pub fn without_lives(is_safe: bool, is_rust: bool) -> Self {
        Self {
            is_safe,
            is_rust,
            lives: Lives::UNSEEN,
        }
    }
}

/// What a place asks of a closure that is written there.
#[derive(Debug)]
pub struct CallAsked {
    pub inputs: Option<Vec<Ty>>,
    pub output: Option<Ty>,
    pub kind: Option<CallKind>,
    /// What can ask for more, and is not read.
    pub unread: Vec<Doubt>,
    pub(super) lives: Lives,
}

impl CallAsked {
    pub const NOTHING: Self = Self {
        inputs: None,
        output: None,
        kind: None,
        unread: Vec::new(),
        lives: Lives::UNSEEN,
    };
}

/// How a closure can be called, as the trait for it. Each has those behind it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallKind {
    Fn,
    FnMut,
    FnOnce,
}

impl CallKind {
    const ALL: [Self; 3] = [Self::Fn, Self::FnMut, Self::FnOnce];

    /// The type that stands for it in a [`CodeTy`], so that it can be an unknown like any other. rustc has the same ones
    /// (`Ty::from_closure_kind`).
    pub fn builtin(self) -> &'static str {
        match self {
            Self::Fn => "i8",
            Self::FnMut => "i16",
            Self::FnOnce => "i32",
        }
    }

    pub(super) fn of(ty: &Ty) -> Option<Self> {
        let is_own = |kind: &Self| matches!(ty, Ty::Builtin(name) if *name == kind.builtin());
        Self::ALL.into_iter().find(is_own)
    }

    pub(super) fn of_path(path: &str) -> Option<Self> {
        Some(match path {
            "ops::Fn" => Self::Fn,
            "ops::FnMut" => Self::FnMut,
            "ops::FnOnce" => Self::FnOnce,
            _ => return None,
        })
    }
}

/// What stands where a type is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpenId {
    /// These words in a signature.
    Written(AnyTypeId),
    /// The hole with this number in the types of one body, a type or a constant. The body has its cause.
    Code(u32),
    /// One of those in a record, which has the cause. Each place has a number of its own.
    Std(StdId),
    /// Words in the code of a body whose type is not read, such as `fn(u8)`.
    Unread,
    /// What an item says that this attribute macro gets.
    Macro(MacroCallNodeId),
    /// A constant in a signature.
    Const(ConstPlace),
    /// A constant in the code of a body, or an argument there that can be one.
    InCode(CodePlace),
}

/// A place in the code of one body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodePlace {
    Type(TypeRefId),
    Value(ExprId),
    /// How long `rest` is in this `[first, rest @ ..]`.
    Rest(PatId),
}

impl From<AnyTypeId> for OpenId {
    fn from(id: AnyTypeId) -> Self {
        Self::Written(id)
    }
}

/// The one place that makes this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OpaqueId {
    /// `impl Shape`
    Written(AnyTypeId),
    /// What an `async fn` gives before `.await`.
    Async(AnyNodeId),
    /// `impl Shape` in the standard library.
    Std(StdId),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AssocOf {
    pub subject: Ty,
    pub of_trait: TraitRef,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TraitRef {
    pub key: TraitKey,
    /// Without lifetimes, and without the type that has the trait.
    pub args: Vec<Arg>,
    /// Of the bound that this is from.
    pub(super) lives: Lives,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Arg {
    Type(Ty),
    Const(Const),
    /// Nobody here knows whether it is a type or a constant, as the item that has the parameter is not known.
    Open(Option<OpenId>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Const {
    Param(ParamKey),
    Var(u32),
    Value(ConstValue),
    /// A `const` of the package itself. Two of them can have the same value.
    Item(ConstNodeId),
    /// Nobody here knows it. As for [`Ty::Open`], it is a `_` without an ID. Any other has the place where it is written, so
    /// that `==` holds for the same one only.
    Open(Option<OpenId>),
}

/// What a bound or `where` clause asks for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Goal {
    /// `T: Shape`
    Has(Ty, TraitRef),
    /// `<T as Shape>::Unit == u8`, from `T: Shape<Unit = u8>`.
    Equal(AssocOf, Ty),
    /// Something that cannot be read.
    Unknown(Doubt),
}

/// Why something cannot be decided.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Doubt {
    /// What this type is, or which trait it names.
    Type(Option<OpenId>),
    /// Whether two constants are the same.
    Consts(Const, Const),
    /// One of two arguments is a type and the other a constant, or nobody knows what it is.
    Kinds,
    /// Whether two types of other packages are the same: `std::io::Error` can also be called `IoError` elsewhere.
    Paths(Vec<String>, Vec<String>),
    /// Which impls another package has for this trait.
    ForeignTrait(TraitKey),
    /// Which traits a type of another package has.
    ForeignType(Vec<String>),
    /// Which impls `std` has for this trait or type, as ploke knows only some.
    Partial(String),
    /// What `std` has in the Rust of this project. ploke only has the list of another release.
    OtherRelease,
    /// The same, where nothing says which Rust this project is for: it was never built.
    UnknownRelease,
    /// This macro call is not expanded, and can make an impl.
    Macro(MacroCallNodeId),
    /// This item of the package is not read, such as `mod extra ;` whose file lies outside of it. It can be anything.
    Item(String),
    /// Another package can have an impl for a reason like this one: `macro call absent! in library`.
    Unread(String),
    /// This decides it, and is about a type that is still looked for.
    If(Box<Goal>),
    /// Several impls fit, as the question leaves open what decides between them.
    Several,
    /// Whether what is behind `impl Shape` is `Send`. Only the code says that.
    Hidden(OpaqueId),
    /// The same of an `async` block: what it keeps while it waits.
    Kept,
    /// Whether this name from another package is a trait with such a method.
    Names(Vec<String>),
    /// Whether the trait that is written here has such a method. Which one it is, is not known. See [`TraitKey::Unnamed`].
    Unnamed(Option<AnyTypeId>),
    /// An impl or trait inside of code has an item of this name.
    Local(String),
    /// An impl can be there, and has no node.
    Within(Within),
    /// The question leads to longer and longer ones.
    TooDeep,
    /// What runs if a value of this type is dropped. The type does not say it: only the caller, the value or another package
    /// does.
    Dropped(Ty),
    /// What this function of `std` takes. The hand-written list does not say it.
    Signature(StdItem),
    /// The question leads to the same one about another type that is still looked for.
    Circle,
    /// Whether it holds for every lifetime, as `F: Fn(&u8)` asks. The types here have none.
    Lifetimes,
    /// Everything is known, and there is no such method or field. The code compiles, so ploke has a fault here, or was asked
    /// about the wrong type.
    NothingFits,
}

pub(super) enum Leaf<'t> {
    Param(&'t ParamKey),
    Var(u32),
    ConstVar(u32),
}

/// What to put in place of a parameter or an unknown.
pub(super) type PutIn<'f> = &'f dyn Fn(Leaf<'_>) -> Option<Arg>;

/// What stands in `to` at the place where `from` has this parameter or unknown.
pub(super) fn put_for(from: &[Arg], to: &[Arg], leaf: &Leaf<'_>) -> Option<Arg> {
    let is_same = |arg: &Arg| match (arg, leaf) {
        (Arg::Type(Ty::Param(own)) | Arg::Const(Const::Param(own)), Leaf::Param(key)) => {
            own == *key
        }
        (Arg::Type(Ty::Var(own)), Leaf::Var(var)) => own == var,
        (Arg::Const(Const::Var(own)), Leaf::ConstVar(var)) => own == var,
        _ => false,
    };
    to.get(from.iter().position(is_same)?).cloned()
}

impl Ty {
    /// The parameters that this type names itself, not those in the types in it.
    pub(super) fn add_params(&self, found: &mut Vec<Arg>) {
        let mut add = |arg: Arg| {
            if !found.contains(&arg) {
                found.push(arg);
            }
        };
        match self {
            Ty::Param(_) => add(Arg::Type(self.clone())),
            Ty::Array(_, length @ Const::Param(_)) => add(Arg::Const(length.clone())),
            Ty::Item(_, args) | Ty::Outside { args, .. } => {
                let is_param = |arg: &&Arg| {
                    matches!(arg, Arg::Type(Ty::Param(_)) | Arg::Const(Const::Param(_)))
                };
                args.iter()
                    .filter(is_param)
                    .for_each(|arg| add(arg.clone()));
            }
            _ => {}
        }
    }

    /// The constants that stand in it, and not in the types in it.
    pub(super) fn consts(&self) -> Vec<&Const> {
        fn of_args(args: &[Arg]) -> impl Iterator<Item = &Const> {
            args.iter().filter_map(|arg| match arg {
                Arg::Type(_) | Arg::Open(_) => None,
                Arg::Const(value) => Some(value),
            })
        }
        match self {
            Ty::Item(_, args) | Ty::Outside { args, .. } => of_args(args).collect(),
            Ty::Code(own) => of_args(&own.args).collect(),
            Ty::Array(_, length) => vec![length],
            Ty::Assoc(of) => of_args(&of.of_trait.args).collect(),
            Ty::Object(goals) | Ty::Opaque(_, goals) => {
                let args = goals.iter().map(|goal| match goal {
                    Goal::Has(_, of) => &of.args[..],
                    Goal::Equal(of, _) => &of.of_trait.args[..],
                    Goal::Unknown(_) => &[],
                });
                args.flat_map(of_args).collect()
            }
            Ty::Reference(..)
            | Ty::Pointer(..)
            | Ty::Slice(_)
            | Ty::Tuple(_)
            | Ty::Function { .. }
            | Ty::Param(_)
            | Ty::Var(_)
            | Ty::Builtin(_)
            | Ty::Never
            | Ty::Open(_) => Vec::new(),
        }
    }

    pub(super) fn has_lives(&self) -> bool {
        self.count_with_lives() > 0
    }

    /// How many types in it can have a lifetime.
    pub(super) fn count_with_lives(&self) -> usize {
        let mut count = 0;
        self.any(&mut |ty| {
            count += usize::from(matches!(
                ty,
                Ty::Item(..)
                    | Ty::Outside { .. }
                    | Ty::Reference(..)
                    | Ty::Object(_)
                    | Ty::Opaque(..)
            ));
            false
        });
        count
    }

    /// The number of types in it, with itself.
    pub(super) fn size(&self) -> usize {
        let mut count = 0;
        self.any(&mut |_| {
            count += 1;
            false
        });
        count
    }

    pub(super) fn has(self, of_trait: TraitRef) -> Goal {
        Goal::Has(self, of_trait)
    }

    /// What nobody has read. `Ty::Open(None)` is a `_`: the code around says what it is.
    pub const UNREAD: Ty = Ty::Open(Some(OpenId::Unread));

    /// The type with `put` in place of its parameters and unknowns. What is put in is not looked at again.
    pub(super) fn replace(&self, put: PutIn<'_>) -> Ty {
        let known = match self {
            Ty::Param(key) => put(Leaf::Param(key)),
            Ty::Var(var) => put(Leaf::Var(*var)),
            _ => None,
        };
        match (known, self) {
            (Some(Arg::Type(known)), _) => known,
            // In `dyn FnMut(&dyn Shape)`, each `dyn` means itself.
            (_, Ty::Object(_)) => {
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(ParamKey::Object) => None,
                    leaf => put(leaf),
                };
                putting(&put, |parts| self.rebuild(parts))
            }
            _ => putting(put, |parts| self.rebuild(parts)),
        }
    }

    /// The type with nothing in it that only one question knows.
    pub(super) fn without_vars(&self) -> Ty {
        if let Ty::Var(_) = self {
            return Ty::Open(None);
        }
        self.rebuild(&Parts {
            ty: &Ty::without_vars,
            value: &|value| match value {
                Const::Var(_) => Const::Open(None),
                value => value.clone(),
            },
            is_same: false,
        })
    }

    /// The type with each type directly in it changed.
    pub(super) fn each(&self, change: &dyn Fn(&Ty) -> Ty) -> Ty {
        self.rebuild(&Parts {
            ty: change,
            value: &Const::clone,
            is_same: false,
        })
    }

    pub(super) fn rebuild(&self, parts: &Parts<'_>) -> Ty {
        let boxed = |ty: &Ty| Box::new((parts.ty)(ty));
        let types = |types: &[Ty]| types.iter().map(parts.ty).collect();
        let goals = |goals: &[Goal]| goals.iter().map(|goal| goal.rebuild(parts)).collect();
        match self {
            Ty::Item(key, args) => Ty::Item(*key, parts.args(args)),
            Ty::Outside { path, args } => Ty::Outside {
                path: path.clone(),
                args: parts.args(args),
            },
            Ty::Reference(is_mutable, inner) => Ty::Reference(*is_mutable, boxed(inner)),
            Ty::Pointer(is_mutable, inner) => Ty::Pointer(*is_mutable, boxed(inner)),
            Ty::Slice(inner) => Ty::Slice(boxed(inner)),
            Ty::Array(inner, length) => Ty::Array(boxed(inner), (parts.value)(length)),
            Ty::Tuple(own) => Ty::Tuple(types(own)),
            Ty::Function {
                parameters,
                output,
                is_unsafe,
                is_variadic,
                abi,
                lives,
            } => {
                let parameters_now: Vec<Ty> = types(parameters);
                let output_now = boxed(output);
                let count = |parts: &[Ty], last: &Ty| {
                    let parts = parts.iter().chain([last]);
                    parts.map(Ty::count_with_lives).sum::<usize>()
                };
                // `fn(T)` with `&'a u8` for `T`: a lifetime of somebody else.
                let has_more = !parts.is_same
                    && count(&parameters_now, &output_now) > count(parameters, output);
                Ty::Function {
                    parameters: parameters_now,
                    output: output_now,
                    is_unsafe: *is_unsafe,
                    is_variadic: *is_variadic,
                    abi: abi.clone(),
                    lives: match has_more {
                        true => lives.with_other(),
                        false => *lives,
                    },
                }
            }
            Ty::Code(own) => Ty::Code(Box::new(CodeTy {
                id: own.id,
                args: parts.args(&own.args),
                output: (parts.ty)(&own.output),
                inputs: types(&own.inputs),
            })),
            Ty::Object(bounds) => Ty::Object(goals(bounds)),
            Ty::Opaque(id, bounds) => Ty::Opaque(*id, goals(bounds)),
            Ty::Assoc(of) => Ty::Assoc(Box::new(of.rebuild(parts))),
            Ty::Param(_) | Ty::Var(_) | Ty::Builtin(_) | Ty::Never | Ty::Open(_) => self.clone(),
        }
    }

    /// The type with what `put` gives for each part of it that it knows. What is put in is not looked at again.
    pub fn put_in(&self, put: PutPart<'_>) -> Ty {
        let known = match self {
            Ty::Open(_) | Ty::Var(_) | Ty::Assoc(_) => put(Hole::Type(self)),
            _ => None,
        };
        match known {
            Some(Arg::Type(ty)) => ty,
            _ => with_parts(put, |parts| self.rebuild(parts)),
        }
    }

    /// The type with `hole` in place of each hole without a cause. `<_ as Shape>::Unit` can be any type, so it is a hole too.
    pub fn with_holes(&self, hole: Ty) -> Ty {
        let filled = match self {
            Ty::Open(None) => return hole,
            ty => ty.each(&|part| part.with_holes(hole.clone())),
        };
        let mut inside = None;
        if let Ty::Assoc(_) = &filled {
            filled.any(&mut |part| {
                if let Ty::Open(_) = part {
                    inside.get_or_insert_with(|| part.clone());
                }
                inside.is_some()
            });
        }
        inside.unwrap_or(filled)
    }

    /// The type without these items. It is open what stands where each is named.
    pub(super) fn opened(&self, items: &[IfThere]) -> Ty {
        let is_open = |own: &IfThere| matches!(self, Ty::Item(TypeKey::Own(id), _) if *id == own.0);
        match items.iter().find(|own| is_open(own)) {
            Some((_, place)) => Ty::Open(Some((*place).into())),
            None => self.each(&|part| part.opened(items)),
        }
    }

    pub fn unit() -> Self {
        Self::Tuple(Vec::new())
    }

    /// Whether `is` holds for a type in this one, or for this one. An [`Arg::Open`] can be a type, and counts as an open one.
    pub(crate) fn any(&self, is: &mut dyn FnMut(&Ty) -> bool) -> bool {
        fn in_args(args: &[Arg], is: &mut dyn FnMut(&Ty) -> bool) -> bool {
            args.iter().any(|arg| match arg {
                Arg::Type(ty) => ty.any(is),
                Arg::Open(id) => is(&Ty::Open(*id)),
                Arg::Const(_) => false,
            })
        }
        fn in_goals(goals: &[Goal], is: &mut dyn FnMut(&Ty) -> bool) -> bool {
            goals.iter().any(|goal| match goal {
                Goal::Has(ty, of) => ty.any(is) || in_args(&of.args, is),
                Goal::Equal(of, ty) => {
                    of.subject.any(is) || in_args(&of.of_trait.args, is) || ty.any(is)
                }
                Goal::Unknown(_) => false,
            })
        }
        if is(self) {
            return true;
        }
        match self {
            Ty::Item(_, args) | Ty::Outside { args, .. } => in_args(args, is),
            Ty::Reference(_, inner)
            | Ty::Pointer(_, inner)
            | Ty::Slice(inner)
            | Ty::Array(inner, _) => inner.any(is),
            Ty::Tuple(parts) => parts.iter().any(|ty| ty.any(is)),
            Ty::Function {
                parameters, output, ..
            } => parameters.iter().any(|ty| ty.any(is)) || output.any(is),
            Ty::Code(own) => {
                let mut types = std::iter::once(&own.output).chain(&own.inputs);
                in_args(&own.args, is) || types.any(|ty| ty.any(is))
            }
            Ty::Object(bounds) | Ty::Opaque(_, bounds) => in_goals(bounds, is),
            Ty::Assoc(of) => of.subject.any(is) || in_args(&of.of_trait.args, is),
            Ty::Param(_) | Ty::Var(_) | Ty::Builtin(_) | Ty::Never | Ty::Open(_) => false,
        }
    }
}

fn putting<T>(put: PutIn<'_>, change: impl FnOnce(&Parts<'_>) -> T) -> T {
    change(&Parts {
        ty: &|ty| ty.replace(put),
        value: &|value| value.replace(put),
        is_same: false,
    })
}

fn with_parts<T>(put: PutPart<'_>, change: impl FnOnce(&Parts<'_>) -> T) -> T {
    change(&Parts {
        ty: &|ty| ty.put_in(put),
        value: &|value| match put(Hole::Const(value)) {
            Some(Arg::Const(known)) => known,
            _ => value.clone(),
        },
        is_same: false,
    })
}

/// How the parts of something are changed.
pub(super) struct Parts<'f> {
    pub(super) ty: &'f dyn Fn(&Ty) -> Ty,
    pub(super) value: &'f dyn Fn(&Const) -> Const,
    /// It is the same type after it, in another form. So no lifetime of somebody else comes in.
    pub(super) is_same: bool,
}

/// A part that whoever asks can know better.
pub enum Hole<'t> {
    /// Open, a [`Ty::Var`] or a [`Ty::Assoc`].
    Type(&'t Ty),
    Const(&'t Const),
}

pub type PutPart<'f> = &'f dyn Fn(Hole<'_>) -> Option<Arg>;

impl Parts<'_> {
    fn args(&self, args: &[Arg]) -> Vec<Arg> {
        let args = args.iter().map(|arg| match arg {
            Arg::Type(ty) => Arg::Type((self.ty)(ty)),
            Arg::Const(value) => Arg::Const((self.value)(value)),
            Arg::Open(id) => match (self.ty)(&Ty::Open(*id)) {
                Ty::Open(id) => Arg::Open(id),
                ty => Arg::Type(ty),
            },
        });
        args.collect()
    }
}

impl Const {
    /// The one that has this number in the types of one body.
    pub fn of_code(number: u32) -> Self {
        Self::Open(Some(OpenId::Code(number)))
    }

    /// See [`Self::of_code`].
    pub fn number_in_code(&self) -> Option<u32> {
        match self {
            Self::Open(Some(OpenId::Code(number))) => Some(*number),
            _ => None,
        }
    }

    /// Whether only the code of one body knows which constant it is.
    pub(super) fn is_in_code(&self) -> bool {
        matches!(self, Self::Open(Some(OpenId::Code(_) | OpenId::InCode(_))))
    }

    pub(super) fn replace(&self, put: PutIn<'_>) -> Const {
        let known = match self {
            Const::Param(key) => put(Leaf::Param(key)),
            Const::Var(var) => put(Leaf::ConstVar(*var)),
            Const::Value(_) | Const::Item(_) | Const::Open(_) => None,
        };
        match known {
            Some(Arg::Const(known)) => known,
            _ => self.clone(),
        }
    }
}

impl Arg {
    pub(super) fn replace(&self, put: PutIn<'_>) -> Arg {
        match self {
            Arg::Type(ty) => Arg::Type(ty.replace(put)),
            Arg::Const(value) => Arg::Const(value.replace(put)),
            Arg::Open(_) => self.clone(),
        }
    }
}

impl Doubt {
    pub(super) fn replace(&self, put: PutIn<'_>) -> Doubt {
        match self {
            Doubt::If(goal) => Doubt::If(Box::new(goal.replace(put))),
            Doubt::Consts(a, b) => Doubt::Consts(a.replace(put), b.replace(put)),
            _ => self.clone(),
        }
    }
}

impl TraitRef {
    pub(super) fn plain(key: TraitKey) -> Self {
        Self {
            key,
            args: Vec::new(),
            lives: Lives::NONE,
        }
    }

    pub(super) fn any(&self, is: &mut dyn FnMut(&Ty) -> bool) -> bool {
        self.args.iter().any(|arg| match arg {
            Arg::Type(ty) => ty.any(is),
            Arg::Open(id) => is(&Ty::Open(*id)),
            Arg::Const(_) => false,
        })
    }

    pub(super) fn count_with_lives(&self) -> usize {
        let types = self.args.iter().map(|arg| match arg {
            Arg::Type(ty) => ty.count_with_lives(),
            Arg::Const(_) | Arg::Open(_) => 0,
        });
        types.sum()
    }

    fn rebuild(&self, parts: &Parts<'_>) -> TraitRef {
        let args = parts.args(&self.args);
        match parts.is_same {
            true => TraitRef {
                key: self.key.clone(),
                args,
                lives: self.lives,
            },
            false => self.with_args(args),
        }
    }

    /// The same trait, where more is known of its arguments.
    pub fn with_args(&self, args: Vec<Arg>) -> TraitRef {
        let mut new = TraitRef {
            key: self.key.clone(),
            args,
            lives: self.lives,
        };
        // `Fn(&T)` with `&'a u8` for `T`: a lifetime of somebody else.
        if new.count_with_lives() > self.count_with_lives() {
            new.lives = self.lives.with_other();
        }
        new
    }

    pub(super) fn replace(&self, put: PutIn<'_>) -> TraitRef {
        putting(put, |parts| self.rebuild(parts))
    }
}

impl AssocOf {
    fn rebuild(&self, parts: &Parts<'_>) -> AssocOf {
        AssocOf {
            subject: (parts.ty)(&self.subject),
            of_trait: self.of_trait.rebuild(parts),
            name: self.name.clone(),
        }
    }
}

impl Goal {
    fn rebuild(&self, parts: &Parts<'_>) -> Goal {
        match self {
            Goal::Has(ty, of) => Goal::Has((parts.ty)(ty), of.rebuild(parts)),
            Goal::Equal(of, ty) => Goal::Equal(of.rebuild(parts), (parts.ty)(ty)),
            Goal::Unknown(doubt) => Goal::Unknown(doubt.clone()),
        }
    }

    /// As [`Ty::put_in`].
    pub fn put_in(&self, put: PutPart<'_>) -> Goal {
        with_parts(put, |parts| self.rebuild(parts))
    }

    /// A bound of [`Ty::Object`] as one of `ty`.
    pub fn of_object(&self, ty: &Ty) -> Goal {
        self.replace(&|leaf| match leaf {
            Leaf::Param(ParamKey::Object) => Some(Arg::Type(ty.clone())),
            _ => None,
        })
    }

    /// Whether it says the same for all arguments of the function or impl around it, such as `Vec<u8>: Into<Color>`.
    pub(super) fn is_global(&self) -> bool {
        let has_param = Cell::new(false);
        self.replace(&|leaf| {
            has_param.set(
                has_param.get() || matches!(leaf, Leaf::Param(key) if *key != ParamKey::Object),
            );
            None
        });
        let mut is_vague = |ty: &Ty| matches!(ty, Ty::Opaque(..) | Ty::Open(_));
        let is_vague = match self {
            Goal::Has(ty, of) => ty.any(&mut is_vague) || of.any(&mut is_vague),
            Goal::Equal(..) | Goal::Unknown(_) => true,
        };
        !has_param.get() && !is_vague
    }

    /// The goal with each type directly in it changed.
    pub(super) fn each(&self, change: &dyn Fn(&Ty) -> Ty) -> Goal {
        self.rebuild(&Parts {
            ty: change,
            value: &Const::clone,
            is_same: false,
        })
    }

    pub(super) fn replace(&self, put: PutIn<'_>) -> Goal {
        putting(put, |parts| self.rebuild(parts))
    }
}

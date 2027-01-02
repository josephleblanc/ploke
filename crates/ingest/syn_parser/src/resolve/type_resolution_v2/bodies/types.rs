//! The type of each expression in the code of an owner: `design-inference.md`.
//!
//! This goes through the code once, in the order of `rustc_hir_typeck`, and says what each expression is by its parts and by
//! what is written. What only other expressions say, such as the `T` of `Vec::new()`, is an unknown, which [`infer`] fills.
//! Each that is left has its cause ([`TypeGap`]).

mod captures;
mod handed;
mod infer;
mod later;
mod lives;
mod unwritten;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use fxhash::FxHashMap;
use ploke_core::Answer;
use ploke_mbe::BuiltValue;

use super::super::super::impls::{
    self, Arg, AssocOf, CallAsked, CallKind, Called, Candidates, CodeId, CodeOf, CodePlace,
    CodeSite, Const, ConstAt, ConstValue, Declared, Doubt, Erased, FieldLookup, Head, Impls, Kind,
    Life, MethodName, OpenId, Operation, Outcome, Part, Runs, Scheme, SchemeOf, Table, Ty, TyAt,
    TypeKey, Types, VarKind, WrittenArg,
};
use super::names::Constructor;
use super::*;
use crate::parser::code::{
    Block, BlockId, BlockKind, CallId, Closure, Code, Expanded, Expr, ExprId, Literal, LocalId,
    MacroCallId, MathOp, MethodCallId, Name, NotExpanded, OperatorId, OperatorKind, Param, Pat,
    PatId, PathId, Statement, StatementEnd, TypeRefId,
};
use captures::{Parts, Taking, Turned};
pub use handed::HandedOver;
use handed::ToStd;
use infer::{Closing, Joined, Unknowns};
pub use infer::{Rule, Rules};
use later::{Look, Place};
use lives::{Taker, Wanted};
use unwritten::{ErasedAt, ValueCallAt};
pub(super) use unwritten::{Unwritten, What};

type Found<T> = Result<T, SynParserError>;

/// Why the type of an expression, or a part of it, is not known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum TypeGap {
    /// What the name leads to is not known.
    Name(Box<BodyCause>),
    /// The name can lead to more than one thing.
    Several,
    /// The value never comes, so it is of any type that is needed there, and no other code says which.
    Never,
    /// The macro call is not expanded.
    Macro(NotExpanded),
    /// Only other expressions say it: `Vec::new()`, `None`, `let x;`.
    Later,
    /// A number without a suffix, which other expressions decide.
    Number { is_float: bool },
    /// An `async` closure.
    Closure,
    /// What a closure takes from around it, and what it does with that.
    Captures,
    /// Whether two lifetimes are the same, on which depends whether a closure takes `x` or `*x`.
    Lifetime,
    /// An `async` block.
    Async,
    /// A function as a value.
    Function,
    /// The function in `glow()`. The call leads to it, and nobody asks for its type.
    Callee,
    /// The call of a value.
    Value,
    /// The arms of an `if` or `match`, or the elements of an array, have different types.
    Join,
    /// Whether the end of the block is reached.
    End,
    /// An item in the code itself, which has no node.
    InCode,
    /// Another package has it.
    Package,
    /// The list of `std` does not say what this gives.
    Std,
    /// What is written is not read yet, such as `fn(u8)` or `impl Shape`.
    Written,
    /// What the lookup of a method or field does not know, in words.
    Doubt(String),
    /// Syntax that is not read.
    Unread,
    /// The code compiles, so ploke has a fault here.
    Missed,
    /// Two types in the code contradict each other, so ploke has a fault somewhere.
    Fault,
}

impl TypeGap {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Name(cause) => cause.label(),
            Self::Several => "several things",
            Self::Macro(_) => "type of a macro call",
            Self::Later => "type from later code",
            Self::Number { .. } => "number",
            Self::Closure => "closure",
            Self::Captures => "what a closure captures",
            Self::Lifetime => "whether two lifetimes are the same",
            Self::Async => "async block",
            Self::Function => "function as a value",
            Self::Callee => "function that is called",
            Self::Value => "call of a value",
            Self::Join => "arms of different types",
            Self::End => "end of a block",
            Self::Never => "value that never comes",
            Self::InCode => "item in the body",
            Self::Package => "type of another package",
            Self::Std => "type from std",
            Self::Written => "written type",
            Self::Doubt(_) => "doubt about a type",
            Self::Unread => "code that is not read",
            Self::Missed => "fault in types",
            Self::Fault => "types that contradict each other",
        }
    }

    /// Why nobody knows what the one that is meant gives.
    pub(super) fn of(all: &Candidates) -> Self {
        let Some(outside) = &all.outside else {
            return Self::Several;
        };
        let mut homes = outside.types.iter().chain(&outside.traits);
        match (homes.next(), homes.next()) {
            (Some(path), None) if all.methods.is_empty() => {
                // `str` and `slice` have no path, and pointers no name either.
                let is_std = match &path[..] {
                    [] | [_] => true,
                    [home, ..] => matches!(&home[..], "std" | "core" | "alloc"),
                };
                if is_std { Self::Std } else { Self::Package }
            }
            _ => Self::Several,
        }
    }

    /// Why something is open in what a function declares: `_` cannot be written there.
    fn declared(scheme: &Scheme) -> Self {
        match scheme.is_std {
            true => Self::Std,
            false => Self::Written,
        }
    }

    pub(super) fn doubted(impls: &Impls<'_>, doubts: &[Doubt]) -> Self {
        match doubts {
            [] | [Doubt::NothingFits, ..] => Self::Missed,
            [doubt, ..] => Self::Doubt(impls.reason(doubt)),
        }
    }
}

/// The types in the code of one owner.
#[derive(Debug, Clone, Default)]
pub struct CodeTypes {
    /// That of the package, once all its bodies are read.
    table: Arc<Types>,
    /// By the number of the expression.
    exprs: Box<[TyAt]>,
    /// What said it, besides what is written.
    rules: Box<[Rules]>,
    locals: Box<[TyAt]>,
    erased: Box<[ErasedAt]>,
    value_calls: Box<[ValueCallAt]>,
    handed: Box<[HandedOver]>,
    /// The cause of each unknown.
    gaps: Vec<TypeGap>,
    /// Two types that have to be equal and are not. Then ploke has a fault, and no type here is known (R13).
    fault: Option<String>,
}

/// A call whose code a value holds, and no name says: `f()` for a parameter `f`, `x.area()` for a `dyn Shape`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueCall<T = Ty> {
    /// A closure or function: that runs. A `dyn` or a pointer to a function: any that became one. Else what the caller says.
    pub by: T,
    /// The method of the trait. `None` for `f()`.
    pub method: Option<Declared>,
}

impl CodeTypes {
    pub fn expr(&self, code: &Code, id: ExprId) -> Answer<Ty, &TypeGap> {
        self.answer(self.exprs[code.number_of(id)])
    }

    pub fn local(&self, code: &Code, id: LocalId) -> Answer<Ty, &TypeGap> {
        self.answer(self.locals[code.number_of(id)])
    }

    /// The unknowns in the type of an expression, each once, each with why it is not known. Empty if the type is known.
    /// A tool follows a number from one expression to the next, to find where a type that is not known was born.
    pub fn unknowns(&self, code: &Code, id: ExprId) -> Vec<Unknown<'_>> {
        self.each_unknown(self.exprs[code.number_of(id)])
    }

    /// The same for a local name.
    pub fn unknowns_of_local(&self, code: &Code, id: LocalId) -> Vec<Unknown<'_>> {
        self.each_unknown(self.locals[code.number_of(id)])
    }

    fn each_unknown(&self, at: TyAt) -> Vec<Unknown<'_>> {
        let mut found: Vec<Unknown<'_>> = Vec::new();
        self.table.each_unknown(at, &mut |number| {
            let gap = match number {
                Some(number) => &self.gaps[number as usize],
                None => &TypeGap::Written,
            };
            let own = Unknown { number, gap };
            if !found.contains(&own) {
                found.push(own);
            }
        });
        found
    }

    /// What a function that is used as a value is used with, as its [`Scheme`] has the parameters. Empty for all else.
    pub fn args(&self, code: &Code, id: ExprId) -> Vec<Answer<Arg, &TypeGap>> {
        let at = self.exprs[code.number_of(id)];
        let count = match self.table.kind(at) {
            Kind::Code(own) if matches!(own.of, CodeOf::Function { .. }) => own.first_type(),
            _ => return Vec::new(),
        };
        self.answers(&self.table.parts(at)[..count])
    }

    pub(super) fn answers(&self, args: &[Part]) -> Vec<Answer<Arg, &TypeGap>> {
        let args = args.iter().map(|part| match part {
            Part::Type(ty) => match self.answer(*ty) {
                Answer::All(ty) => Answer::All(Arg::Type(ty)),
                Answer::AtLeast(more) => {
                    let gaps = more.gaps().to_vec();
                    Answer::new(Arg::Type(more.found), gaps)
                }
            },
            Part::Const(at) => {
                let value = self.table.length(*at).clone();
                let gap = match &value {
                    Const::Open(Some(OpenId::Code(number))) => Some(&self.gaps[*number as usize]),
                    Const::Open(_) => Some(&TypeGap::Written),
                    _ => None,
                };
                Answer::new(Arg::Const(value), gap.into_iter().collect())
            }
        });
        args.collect()
    }

    /// The rules that gave the expression its type.
    pub fn rules(&self, code: &Code, id: ExprId) -> Rules {
        self.rules
            .get(code.number_of(id))
            .copied()
            .unwrap_or_default()
    }

    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }

    /// Each place where a type is forgotten, in the order of the text within each closure or body, and both types. If it is
    /// not known whether one is, the cause stands there.
    pub fn erased(&self) -> impl Iterator<Item = (BodyPlace, Result<Erased, &TypeGap>)> {
        self.erased.iter().map(|own| {
            let types = own.types.as_ref().map(|types| Erased {
                from: self.table.tree(types.from),
                to: self.table.tree(types.to),
                is_borrowed: types.is_borrowed,
            });
            (own.place, types)
        })
    }

    /// Each call whose code a value holds, in the order of `erased`. Of a method only those of a `dyn`.
    pub fn value_calls(&self) -> impl Iterator<Item = (BodyPlace, Result<ValueCall, &TypeGap>)> {
        self.value_calls.iter().map(|own| {
            let call = own.call.as_ref().map(|call| ValueCall {
                by: self.table.tree(call.by),
                method: call.method.clone(),
            });
            (own.place, call)
        })
    }

    /// For each place that names a function of `std`: what that can run of this package, or of what only the caller knows,
    /// because of the types that it is used with.
    pub fn handed(&self) -> &[HandedOver] {
        &self.handed
    }

    /// The causes of the unknowns, by their numbers.
    pub(super) fn gaps(&self) -> &[TypeGap] {
        &self.gaps
    }

    fn answer(&self, at: TyAt) -> Answer<Ty, &TypeGap> {
        let mut gaps = Vec::new();
        self.table.each_unknown(at, &mut |number| {
            let gap = match number {
                Some(number) => &self.gaps[number as usize],
                None => &TypeGap::Written,
            };
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        });
        Answer::new(self.table.tree(at), gaps)
    }
}

/// An unknown in a type, with why it is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unknown<'c> {
    /// Its number in the body. `None` for a `_` that is written.
    pub number: Option<u32>,
    pub gap: &'c TypeGap,
}

/// Puts the types of all these bodies into one table. Its order is that of the bodies.
pub(super) fn share<'t>(bodies: impl Iterator<Item = &'t mut CodeTypes>) {
    let mut table = Table::default();
    let moved = bodies.map(|own| {
        let mut known = FxHashMap::default();
        let erased = own.erased.iter_mut();
        let erased = erased.filter_map(|own| own.types.as_mut().ok());
        let erased = erased.flat_map(|types| [&mut types.from, &mut types.to]);
        let calls = own.value_calls.iter_mut();
        let calls = calls.filter_map(|own| own.call.as_mut().ok());
        let calls = calls.map(|call| &mut call.by);
        let of_code = own.exprs.iter_mut().chain(&mut own.locals);
        for ty in of_code.chain(erased).chain(calls) {
            *ty = table.take(&own.table, *ty, &mut known);
        }
        own.table = Arc::default();
        own
    });
    let moved: Vec<_> = moved.collect();
    let table = Arc::new(table.closed());
    for own in moved {
        own.table = table.clone();
    }
}

/// What a path is as a value.
pub(super) enum Named {
    Is(Ty),
    /// A function in the code.
    InCode {
        of: ItemAt,
        is_safe: bool,
        called: Called,
    },
    /// A struct or variant.
    Made {
        of: Constructor,
        is_called: bool,
    },
    Item(OfItem),
}

/// An item in the code, by the block that it is in and its place there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ItemAt(pub(super) BlockId, pub(super) usize);

/// A function, method or constant that has a declaration.
pub(super) struct OfItem {
    pub(super) scheme: Arc<Scheme>,
    /// `Shape::<..>::f`
    pub(super) of_trait: Vec<WrittenArg>,
    /// `f::<..>`
    pub(super) args: Vec<WrittenArg>,
    /// The type before the name, with the arguments of the trait. `None` if it can be any: `Default::default()`.
    pub(super) on: Option<(Ty, Vec<Arg>)>,
}

/// What the walk with the scopes found for the types. No later step looks at scopes.
#[derive(Default)]
pub(super) struct Meant<'a> {
    pub(super) values: HashMap<PathId, Result<Named, TypeGap>>,
    pub(super) locals: HashMap<PathId, LocalId>,
    /// Paths of struct literals and patterns.
    pub(super) constructors: HashMap<PathId, Result<Constructor, TypeGap>>,
    /// Names in patterns that are constants.
    pub(super) constants: Vec<PatId>,
    pub(super) types: HashMap<TypeRefId, Ty>,
    pub(super) sites: HashMap<BlockId, Rc<CodeSite<'a>>>,
    pub(super) args: HashMap<MethodCallId, Vec<WrittenArg>>,
    /// Code that stands for itself, the owner first.
    pub(super) roots: Vec<CodeStart<'a>>,
    /// The macro calls that stand among the items of a `mod`, so they are no values.
    pub(super) item_calls: Vec<ExprId>,
    /// The values that can be dropped.
    pub(super) held: CodeValues,
    /// Of arrays like `[0; N]`.
    pub(super) lengths: HashMap<ExprId, Const>,
    /// Items of traits whose path does not say which impl has them: `Clone::clone(x)`. Their leads come with the types.
    pub(super) of_traits: HashMap<PathId, OfTrait<'a>>,
}

pub(super) struct OfTrait<'a> {
    /// The number of its use.
    pub(super) at: usize,
    pub(super) site: Rc<CodeSite<'a>>,
}

impl Meant<'_> {
    fn constructor(&self, path: PathId) -> Result<&Constructor, TypeGap> {
        match self.constructors.get(&path) {
            Some(own) => own.as_ref().map_err(TypeGap::clone),
            None => Err(TypeGap::Missed),
        }
    }
}

/// Where a part of the code starts that shares no unknown type with the code around it.
pub(super) struct CodeStart<'a> {
    pub(super) site: Rc<CodeSite<'a>>,
    pub(super) params: Vec<(PatId, Ty)>,
    pub(super) body: ExprId,
    /// What the body has to be. `None` if the place does not say it.
    pub(super) output: Ty,
}

/// What the code around an expression says about its type (`Expectation` in `rustc_hir_typeck/src/expectation.rs`). Each of
/// these types can be known, open or withheld, as any other one. What is chosen by a withheld one is withheld.
#[derive(Clone, Copy)]
enum Expected {
    Nothing,
    /// `x as T`
    Cast(TyAt),
    /// `&x` for a `&[T]`: this one has no size, so the value can be another one that becomes it behind the `&`.
    Unsized(TyAt),
    /// The value is converted to this type.
    Is(TyAt),
}

impl Expected {
    fn is(self) -> Option<TyAt> {
        match self {
            Self::Is(ty) => Some(ty),
            Self::Nothing | Self::Cast(_) | Self::Unsized(_) => None,
        }
    }

    fn any(self) -> Option<TyAt> {
        match self {
            Self::Is(ty) | Self::Cast(ty) | Self::Unsized(ty) => Some(ty),
            Self::Nothing => None,
        }
    }
}

/// How a pattern takes a value: as it is, or through the `&` that it looked through.
#[derive(Clone, Copy)]
enum Taken {
    Moved,
    Borrowed { is_mut: bool },
}

/// Whether the code goes on after this place.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Ends {
    No,
    Maybe,
    Yes,
}

struct Loop {
    label: Option<Name>,
    /// `break` without a label leaves this one.
    is_loop: bool,
    values: Joined,
    /// A macro call in it can have a `break`.
    has_macro: bool,
}

/// What a function or a value takes and gives. `None`: ploke does not know what it takes.
struct Callee {
    /// The type arguments of a function.
    args: Vec<Part>,
    inputs: Option<Vec<TyAt>>,
    output: TyAt,
    /// Whose declaration says it. `None` if that is not known, or if the call writes a lifetime.
    of: Option<Taker>,
    /// What is declared, if `x.name()` finds a method of a trait and not which impl has it.
    any_impl: Option<Arc<Scheme>>,
    /// The same if `x.name()` finds a function whose code can say what it runs: see [`Handed`].
    handed: Option<Arc<Scheme>>,
}

impl Callee {
    fn unknown(output: TyAt) -> Self {
        Self {
            args: Vec::new(),
            inputs: None,
            output,
            of: None,
            any_impl: None,
            handed: None,
        }
    }
}

enum Value {
    Is(TyAt),
    Called(Callee, FunctionOf, Head),
}

/// What is known of an `x.name()`. `found` is `None` if nothing is known of `x`.
struct FoundMethod {
    found: Option<Answer<Candidates, Doubt>>,
    /// Or why it is not known.
    callee: Result<Callee, TypeGap>,
}

/// Which function a path names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FunctionOf {
    Declared(SchemeOf),
    InCode(ItemAt),
    /// A struct, or a variant of an enum.
    Made(TypeKey, Option<String>),
}

type Fields = Vec<(Option<String>, TyAt)>;

/// Types that the language itself names.
struct Basic {
    unit: TyAt,
    never: TyAt,
    bool: TyAt,
    char: TyAt,
    str: TyAt,
    u8: TyAt,
    u32: TyAt,
    usize: TyAt,
}

impl Basic {
    fn new(table: &mut Table) -> Self {
        Self {
            unit: table.unit(),
            never: table.never(),
            bool: table.builtin("bool"),
            char: table.builtin("char"),
            str: table.builtin("str"),
            u8: table.builtin("u8"),
            u32: table.builtin("u32"),
            usize: table.builtin("usize"),
        }
    }
}

struct Typing<'w, 'a, 'g> {
    impls: &'w Impls<'a>,
    code: &'g Code,
    meant: &'w Meant<'a>,
    site: Rc<CodeSite<'a>>,
    table: Table,
    basic: Basic,
    /// What `return` gives.
    given: TyAt,
    /// Where a closure says that.
    said: Option<TypeRefId>,
    loops: Vec<Loop>,
    ends: Ends,
    exprs: Vec<Option<TyAt>>,
    locals: Vec<Option<TyAt>>,
    calls: Vec<Asked<'a>>,
    unknowns: Unknowns<'a>,
    /// What makes two types equal at the moment.
    rule: Rule,
    /// `x as T`, looked at in the end.
    casts: Vec<(TyAt, TyAt)>,
    /// The structs around the last field that is converted now.
    inside: Vec<(TyAt, TyAt)>,
    /// Those that are used as values. The place here is the number in their types.
    functions: Vec<FunctionOf>,
    /// What each of [`Meant::of_traits`] is used with.
    of_traits: Vec<(PathId, Vec<Part>)>,
    /// The same for `x.name()`.
    any_impls: Vec<AnyImpl<'a>>,
    /// See [`Typed::handed`] and [`Typed::dropped`].
    handed: Vec<Handed<'a>>,
    dropped: Vec<(TyAt, bool)>,
    /// How many closures, and `async` blocks in closures, are around the code that is read now.
    taking: usize,
    /// Whether the code that is read now can have an `.await`.
    waits: bool,
    /// The names that the code of these makes.
    bound: Vec<LocalId>,
    /// Those that are read, the inner ones first. What they take is found in the end.
    closures: Vec<Taking<'a>>,
    /// What is done to a value between its expression and the place where it stands.
    turned: FxHashMap<ExprId, Turned>,
    /// Where that type is declared, if the value is converted to one.
    wanted: FxHashMap<ExprId, Wanted>,
    /// The lifetimes that are written for names.
    lives: FxHashMap<LocalId, Life>,
    /// For each place on the left of `(a, b) = value` the type of what comes there.
    parts: FxHashMap<ExprId, TyAt>,
    unwritten: Vec<Unwritten>,
    erased: Vec<ErasedAt>,
    value_calls: Vec<ValueCallAt>,
    /// The calls that [`Typing::note_handed`] has still to ask about.
    to_std: Vec<ToStd>,
    handed_over: Vec<HandedOver>,
    /// The drops of values that go to the caller.
    given_away: Vec<Unwritten>,
    /// The expressions that [`Typing::note_runs`] has looked at.
    walked: Vec<bool>,
}

/// The lookup of an `x.name()`.
struct Asked<'a> {
    id: MethodCallId,
    site: Rc<CodeSite<'a>>,
    of: TyAt,
    found: Answer<Candidates, Doubt>,
    /// Whether all was known of the type of `x`.
    is_final: bool,
}

/// An `x.name()` that finds a method of a trait. Which impl has it can depend on the arguments, as in `x.eq(&y)`, and these are
/// looked at after the method (`confirm_method`, `rustc_hir_typeck/src/method/confirm.rs`).
pub(super) struct AnyImpl<'a> {
    pub(super) id: MethodCallId,
    pub(super) site: Rc<CodeSite<'a>>,
    pub(super) scheme: Arc<Scheme>,
    /// What the parameters of the `scheme` are.
    pub(super) args: Vec<Part>,
}

/// A function whose code can say what it runs, with the types that it is used with: one of `std` for which the record has
/// that, and each one while the code of `std` is read.
pub(super) struct Handed<'a> {
    pub(super) at: HandedAt,
    pub(super) site: Rc<CodeSite<'a>>,
    pub(super) scheme: Arc<Scheme>,
    /// What the parameters of the `scheme` are.
    pub(super) args: Vec<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum HandedAt {
    /// It is called there, or named as a value.
    Path(PathId),
    Method(MethodCallId),
}

/// The types, what each `x.name()` means, and what runs besides what is written.
pub(super) struct Typed<'a> {
    pub(super) types: CodeTypes,
    pub(super) methods: Vec<(MethodCallId, Answer<Candidates, Doubt>)>,
    pub(super) unwritten: Vec<Unwritten>,
    /// What the items of traits are used with, as their [`Scheme`]s have the parameters.
    pub(super) of_traits: Vec<(PathId, Vec<Part>)>,
    pub(super) any_impls: Vec<AnyImpl<'a>>,
    pub(super) handed: Vec<Handed<'a>>,
    /// Only while the code of `std` is read: the types of the values that can be dropped, and whether the caller gets the value,
    /// as in [`CodeValues::given`].
    pub(super) dropped: Vec<(TyAt, bool)>,
}

pub(super) fn types_in<'a>(impls: &Impls<'a>, code: &Code, meant: &Meant<'a>) -> Found<Typed<'a>> {
    let Some(first) = meant.roots.first() else {
        return Ok(Typed {
            types: CodeTypes::default(),
            methods: Vec::new(),
            unwritten: Vec::new(),
            of_traits: Vec::new(),
            any_impls: Vec::new(),
            handed: Vec::new(),
            dropped: Vec::new(),
        });
    };
    let mut table = Table::default();
    let basic = Basic::new(&mut table);
    let mut typing = Typing {
        impls,
        code,
        meant,
        site: first.site.clone(),
        given: basic.unit,
        table,
        basic,
        loops: Vec::new(),
        ends: Ends::No,
        exprs: vec![None; code.exprs.len()],
        locals: vec![None; code.locals.len()],
        calls: Vec::new(),
        unknowns: Unknowns::default(),
        rule: Rule::Equal,
        casts: Vec::new(),
        inside: Vec::new(),
        functions: Vec::new(),
        of_traits: Vec::new(),
        any_impls: Vec::new(),
        handed: Vec::new(),
        dropped: Vec::new(),
        taking: 0,
        waits: false,
        bound: Vec::new(),
        closures: Vec::new(),
        turned: FxHashMap::default(),
        wanted: FxHashMap::default(),
        lives: FxHashMap::default(),
        said: None,
        parts: FxHashMap::default(),
        unwritten: Vec::new(),
        erased: Vec::new(),
        value_calls: Vec::new(),
        to_std: Vec::new(),
        handed_over: Vec::new(),
        given_away: Vec::new(),
        walked: vec![false; code.exprs.len()],
    };
    for start in &meant.roots {
        typing.start(start)?;
    }
    for call in &meant.item_calls {
        typing.exprs[code.number_of(*call)] = Some(typing.basic.unit);
    }
    typing.finish()
}

fn is_int(name: &str) -> bool {
    let mut letters = name.chars();
    let is_first = letters.next().is_some_and(|own| matches!(own, 'i' | 'u'));
    let rest = letters.as_str();
    is_first && (rest == "size" || rest.parse::<u32>().is_ok())
}

impl<'a, 'g> Typing<'_, 'a, 'g> {
    fn finish(mut self) -> Found<Typed<'a>> {
        if let Some(fault) = self.unknowns.fault.take() {
            return Ok(self.finish_with(fault));
        }
        let mut closing = Closing::default();
        let mut methods = Vec::new();
        for call in std::mem::take(&mut self.calls) {
            methods.push((call.id, closing.answer(&self, call.found)));
        }
        self.note_missed();
        let has_drops = self.unwritten.iter().any(|own| own.what == What::Drop);
        let mut given = std::mem::take(&mut self.given_away);
        // See [`CodeValues::given`].
        given.retain(|_| has_drops);
        let mut unwritten = std::mem::take(&mut self.unwritten);
        unwritten.append(&mut given);
        for own in &mut unwritten {
            let runs = std::mem::replace(&mut own.runs, Answer::All(Vec::new()));
            own.runs = closing.answer(&self, runs);
        }
        let missed = self.hole(TypeGap::Missed);
        let mut rules = Vec::new();
        let mut exprs = Vec::new();
        for ty in std::mem::take(&mut self.exprs) {
            let (ty, own) = closing.ty(&mut self, ty.unwrap_or(missed));
            exprs.push(ty);
            rules.push(own);
        }
        let locals = std::mem::take(&mut self.locals).into_iter();
        let locals = locals.map(|ty| closing.ty(&mut self, ty.unwrap_or(missed)).0);
        let locals = locals.collect();
        let mut erased = std::mem::take(&mut self.erased);
        for own in &mut erased {
            if let Ok(types) = &mut own.types {
                types.from = closing.ty(&mut self, types.from).0;
                types.to = closing.ty(&mut self, types.to).0;
            }
        }
        let mut of_traits = std::mem::take(&mut self.of_traits);
        for (_, args) in &mut of_traits {
            for part in args {
                *part = closing.part(&mut self, *part).0;
            }
        }
        let mut any_impls = std::mem::take(&mut self.any_impls);
        for part in any_impls.iter_mut().flat_map(|own| &mut own.args) {
            *part = closing.part(&mut self, *part).0;
        }
        let mut handed = std::mem::take(&mut self.handed);
        for part in handed.iter_mut().flat_map(|own| &mut own.args) {
            *part = closing.part(&mut self, *part).0;
        }
        let mut dropped = std::mem::take(&mut self.dropped);
        for (ty, _) in &mut dropped {
            *ty = closing.ty(&mut self, *ty).0;
        }
        let mut value_calls = std::mem::take(&mut self.value_calls);
        for own in &mut value_calls {
            if let Ok(call) = &mut own.call {
                call.by = closing.ty(&mut self, call.by).0;
            }
        }
        let handed_over = std::mem::take(&mut self.handed_over).into_iter();
        // One that many calls share has no unknown of this body in it.
        let mut closed = |runs| match Arc::try_unwrap(runs) {
            Ok(own) => Arc::new(closing.answer(&self, own)),
            Err(shared) => shared,
        };
        let handed_over = handed_over.map(|(place, mut given)| {
            given.runs = closed(given.runs);
            if let Some(drops) = Arc::get_mut(&mut given.drops) {
                for own in drops {
                    let nothing = Arc::new(Answer::All(Vec::new()));
                    *own = closed(std::mem::replace(own, nothing));
                }
            }
            (place, given)
        });
        Ok(Typed {
            types: CodeTypes {
                handed: handed_over.collect(),
                exprs: exprs.into(),
                rules: rules.into(),
                locals,
                erased: erased.into(),
                value_calls: value_calls.into(),
                table: Arc::new(self.table.closed()),
                gaps: closing.gaps,
                fault: None,
            },
            methods,
            unwritten,
            of_traits,
            any_impls,
            handed,
            dropped,
        })
    }

    /// Asks each `x.name()` from number `first` on with all that the rest of the code said. It is the same method.
    fn ask_again(&mut self, first: usize) -> Found<()> {
        for at in first..self.calls.len() {
            let Asked {
                id,
                ref site,
                of,
                is_final: false,
                ..
            } = self.calls[at]
            else {
                continue;
            };
            let site = site.clone();
            let later = self.asked_again(id, &site, of)?;
            if let (Answer::All(own), Answer::All(later)) = (&self.calls[at].found, &later)
                && let (Some(own), Some(later)) = (own.meant(), later.meant())
                && own.declared != later.declared
                && self.unknowns.fault.is_none()
            {
                let name = self.code.text(self.code[id].name);
                let of = self.tree(of);
                let fault = format!("`{name}` of {}", self.impls.text(&of));
                self.unknowns.fault = Some(fault);
            }
            self.calls[at].found = later;
        }
        Ok(())
    }

    /// What `x.name()` means, with all that is known of `x` by now.
    fn asked_again(
        &mut self,
        id: MethodCallId,
        site: &CodeSite<'a>,
        of: TyAt,
    ) -> Found<Answer<Candidates, Doubt>> {
        let of = self.tree(of);
        let args = self.meant.args.get(&id);
        let args = args.map_or(&[][..], |args| &args[..]);
        let asked = MethodName {
            text: self.code.text(self.code[id].name),
            edition: self.code[id].edition,
        };
        self.impls.method(site, &of, asked, args)
    }

    /// With a fault, nothing is sure that came from another type.
    fn finish_with(mut self, fault: String) -> Typed<'a> {
        let unknown = self.table.unknown(0);
        let doubt = Doubt::Type(Some(OpenId::Code(0)));
        let calls = self.calls.into_iter();
        let unwritten = self.unwritten.into_iter().map(|own| Unwritten {
            runs: Answer::new(Vec::new(), vec![doubt.clone()]),
            ..own
        });
        Typed {
            of_traits: Vec::new(),
            any_impls: Vec::new(),
            handed: Vec::new(),
            dropped: Vec::new(),
            unwritten: unwritten.collect(),
            types: CodeTypes {
                exprs: vec![unknown; self.exprs.len()].into(),
                rules: Box::default(),
                locals: vec![unknown; self.locals.len()].into(),
                erased: Box::default(),
                value_calls: Box::default(),
                handed: Box::default(),
                table: Arc::new(self.table.closed()),
                gaps: vec![TypeGap::Fault],
                fault: Some(fault),
            },
            methods: calls
                .map(|call| {
                    let none = Answer::new(Candidates::default(), vec![doubt.clone()]);
                    (call.id, none)
                })
                .collect(),
        }
    }

    fn start(&mut self, start: &CodeStart<'a>) -> Found<()> {
        let CodeStart {
            site,
            params,
            body,
            output,
        } = start;
        self.site = site.clone();
        self.ends = Ends::No;
        self.loops.clear();
        let (output, goals) = self.impls.without_hidden(output, &mut || {
            let own = self.open();
            self.table.tree(own)
        });
        self.given = self.take(&output, &TypeGap::Written);
        for goal in goals.iter().filter(|goal| !self.impls.says_nothing(goal)) {
            let goal = self.fresh_goal(goal, &TypeGap::Written);
            self.add_goal(goal);
        }
        let mut taken = Vec::new();
        if std::ptr::eq(start, &self.meant.roots[0]) {
            self.note_own_params(params)?;
        }
        for (pat, ty) in params {
            let ty = self.take(ty, &TypeGap::Written);
            self.pat(*pat, ty, Taken::Moved)?;
            taken.push((*pat, ty));
        }
        let first_call = self.calls.len();
        self.expr_as(*body, self.given)?;
        self.close()?;
        self.ask_again(first_call)?;
        self.note_runs(&taken, *body, first_call)?;
        self.note_handed()
    }

    // ---- Types ----

    /// The type behind a `&`, or that of the elements of an array or slice.
    fn inner(&self, ty: TyAt) -> TyAt {
        let mut types = self.table.types(self.head(ty));
        types.next().expect("this kind has a part")
    }

    /// The name of a type that the language itself has.
    fn builtin(&self, ty: TyAt) -> Option<&'static str> {
        match self.kind(ty) {
            Kind::Builtin(name) => Some(name),
            _ => None,
        }
    }

    fn is_int(&self, ty: TyAt) -> bool {
        self.builtin(ty).is_some_and(is_int)
    }

    fn is_float(&self, ty: TyAt) -> bool {
        matches!(self.builtin(ty), Some("f16" | "f32" | "f64" | "f128"))
    }

    /// Whether it is a number, also one that is still looked for.
    fn is_number(&self, ty: TyAt) -> bool {
        self.is_int(ty)
            || self.is_float(ty)
            || matches!(self.open_kind(ty), Some(VarKind::Int | VarKind::Float))
    }

    /// The type that the code around says for the shape of an expression. `None` if rustc does not know it either.
    fn shape(&mut self, ty: Option<TyAt>) -> Found<Option<TyAt>> {
        let Some(ty) = ty else {
            return Ok(None);
        };
        let ty = self.known(ty)?;
        Ok(Some(ty).filter(|ty| !self.is_open(*ty)))
    }

    // ---- Expressions ----

    fn expr(&mut self, id: ExprId, expected: Expected) -> Found<TyAt> {
        // What came before says nothing about the end of this one (`rustc_hir_typeck::expr`).
        let before = std::mem::replace(&mut self.ends, Ends::No);
        let ty = self.type_of(id, expected)?;
        let own = match self.kind(ty) {
            Kind::Never => Ends::Yes,
            _ if self.is_withheld(ty) => Ends::Maybe,
            _ => Ends::No,
        };
        self.ends = self.ends.max(own).max(before);
        self.exprs[self.code.number_of(id)] = Some(ty);
        Ok(ty)
    }

    /// The value is converted to `ty`.
    fn expr_as(&mut self, id: ExprId, ty: TyAt) -> Found<TyAt> {
        let own = self.expr(id, Expected::Is(ty))?;
        self.convert_value(Some(id), own, ty)?;
        Ok(own)
    }

    fn free(&mut self, id: ExprId) -> Found<TyAt> {
        self.expr(id, Expected::Nothing)
    }

    fn type_of(&mut self, id: ExprId, expected: Expected) -> Found<TyAt> {
        let code = self.code;
        let Basic {
            unit, never, bool, ..
        } = self.basic;
        Ok(match &code[id] {
            Expr::Path(path) => match self.meant.locals.get(path) {
                Some(local) => self.local(*local),
                None => match self.value(*path)? {
                    Ok(Value::Is(ty)) => ty,
                    Ok(Value::Called(own, of, head)) => {
                        // `lamps.map(ToString::to_string)`: whoever gets it can call it.
                        if let FunctionOf::Declared(SchemeOf::Std(item)) = of {
                            self.hands(self.code.place_of(*path), item, &own);
                        }
                        self.function(own, of, head)
                    }
                    Err(gap) => {
                        self.hands_unknown(self.code.place_of(*path), &gap);
                        self.hole(gap)
                    }
                },
            },
            Expr::Literal(literal) => self.literal(*literal, expected)?,
            Expr::Block(kind, block) => self.block_as(id, *kind, *block, expected)?,
            Expr::If {
                condition,
                then,
                other,
            } => {
                self.expr_as(*condition, bool)?;
                let before = self.ends;
                let Some(other) = other else {
                    self.expr_as(*then, unit)?;
                    self.ends = before;
                    return Ok(unit);
                };
                self.arms(&[(None, *then), (None, *other)], expected, before)?
            }
            Expr::Let { pat, value } => {
                let ty = self.free(*value)?;
                self.pat(*pat, ty, Taken::Moved)?;
                bool
            }
            Expr::Loop { label, body } => {
                let own = self.in_loop(*label, *body, expected)?;
                match own.has_macro {
                    true => self.hole(TypeGap::End),
                    // Without a `break` it does not end.
                    false if own.values.count() == 0 => never,
                    false => self.joined(own.values),
                }
            }
            Expr::While {
                label,
                condition,
                body,
            } => {
                self.expr_as(*condition, bool)?;
                self.in_loop(*label, *body, Expected::Is(unit))?;
                unit
            }
            Expr::For(own) => {
                let own = &code[*own];
                let over = self.free(own.over)?;
                let ty = match self.each(over)? {
                    Ok(ty) => ty,
                    Err(gap) => {
                        self.given_when_known(&[over], gap, |given| Look::Each { over, given })
                    }
                };
                let before = self.ends;
                self.pat(own.pat, ty, Taken::Moved)?;
                self.in_loop(own.label, own.body, Expected::Is(unit))?;
                self.ends = before;
                unit
            }
            Expr::Match { of, arms } => {
                let of = self.free(*of)?;
                let before = self.ends;
                // All of them first, since they can say what the names in the code of an arm are.
                for arm in arms {
                    self.pat(arm.pat, of, Taken::Moved)?;
                }
                let arms: Vec<_> = arms.iter().map(|arm| (arm.guard, arm.body)).collect();
                self.arms(&arms, expected, before)?
            }
            Expr::Call(call) => self.call(*call, expected)?,
            Expr::MethodCall(call) => self.method_call(*call, expected)?,
            Expr::Operator(own) => self.operator(*own, expected)?,
            Expr::Lazy(_, left, right) => {
                self.expr_as(*left, bool)?;
                let before = self.ends;
                self.expr_as(*right, bool)?;
                self.ends = before;
                bool
            }
            Expr::Struct { path, fields, rest } => {
                self.literal_of(*path, fields, *rest, expected)?
            }
            Expr::Field { of: whole, name } => {
                let of = self.free(*whole)?;
                match self.field(*whole, of, *name)? {
                    Ok(ty) => ty,
                    Err(gap) => self.given_when_known(&[of], gap, |given| Look::Field {
                        of: *whole,
                        name: *name,
                        ty: of,
                        given,
                    }),
                }
            }
            Expr::Assign { to, value } => {
                self.assign(*to, *value)?;
                unit
            }
            Expr::Ref { is_mut, is_raw, of } => {
                let around = self.shape(expected.is())?;
                let inner = match around.map(|ty| self.kind(ty)) {
                    Some(Kind::Reference(_) | Kind::Pointer(_)) => {
                        let inner = self.inner(around.expect("it has a kind"));
                        let has_size = match self.is_place(*of) {
                            true => Some(true),
                            false => self.has_size(inner)?,
                        };
                        match has_size {
                            Some(true) => Expected::Is(inner),
                            Some(false) => Expected::Unsized(inner),
                            None => {
                                let gap = self.gap_of_part(inner);
                                Expected::Is(self.hole(gap))
                            }
                        }
                    }
                    Some(Kind::Unknown(_)) => {
                        let around = around.expect("it has a kind");
                        let of = *of;
                        let gap = self.gap_of(around);
                        let look = |inner| Look::Behind { of, around, inner };
                        Expected::Is(self.hint_later(around, gap, look))
                    }
                    _ => Expected::Nothing,
                };
                let of = self.expr(*of, inner)?;
                let kind = match is_raw {
                    true => Kind::Pointer(*is_mut),
                    false => Kind::Reference(*is_mut),
                };
                self.table.make(kind, &[Part::Type(of)])
            }
            Expr::Cast { of, to: written } => {
                let to = self.written(*written);
                let turned = match self.kind(to) {
                    // `x as _` is looked at when all of the code is read (`deferred_cast_checks`).
                    Kind::Unknown(_) if !self.is_withheld(to) => Some(Turned::To(to)),
                    _ => self.turned_into(to),
                };
                if let Some(turned) = turned {
                    self.turned.insert(*of, turned);
                }
                self.wanted.insert(*of, Wanted::Said(*written));
                let of = self.expr(*of, Expected::Cast(to))?;
                self.casts.push((of, to));
                to
            }
            Expr::Closure(own) => self.closure(id, own, expected)?,
            Expr::Tuple(parts) => {
                let around = self.shape(expected.is())?;
                let types = around.and_then(|ty| match self.kind(ty) {
                    Kind::Tuple => {
                        let types: Vec<_> = self.table.types(ty).collect();
                        (types.len() == parts.len()).then_some(types)
                    }
                    Kind::Unknown(_) => {
                        let types: Vec<_> = parts.iter().map(|_| self.open()).collect();
                        let gap = self.gap_of(ty);
                        let look = Look::Tuple {
                            around: ty,
                            parts: types.clone(),
                        };
                        self.look_later(look, gap, &types);
                        Some(types)
                    }
                    _ => None,
                });
                let mut found = Vec::new();
                for (at, part) in parts.iter().enumerate() {
                    found.push(match &types {
                        // The part is converted before the tuple is made.
                        Some(types) => {
                            self.expr_as(*part, types[at])?;
                            types[at]
                        }
                        None => self.free(*part)?,
                    });
                }
                self.table.tuple(found)
            }
            Expr::Array(parts) => {
                let part = self.part_of_array(expected.any())?;
                let mut types = self.place_of(part);
                let part = types.place();
                for id in parts {
                    let ty = self.expr(*id, Expected::Is(part))?;
                    self.join(&mut types, Some(*id), ty)?;
                }
                let ty = self.joined(types);
                self.array(ty, Const::Value(ConstValue::length(parts.len())))
            }
            Expr::Repeat { value, len } => {
                // Without a hint, unlike a list (`check_expr_repeat`, `rustc_hir_typeck/src/expr.rs`).
                let ty = match self.part_of_array(expected.is())? {
                    Some(ty) => {
                        self.expr_as(*value, ty)?;
                        ty
                    }
                    None => self.free(*value)?,
                };
                self.expr_as(*len, self.basic.usize)?;
                let len = self.meant.lengths[len].clone();
                self.array(ty, len)
            }
            Expr::Range {
                start,
                end,
                has_end,
            } => self.range((*start, *end), *has_end, expected)?,
            Expr::Return(value) => {
                match value {
                    Some(value) => {
                        if let Some(written) = self.said {
                            self.note_said(*value, written);
                        }
                        self.expr_as(*value, self.given)?;
                    }
                    None => self.coerce(unit, self.given)?,
                }
                never
            }
            Expr::Break { label, value } => {
                let own = self.left_by(*label);
                // The first `break` says what this place is, and the next ones see it (`check_expr_break`).
                let expected = own.map_or(Expected::Nothing, |at| {
                    Expected::Is(self.loops[at].values.place())
                });
                let ty = match value {
                    Some(value) => self.expr(*value, expected)?,
                    None => unit,
                };
                if let Some(at) = own {
                    let mut values = self.loops[at].values.clone();
                    self.join(&mut values, *value, ty)?;
                    self.loops[at].values = values;
                }
                never
            }
            Expr::Continue { .. } => never,
            Expr::Yield(value) => {
                if let Some(value) = value {
                    let hole = self.hole(TypeGap::Unread);
                    self.expr_as(*value, hole)?;
                }
                self.hole(TypeGap::Unread)
            }
            Expr::Macro(call) => match code[*call].made {
                Expanded::Expr(made) => self.expr(made, expected)?,
                // They are among the statements of the block.
                Expanded::Statements => unit,
                made => {
                    self.waits = true;
                    self.not_made(*call, made)
                }
            },
            // The place of a value that is dropped: `_ = f();`
            Expr::Underscore => self.open(),
            Expr::Unread => {
                self.waits = true;
                self.withhold_locals(&TypeGap::Unread);
                self.hole(TypeGap::Unread)
            }
        })
    }

    fn array(&mut self, of: TyAt, length: Const) -> TyAt {
        let length = self.table.add_const(&length);
        self.table
            .make(Kind::Array, &[Part::Type(of), Part::Const(length)])
    }

    /// `to = value`. For rustc `(a, b) = value` is `let (x, y) = value; a = x; b = y;` (`lower_expr_assign`,
    /// `rustc_ast_lowering/src/expr.rs`), so there `a` and `b` say nothing to the value.
    fn assign(&mut self, to: ExprId, value: ExprId) -> Found<()> {
        if !self.is_taken_apart(to) {
            let to = self.free(to)?;
            self.expr_as(value, to)?;
            return Ok(());
        }
        let ty = match self.free(value)? {
            ty if self.kind(ty) == Kind::Never => self.never_comes(),
            ty => ty,
        };
        let mut places = Vec::new();
        self.take_apart(to, ty, &mut places)?;
        for (place, ty) in places {
            let to = self.free(place)?;
            self.parts.insert(place, ty);
            self.coerce(ty, to)?;
        }
        Ok(())
    }

    /// Whether the left side of a `=` is read as a pattern.
    fn is_taken_apart(&self, to: ExprId) -> bool {
        match &self.code[to] {
            Expr::Tuple(_) | Expr::Array(_) | Expr::Struct { .. } | Expr::Underscore => true,
            // Nothing can be assigned to what a function gives.
            Expr::Call(call) => matches!(self.code[self.code[*call].callee], Expr::Path(_)),
            Expr::Macro(call) => match self.code[*call].made {
                Expanded::Expr(made) => self.is_taken_apart(made),
                _ => false,
            },
            _ => false,
        }
    }

    /// Finds the places in `to` that get a part of a `ty`. Such a pattern does not look through a `&`.
    fn take_apart(&mut self, to: ExprId, ty: TyAt, places: &mut Vec<(ExprId, TyAt)>) -> Found<()> {
        let code = self.code;
        if !self.is_taken_apart(to) {
            places.push((to, ty));
            return Ok(());
        }
        self.exprs[code.number_of(to)] = Some(ty);
        let is_rest = |id: &ExprId| {
            matches!(
                code[*id],
                Expr::Range {
                    start: None,
                    end: None,
                    ..
                }
            )
        };
        let ty = self.known(ty)?;
        if self.is_withheld(ty) {
            return self.apart_later(to, ty, places);
        }
        let (parts, types) = match &code[to] {
            Expr::Macro(call) => {
                return match code[*call].made {
                    Expanded::Expr(made) => self.take_apart(made, ty, places),
                    _ => Ok(()),
                };
            }
            Expr::Struct { path, fields, .. } => {
                let types = self.fields_in(*path, ty)?;
                for (name, part) in fields {
                    let own = self.field_of(&types, code.text(*name));
                    self.take_apart(*part, own, places)?;
                }
                return Ok(());
            }
            Expr::Call(call) => {
                let call = &code[*call];
                let hole = self.hole(TypeGap::Callee);
                self.exprs[code.number_of(call.callee)] = Some(hole);
                let Expr::Path(path) = &code[call.callee] else {
                    return Ok(());
                };
                let types = self.fields_in(*path, ty)?;
                let types = types.map(|types| types.into_iter().map(|(_, ty)| ty).collect());
                (&call.args, types)
            }
            Expr::Tuple(parts) => {
                let has_rest = parts.iter().any(is_rest);
                (parts, self.types_of_tuple(ty, parts.len(), has_rest))
            }
            Expr::Array(parts) => {
                let types = match self.table.kind(ty) {
                    Kind::Slice | Kind::Array => Ok(vec![self.inner(ty); parts.len()]),
                    _ => Err(self.gap_of_part(ty)),
                };
                (parts, types)
            }
            _ => return Ok(()),
        };
        let rest = parts.iter().position(is_rest);
        for (at, part) in parts.iter().enumerate() {
            if Some(at) != rest {
                let own = self.type_of_part(&types, at, (rest, parts.len()));
                self.take_apart(*part, own, places)?;
            }
        }
        Ok(())
    }

    /// What a macro call in the place of a value is that makes none.
    fn not_made(&mut self, _: MacroCallId, made: Expanded) -> TyAt {
        for own in &mut self.loops {
            own.has_macro = true;
        }
        self.ends = self.ends.max(Ends::Maybe);
        let gap = match made {
            Expanded::Not(why) => TypeGap::Macro(why),
            Expanded::Expr(_) | Expanded::Pat(_) | Expanded::Type(_) | Expanded::Statements => {
                TypeGap::Missed
            }
        };
        self.withhold_locals(&gap);
        self.hole(gap)
    }

    /// R11: code that is not read can use each name, and so decide its type.
    fn withhold_locals(&mut self, gap: &TypeGap) {
        for at in 0..self.locals.len() {
            if let Some(ty) = self.locals[at] {
                self.withhold(ty, gap);
            }
        }
        self.withhold(self.given, gap);
    }

    /// Whether the expression is a place in memory, such as `x.a[0]`.
    fn is_place(&self, id: ExprId) -> bool {
        match &self.code[id] {
            Expr::Path(_) | Expr::Field { .. } => true,
            Expr::Operator(own) => matches!(
                self.code[*own].kind,
                OperatorKind::Deref | OperatorKind::Index
            ),
            Expr::Macro(call) => match self.code[*call].made {
                Expanded::Expr(made) => self.is_place(made),
                _ => false,
            },
            _ => false,
        }
    }

    fn local(&mut self, id: LocalId) -> TyAt {
        match self.locals[self.code.number_of(id)] {
            Some(ty) => ty,
            None => self.hole(TypeGap::Missed),
        }
    }

    fn value(&mut self, path: PathId) -> Found<Result<Value, TypeGap>> {
        let meant = self.meant;
        let named = match meant.values.get(&path) {
            Some(Ok(named)) => named,
            Some(Err(gap)) => return Ok(Err(gap.clone())),
            None => return Ok(Err(TypeGap::Missed)),
        };
        Ok(Ok(match named {
            Named::Is(ty) => Value::Is(self.take(ty, &TypeGap::Written)),
            Named::InCode {
                of,
                is_safe,
                called: Called { inputs, output },
            } => {
                let gap = TypeGap::Written;
                let inputs = inputs.iter().map(|ty| self.take(ty, &gap)).collect();
                let callee = Callee {
                    args: Vec::new(),
                    inputs: Some(inputs),
                    output: self.take(output, &gap),
                    of: Some(Taker::InCode(*of)),
                    any_impl: None,
                    handed: None,
                };
                let head = Head::without_lives(*is_safe, true);
                Value::Called(callee, FunctionOf::InCode(*of), head)
            }
            Named::Made { of: own, is_called } => {
                let output = self.take(&own.of, &TypeGap::Later);
                let inputs = match self.fields_with(own, output)? {
                    Ok(fields) if fields.is_empty() && !is_called => {
                        return Ok(Ok(Value::Is(output)));
                    }
                    Ok(fields) => Some(fields.into_iter().map(|(_, ty)| ty).collect()),
                    Err(gap) => {
                        self.withhold(output, &gap);
                        None
                    }
                };
                let Kind::Item(key) = self.kind(output) else {
                    return Ok(Err(TypeGap::Missed));
                };
                let callee = Callee {
                    args: self.table.parts(output).to_vec(),
                    inputs,
                    output,
                    of: Some(Taker::Made(path)),
                    any_impl: None,
                    handed: None,
                };
                let of = FunctionOf::Made(key, own.variant.clone());
                Value::Called(callee, of, Head::without_lives(true, true))
            }
            Named::Item(own) => {
                let mut callee = self.callee_of(own);
                if self.code[path].has_lifetime {
                    callee.of = None;
                }
                if meant.of_traits.contains_key(&path) {
                    self.of_traits.push((path, callee.args.clone()));
                }
                if self.impls.has_steps(&own.scheme) {
                    self.hand(HandedAt::Path(path), &own.scheme, &callee.args);
                }
                let Scheme {
                    of, head, types, ..
                } = &*own.scheme;
                match types.is_const {
                    true => Value::Is(callee.output),
                    false => Value::Called(callee, FunctionOf::Declared(*of), *head),
                }
            }
        }))
    }

    /// Notes what a function is used with.
    fn hand(&mut self, at: HandedAt, scheme: &Arc<Scheme>, args: &[Part]) {
        self.handed.push(Handed {
            at,
            site: self.site.clone(),
            scheme: scheme.clone(),
            args: args.to_vec(),
        });
    }

    /// The type of a function that is not called but used as a value.
    fn function(&mut self, own: Callee, of: FunctionOf, head: Head) -> TyAt {
        let Some(inputs) = own.inputs else {
            return self.hole(TypeGap::Function);
        };
        let known = self.functions.iter().position(|other| *other == of);
        let number = known.unwrap_or_else(|| {
            self.functions.push(of);
            self.functions.len() - 1
        });
        let id = CodeId::function(number, own.args.len(), head);
        let types = std::iter::once(own.output).chain(inputs);
        let parts = own.args.into_iter().chain(types.map(Part::Type));
        let parts: Vec<_> = parts.collect();
        self.table.make(Kind::Code(id), &parts)
    }

    fn written(&mut self, id: TypeRefId) -> TyAt {
        let meant = self.meant;
        match meant.types.get(&id) {
            Some(ty) => self.take(ty, &TypeGap::Later),
            None => self.hole(TypeGap::Missed),
        }
    }

    /// The type of the standard library at this path.
    fn std_type(&mut self, path: &str, args: Vec<Ty>) -> TyAt {
        let ty = self.impls.type_of_std(path, args);
        self.take(&ty, &TypeGap::Std)
    }

    fn literal(&mut self, literal: Literal, expected: Expected) -> Found<TyAt> {
        let named = |suffix| {
            let own = self.code.text(suffix);
            let mut names = BUILTIN_TYPES.into_iter();
            names.find(|name| *name == own)
        };
        Ok(match literal {
            Literal::Text(_) | Literal::Built(BuiltValue::Text) => {
                self.table.reference(false, self.basic.str)
            }
            Literal::Bytes(count) => {
                let bytes = self.array(
                    self.basic.u8,
                    Const::Value(ConstValue::length(count as usize)),
                );
                self.table.reference(false, bytes)
            }
            Literal::Built(BuiltValue::Bytes) => {
                let bytes = self.array(self.basic.u8, Const::Open(None));
                self.table.reference(false, bytes)
            }
            Literal::CText => {
                let text = self.std_type("ffi::CStr", Vec::new());
                self.table.reference(false, text)
            }
            Literal::Byte(_) => self.basic.u8,
            Literal::Char(_) => self.basic.char,
            Literal::Int {
                suffix: Some(own), ..
            }
            | Literal::Float {
                suffix: Some(own), ..
            } => match named(own) {
                Some(name) => self.table.builtin(name),
                None => self.hole(TypeGap::Unread),
            },
            Literal::Int { suffix: None, .. } => match self.shape(expected.any())? {
                Some(ty) if self.is_int(ty) => ty,
                Some(ty) if ty == self.basic.char => self.basic.u8,
                Some(ty) if self.is_address(ty) => self.basic.usize,
                _ => self.number_under(expected, false),
            },
            Literal::Float { suffix: None, .. } => match self.shape(expected.any())? {
                Some(ty) if self.is_float(ty) => ty,
                _ => self.number_under(expected, true),
            },
            Literal::Bool(_) | Literal::Built(BuiltValue::Flag) => self.basic.bool,
            Literal::Built(BuiltValue::Number) => self.basic.u32,
            Literal::Built(BuiltValue::MaybeText) => {
                let text = Ty::Reference(false, Ty::Builtin("str").into());
                self.std_type("option::Option", vec![text])
            }
            Literal::Unread => self.hole(TypeGap::Unread),
        })
    }

    /// `*const u8` and `fn()`.
    fn is_address(&self, ty: TyAt) -> bool {
        match self.kind(ty) {
            Kind::Pointer(_) => true,
            Kind::Other(rest) => matches!(self.table.rest(rest), Ty::Function { .. }),
            _ => false,
        }
    }

    /// A number without a suffix. If ploke does not know what the code around it says, rustc can have taken that.
    fn number_under(&mut self, expected: Expected, is_float: bool) -> TyAt {
        let ty = self.open_number(is_float);
        let Kind::Unknown(number) = self.kind(ty) else {
            unreachable!("it is new");
        };
        match expected {
            // It is converted to that, and then both are the same.
            Expected::Is(around) => {
                if let Kind::Unknown(around) = self.kind(around) {
                    self.touch_as(number, around);
                }
            }
            Expected::Cast(around) | Expected::Unsized(around) => {
                if self.is_withheld(around) {
                    let gap = self.gap_of(around);
                    self.withhold(ty, &gap);
                }
            }
            Expected::Nothing => {}
        }
        ty
    }

    /// Of several expressions, one runs. Each is its condition and its value.
    ///
    /// If the type around them is still open, it is that of all of them together, and no arm sees it: the first one would
    /// decide it alone. That a cast needs a type says nothing about one arm either
    /// (`Expectation::try_structurally_resolve_and_adjust_for_branches`).
    fn arms(
        &mut self,
        arms: &[(Option<ExprId>, ExprId)],
        expected: Expected,
        before: Ends,
    ) -> Found<TyAt> {
        let expected = match expected {
            Expected::Is(ty) => self
                .shape(Some(ty))?
                .map_or(Expected::Nothing, Expected::Is),
            Expected::Unsized(_) => expected,
            Expected::Cast(_) | Expected::Nothing => Expected::Nothing,
        };
        let mut types = self.place_of(expected.is());
        let mut ends = Ends::Yes;
        for (condition, value) in arms {
            self.ends = before;
            if let Some(condition) = condition {
                self.expr_as(*condition, self.basic.bool)?;
            }
            let ty = self.expr(*value, expected)?;
            self.join(&mut types, Some(*value), ty)?;
            ends = ends.min(self.ends);
        }
        self.ends = before.max(ends);
        Ok(match arms.is_empty() {
            true => self.basic.never,
            false => self.joined(types),
        })
    }

    /// The loop or block that a `break` leaves. The `'a` that a macro writes is not the `'a` around its call.
    fn left_by(&mut self, label: Option<Name>) -> Option<usize> {
        let mut loops = self.loops.iter();
        let found = loops.rposition(|own| match label {
            Some(_) => own.label == label,
            None => own.is_loop,
        });
        if found.is_none() {
            // It can be each of them.
            self.loops.iter_mut().for_each(|own| own.has_macro = true);
        }
        found
    }

    /// `expected` is what a `break` gives.
    fn in_loop(&mut self, label: Option<Name>, body: ExprId, expected: Expected) -> Found<Loop> {
        let before = self.ends;
        let values = self.place_of(expected.is());
        self.loops.push(Loop {
            label,
            is_loop: true,
            values,
            has_macro: false,
        });
        self.expr_as(body, self.basic.unit)?;
        self.ends = before;
        Ok(self.loops.pop().expect("it was put there above"))
    }

    /// What the elements of an array are where `around` is needed. `None` if that does not say it, or not yet.
    fn part_of_array(&mut self, around: Option<TyAt>) -> Found<Option<TyAt>> {
        let Some(ty) = self.shape(around)? else {
            return Ok(None);
        };
        match self.kind(ty) {
            Kind::Array | Kind::Slice => self.shape(Some(self.inner(ty))),
            Kind::Unknown(_) => {
                let gap = self.gap_of(ty);
                let look = |part| Look::List { around: ty, part };
                Ok(Some(self.hint_later(ty, gap, look)))
            }
            _ => Ok(None),
        }
    }

    fn range(
        &mut self,
        (start, end): (Option<ExprId>, Option<ExprId>),
        has_end: bool,
        expected: Expected,
    ) -> Found<TyAt> {
        let name = match (start, end, has_end) {
            (None, None, _) => return Ok(self.std_type("ops::RangeFull", Vec::new())),
            (Some(_), None, _) => "ops::RangeFrom",
            (None, Some(_), false) => "ops::RangeTo",
            (None, Some(_), true) => "ops::RangeToInclusive",
            (Some(_), Some(_), false) => "ops::Range",
            (Some(_), Some(_), true) => "ops::RangeInclusive",
        };
        // Its fields are converted to one type, as in a struct literal.
        let part = self.open();
        let part_tree = self.tree(part);
        let ty = self.std_type(name, vec![part_tree]);
        self.shaped_as(ty, expected)?;
        for id in start.into_iter().chain(end) {
            self.expr_as(id, part)?;
        }
        Ok(ty)
    }

    // ---- Calls ----

    /// A struct literal of type `ty` is what the place around it needs, if it can be that
    /// (`FnCtxt::check_expr_struct_fields`).
    fn shaped_as(&mut self, ty: TyAt, expected: Expected) -> Found<()> {
        if let Some(around) = self.shape(expected.is())? {
            if self.is_withheld(around) {
                if !self.unknowns_in(ty).is_empty() {
                    let gap = self.gap_of(around);
                    self.look_later(Look::Shaped { ty, around }, gap, &[ty]);
                }
            } else if let Some(wanted) = self.tried(ty, around, &[ty]) {
                self.equal(ty, wanted[0]);
            }
        }
        Ok(())
    }

    /// Arguments are converted to `inputs`, or to what these are if the call has to give an `expected`
    /// (`FnCtxt::check_argument_types`).
    fn args(&mut self, args: &[ExprId], callee: &Callee, expected: Expected) -> Found<()> {
        self.note_params(args, callee.of);
        let around = self.shape(expected.is())?;
        let inputs = match &callee.inputs {
            Some(inputs) if inputs.len() == args.len() => inputs.clone(),
            _ if args.is_empty() => return Ok(()),
            _ => {
                let gap = match self.is_withheld(callee.output) {
                    true => self.gap_of(callee.output),
                    false => TypeGap::Std,
                };
                // One of the arguments can say what the call gives.
                self.withhold(callee.output, &gap);
                for arg in args {
                    let input = self.hole(gap.clone());
                    self.expr_as(*arg, input)?;
                }
                return Ok(());
            }
        };
        let wanted = self.wanted_for(around, callee.output, &inputs);
        // What closures take is often said by the other arguments.
        for is_closure in [false, true] {
            for (at, arg) in args.iter().enumerate() {
                if matches!(self.code[*arg], Expr::Closure(_)) != is_closure {
                    continue;
                }
                let Some(wanted) = wanted.as_ref().map(|wanted| wanted[at]) else {
                    self.expr_as(*arg, inputs[at])?;
                    continue;
                };
                let around = around.expect("it said what `wanted` is");
                match self.is_hint(wanted, around)? {
                    // `Box::new(Lamp)` for a `Box<dyn Shape>` takes a `Lamp`.
                    Some(true) => {
                        let own = self.expr(*arg, Expected::Unsized(wanted))?;
                        self.convert_value(Some(*arg), own, inputs[at])?;
                    }
                    Some(false) => {
                        self.expr_as(*arg, wanted)?;
                        self.equal(inputs[at], wanted);
                    }
                    None => {
                        let gap = self.gap_of_part(wanted);
                        self.withhold(inputs[at], &gap);
                        self.expr_as(*arg, inputs[at])?;
                    }
                }
            }
        }
        Ok(())
    }

    /// What the arguments have to be, if the call has to give an `around`. `None` if that says nothing, or not yet.
    fn wanted_for(
        &mut self,
        around: Option<TyAt>,
        output: TyAt,
        inputs: &[TyAt],
    ) -> Option<Vec<TyAt>> {
        let around = around?;
        if self.is_withheld(around) {
            let gap = self.gap_of(around);
            let look = Look::Hint {
                around,
                output,
                inputs: inputs.to_vec(),
            };
            if !self.unknowns_in(output).is_empty() {
                self.look_later(look, gap, &[output]);
            }
            return None;
        }
        let wanted = self.tried(output, around, inputs)?;
        let pairs = inputs.iter().zip(wanted);
        let wanted = pairs.map(|(ty, wanted)| self.changed(*ty, wanted));
        Some(wanted.collect())
    }

    /// Whether `ty`, which an `around` says of an argument, is only a hint. `None` if nobody can tell.
    fn is_hint(&mut self, ty: TyAt, around: TyAt) -> Found<Option<bool>> {
        Ok(match self.has_size(ty)? {
            Some(true) => Some(false),
            _ if self.can_be_unsized(ty, around)? == Some(false) => Some(false),
            Some(false) => Some(true),
            None => None,
        })
    }

    /// The arguments of a call, where it is not known yet what is called.
    fn args_later(&mut self, args: &[ExprId], inputs: &[TyAt]) -> Found<()> {
        for is_closure in [false, true] {
            for (arg, input) in args.iter().zip(inputs) {
                if matches!(self.code[*arg], Expr::Closure(_)) == is_closure {
                    self.expr_as(*arg, *input)?;
                }
            }
        }
        Ok(())
    }

    /// Something is called that is known as soon as a part of `of` is.
    fn call_later(
        &mut self,
        (args, of): (&[ExprId], TyAt),
        gap: TypeGap,
        expected: Expected,
        look: impl FnOnce(Place) -> Look,
    ) -> Found<TyAt> {
        let inputs: Vec<_> = args.iter().map(|_| self.open()).collect();
        let given = self.open();
        let mut touches = vec![of, given];
        touches.extend(&inputs);
        let place = Place {
            args: args.to_vec(),
            inputs: inputs.clone(),
            given,
            around: expected.is(),
        };
        self.look_later(look(place), gap, &touches);
        self.args_later(args, &inputs)?;
        Ok(given)
    }

    fn call(&mut self, id: CallId, expected: Expected) -> Found<TyAt> {
        let call = &self.code[id];
        let ty = match &self.code[call.callee] {
            Expr::Path(path) if !self.meant.locals.contains_key(path) => {
                let ty = self.hole(TypeGap::Callee);
                self.exprs[self.code.number_of(call.callee)] = Some(ty);
                match self.value(*path)? {
                    Ok(Value::Called(callee, of, _)) => {
                        if let FunctionOf::Declared(SchemeOf::Std(item)) = of {
                            self.hands(self.code.place_of(*path), item, &callee);
                        }
                        self.args(&call.args, &callee, expected)?;
                        return Ok(callee.output);
                    }
                    // `HOOK()`
                    Ok(Value::Is(ty)) => {
                        self.exprs[self.code.number_of(call.callee)] = Some(ty);
                        ty
                    }
                    Err(gap) => {
                        let callee = Callee::unknown(self.hole(gap));
                        self.args(&call.args, &callee, expected)?;
                        return Ok(callee.output);
                    }
                }
            }
            _ => self.free(call.callee)?,
        };
        let callee = match self.called(call.callee, ty, call.args.len())? {
            Ok(callee) => callee,
            Err(gap) if self.unknowns_in(ty).is_empty() => Callee::unknown(self.hole(gap)),
            Err(gap) => {
                let of = call.callee;
                let look = |place| Look::Value { of, ty, place };
                return self.call_later((&call.args, ty), gap, expected, look);
            }
        };
        self.args(&call.args, &callee, expected)?;
        Ok(callee.output)
    }

    /// What is called with the value of `of`, or why that is not known.
    fn called(&mut self, of: ExprId, ty: TyAt, count: usize) -> Found<Result<Callee, TypeGap>> {
        let mut ty = self.known(ty)?;
        let mut refs = 0;
        while let Kind::Reference(_) = self.kind(ty) {
            ty = self.known(self.inner(ty))?;
            refs += 1;
        }
        let (inputs, output) = match self.kind(ty) {
            Kind::Other(rest) if matches!(self.table.rest(rest), Ty::Function { .. }) => {
                let mut types: Vec<_> = self.table.types(ty).collect();
                let output = types.pop().expect("a function gives something");
                (Some(types), output)
            }
            Kind::Code(_) => {
                let (inputs, output) = self.signature(ty);
                (Some(inputs), output)
            }
            Kind::Unknown(_) => {
                let gap = self.gap_of(ty);
                self.turned.insert(of, Turned::Steps(gap.clone()));
                return Ok(Err(gap));
            }
            _ => return self.called_by_trait((of, ty, refs), count),
        };
        self.turned.remove(&of);
        Ok(Ok(Callee {
            inputs,
            ..Callee::unknown(output)
        }))
    }

    /// What `x.name()` calls for an `x` of type `of`, all of which is asked before.
    fn method_of(&mut self, id: MethodCallId, of: TyAt) -> Found<FoundMethod> {
        let call = &self.code[id];
        // R8
        if self.is_unknown(of) && !self.is_number(of) {
            return Ok(FoundMethod {
                found: None,
                callee: Err(self.gap_of(of)),
            });
        }
        let name = MethodName {
            text: self.code.text(call.name),
            edition: call.edition,
        };
        let meant = self.meant;
        let args = meant.args.get(&id).map_or(&[][..], |args| &args[..]);
        let (found, callee) = self.method_for(of, name, args)?;
        if let Some(Callee {
            any_impl: Some(scheme),
            args,
            ..
        }) = &callee
        {
            self.any_impls.push(AnyImpl {
                id,
                site: self.site.clone(),
                scheme: scheme.clone(),
                args: args.clone(),
            });
        }
        if let Some(Callee {
            handed: Some(scheme),
            args,
            ..
        }) = &callee
        {
            self.hand(HandedAt::Method(id), scheme, args);
        }
        let callee = match callee {
            Some(callee) => {
                if let Answer::All(all) = &found
                    && let Some(method) = all.meant()
                    && let Some(item) = method.of_std
                    && (self.impls.lists_runs() || matches!(method.runs, Runs::Outside))
                {
                    self.hands(self.code.sign(id.expr()), item, &callee);
                }
                Ok(Callee {
                    of: callee.of.filter(|_| !call.has_lifetime),
                    ..callee
                })
            }
            None => Err(match &found {
                Answer::All(all) => TypeGap::of(all),
                Answer::AtLeast(some) => self.gap_from(some.gaps()),
            }),
        };
        Ok(FoundMethod {
            found: Some(found),
            callee,
        })
    }

    fn method_call(&mut self, id: MethodCallId, expected: Expected) -> Found<TyAt> {
        let args = &self.code[id].args;
        let of = self.free(self.code[id].of)?;
        let of = self.known_deep(of)?;
        let FoundMethod { found, callee } = self.method_of(id, of)?;
        let found = found.unwrap_or_else(|| {
            let doubt = match self.tree(of) {
                Ty::Open(id) => Doubt::Type(id),
                _ => unreachable!("it is unknown"),
            };
            Answer::new(Candidates::default(), vec![doubt])
        });
        let is_final = self.unknowns_in(of).is_empty();
        let at = self.calls.len();
        self.calls.push(Asked {
            id,
            site: self.site.clone(),
            of,
            found,
            is_final,
        });
        let callee = match callee {
            Ok(callee) => callee,
            Err(gap) if is_final => Callee::unknown(self.hole(gap)),
            // The call can say what is open in `x`.
            Err(gap) => {
                let look = |place| Look::Method(at, place);
                return self.call_later((args, of), gap, expected, look);
            }
        };
        self.args(args, &callee, expected)?;
        Ok(callee.output)
    }

    /// The type of `x.name`, where `x` is the value of `of`.
    fn field(&mut self, of: ExprId, ty: TyAt, name: Name) -> Found<Result<TyAt, TypeGap>> {
        let ty = self.known_deep(ty)?;
        let gap = match self.is_unknown(ty) {
            true => self.gap_of(ty),
            false => {
                let ty = self.tree(ty);
                match self.impls.field(&self.site, &ty, self.code.text(name))? {
                    FieldLookup::One { ty, by } => {
                        match by.is_empty() {
                            true => self.turned.remove(&of),
                            false => self.turned.insert(of, Turned::By(by)),
                        };
                        return Ok(Ok(self.take(&ty, &TypeGap::Written)));
                    }
                    FieldLookup::Unknown(doubts) => self.gap_from(&doubts),
                }
            }
        };
        self.turned.insert(of, Turned::Steps(gap.clone()));
        Ok(Err(gap))
    }

    /// The type that an operator of the language or its trait gives.
    fn operation(&mut self, of: TyAt, operation: Operation<'_>) -> Found<Result<TyAt, TypeGap>> {
        let of = self.known_deep(of)?;
        if self.is_unknown(of) {
            return Ok(Err(self.gap_of(of)));
        }
        let of = self.tree(of);
        let Outcome { ty, .. } = self.impls.operation(&self.site, &of, operation)?;
        Ok(match ty {
            Answer::All(ty) => Ok(self.take(&ty, &TypeGap::Written)),
            Answer::AtLeast(some) => {
                let gap = self.gap_from(some.gaps());
                match some.found {
                    Ty::Open(Some(OpenId::Code(number))) => Ok(self.table.unknown(number)),
                    Ty::Open(_) => Err(gap),
                    ty => Ok(self.take(&ty, &gap)),
                }
            }
        })
    }

    /// What a `for` over such a value gives each time.
    fn each(&mut self, over: TyAt) -> Found<Result<TyAt, TypeGap>> {
        let over = self.known(over)?;
        if self.is_withheld(over) {
            return Ok(Err(self.gap_of(over)));
        }
        let iter = self.given_by(over, ("iter::IntoIterator", None), "IntoIter");
        let item = self.given_by(iter, ("iter::Iterator", None), "Item");
        Ok(Ok(self.known(item)?))
    }

    /// `<ty as of_trait<other>>::name`
    fn given_by(&mut self, ty: TyAt, (of_trait, other): (&str, Option<TyAt>), name: &str) -> TyAt {
        let value = self.open();
        let (own, given) = (self.tree(ty), self.tree(value));
        let other = other.map(|other| Arg::Type(self.tree(other)));
        let of_trait = (of_trait, other.into_iter().collect());
        let goal = self.impls.given_by_std(own, of_trait, name, given);
        self.add_goal(goal);
        value
    }

    fn operator(&mut self, id: OperatorId, expected: Expected) -> Found<TyAt> {
        let own = &self.code[id];
        let kind = own.kind;
        let hint = match kind {
            OperatorKind::Not | OperatorKind::Neg => expected,
            _ => Expected::Nothing,
        };
        let of = self.expr(own.of, hint)?;
        match kind {
            OperatorKind::Deref
            | OperatorKind::Not
            | OperatorKind::Neg
            | OperatorKind::Try
            | OperatorKind::Await => {
                self.waits |= kind == OperatorKind::Await;
                return Ok(match self.unary(kind, of)? {
                    Ok(ty) => ty,
                    Err(gap) => {
                        self.given_when_known(&[of], gap, |given| Look::Unary { kind, of, given })
                    }
                });
            }
            OperatorKind::Index => {
                let Some(at) = own.other else {
                    return Ok(self.hole(TypeGap::Missed));
                };
                let at = self.free(at)?;
                return Ok(match self.indexed(of, at)? {
                    Ok(ty) => ty,
                    Err(gap) => {
                        let look = |given| Look::Index { of, at, given };
                        self.given_when_known(&[of, at], gap, look)
                    }
                });
            }
            OperatorKind::Math(_)
            | OperatorKind::MathAssign(_)
            | OperatorKind::Equal(_)
            | OperatorKind::Order(_) => {}
        }
        let Some(other) = own.other else {
            return Ok(self.hole(TypeGap::Missed));
        };
        let left = self.known_deep(of)?;
        let right = self.open();
        if self.is_withheld(left) {
            let gap = self.gap_of(left);
            let given = self.operator_gives(id).unwrap_or_else(|| self.open());
            let look = Look::Binary {
                id,
                left,
                right,
                given,
            };
            self.look_later(look, gap, &[left, right, given]);
            self.expr_as(other, right)?;
            return Ok(given);
        }
        // The trait can say what the right side has to be. For `&u8 < x` it says that `x` is a reference, and by that `x` is
        // converted to one.
        let asked = match self.is_trait_first(id, left) {
            true => Some(self.ask_operator(id, left, right)),
            false => None,
        };
        self.note_operand(left, other);
        self.expr_as(other, right)?;
        let given = match asked {
            Some(asked) => {
                if self.is_scalar(left) {
                    // If the right side is not known, the goal still says what both are.
                    let _ = self.same_numbers(id, left, right)?;
                }
                asked
            }
            None => match self.numbers(id, left, right)? {
                Ok(ty) => return Ok(ty),
                Err(gap) => return Ok(self.numbers_later(id, (left, right), gap)),
            },
        };
        let given = self.operator_gives(id).or(given);
        Ok(given.unwrap_or(self.basic.unit))
    }

    /// What `*x`, `!x`, `-x`, `x?` and `x.await` give for an `x` of type `of`, or why that is not known.
    ///
    /// If a trait says it, it is a goal and not a question, since rustc also takes the output of the method as it is and proves
    /// the rest later (`lookup_method_for_operator`, `rustc_hir_typeck/src/method/mod.rs`): an unknown in `of` can get its
    /// type from code that follows.
    fn unary(&mut self, kind: OperatorKind, of: TyAt) -> Found<Result<TyAt, TypeGap>> {
        if kind == OperatorKind::Try {
            let given = Ty::Open(None);
            return self.operation(of, Operation::Try { given: &given });
        }
        let of = self.known(of)?;
        let (of_trait, name) = match kind {
            OperatorKind::Deref => match self.kind(of) {
                Kind::Reference(_) | Kind::Pointer(_) => return Ok(Ok(self.inner(of))),
                _ => ("ops::Deref", "Target"),
            },
            OperatorKind::Await => ("future::IntoFuture", "Output"),
            _ if self.is_number(of) || self.builtin(of) == Some("bool") => return Ok(Ok(of)),
            OperatorKind::Not => ("ops::Not", "Output"),
            _ => ("ops::Neg", "Output"),
        };
        Ok(match self.is_withheld(of) {
            true => Err(self.gap_of(of)),
            false => Ok(self.given_by(of, (of_trait, None), name)),
        })
    }

    /// What `x[i]` gives for an `x` of type `of` and an `i` of type `at`, or why that is not known.
    fn indexed(&mut self, of: TyAt, at: TyAt) -> Found<Result<TyAt, TypeGap>> {
        let of = self.known_deep(of)?;
        if self.is_unknown(of) {
            return Ok(Err(self.gap_of(of)));
        }
        let (at, step) = match self.index(of, at)? {
            Ok(found) => found,
            Err(gap) => return Ok(Err(gap)),
        };
        let at = self.known_deep(at)?;
        if let Some(step) = step
            && !self.unknowns_in(at).is_empty()
        {
            return Ok(Ok(self.given_by(step, ("ops::Index", Some(at)), "Output")));
        }
        let at = self.tree(at);
        let is_written = false;
        self.operation(
            of,
            Operation::Index {
                at: &at,
                is_written,
            },
        )
    }

    /// What a comparison or `a += b` gives, whatever the types are.
    fn operator_gives(&self, id: OperatorId) -> Option<TyAt> {
        match self.code[id].kind {
            OperatorKind::MathAssign(_) => Some(self.basic.unit),
            OperatorKind::Equal(_) | OperatorKind::Order(_) => Some(self.basic.bool),
            _ => None,
        }
    }

    /// As in rustc, one `&` does not count between numbers (`is_builtin_binop`).
    fn bare(&self, ty: TyAt) -> TyAt {
        match self.kind(ty) {
            Kind::Reference(_) => self.inner(ty),
            _ => ty,
        }
    }

    fn is_scalar(&self, ty: TyAt) -> bool {
        self.is_number(self.bare(ty))
    }

    /// Whether the trait is asked before the right side is read. Between numbers it does not count.
    fn is_trait_first(&self, id: OperatorId, left: TyAt) -> bool {
        let kind = self.code[id].kind;
        let is_compared = matches!(kind, OperatorKind::Equal(_) | OperatorKind::Order(_));
        !self.is_scalar(left) || (is_compared && self.bare(left) != left)
    }

    /// If both are numbers, they are the same, but for `<<` (R12). Says whether they are, or why that is not known.
    fn same_numbers(
        &mut self,
        id: OperatorId,
        left: TyAt,
        right: TyAt,
    ) -> Found<Result<bool, TypeGap>> {
        let right = self.known(right)?;
        let right = self.bare(right);
        let right = self.known(right)?;
        if !self.is_number(right) {
            return Ok(match self.is_withheld(right) {
                true => Err(self.gap_of(right)),
                false => Ok(false),
            });
        }
        let is_shift = matches!(
            self.code[id].kind,
            OperatorKind::Math(MathOp::Shl | MathOp::Shr)
                | OperatorKind::MathAssign(MathOp::Shl | MathOp::Shr)
        );
        if !is_shift {
            self.equal(self.bare(left), right);
        }
        Ok(Ok(true))
    }

    /// What an operator gives whose left side is a number, or why that is not known.
    fn numbers(&mut self, id: OperatorId, left: TyAt, right: TyAt) -> Found<Result<TyAt, TypeGap>> {
        let given = self.operator_gives(id);
        Ok(match self.same_numbers(id, left, right)? {
            Err(gap) => Err(gap),
            Ok(true) => Ok(given.unwrap_or(self.bare(left))),
            Ok(false) => {
                let asked = self.ask_operator(id, left, right);
                Ok(given.or(asked).unwrap_or(self.basic.unit))
            }
        })
    }

    /// The same where the right side is not known yet.
    fn numbers_later(&mut self, id: OperatorId, (left, right): (TyAt, TyAt), gap: TypeGap) -> TyAt {
        let given = self.operator_gives(id).unwrap_or_else(|| self.open());
        let look = Look::Numbers {
            id,
            left,
            right,
            given,
        };
        // The right side waits for its own conversion.
        self.look_later(look, gap, &[left, given]);
        given
    }

    /// `left: Add<right>`, and what it gives.
    fn ask_operator(&mut self, id: OperatorId, left: TyAt, right: TyAt) -> Option<TyAt> {
        let of_trait = match self.code[id].kind {
            OperatorKind::Math(op) => {
                let of_trait = impls::math(op).0;
                return Some(self.given_by(left, (of_trait, Some(right)), "Output"));
            }
            OperatorKind::MathAssign(op) => impls::math_assign(op).0,
            OperatorKind::Equal(_) => "cmp::PartialEq",
            OperatorKind::Order(_) => "cmp::PartialOrd",
            _ => unreachable!("it has a right side"),
        };
        let (own, other) = (self.tree(left), self.tree(right));
        let goal = self
            .impls
            .goal_of_std(own, of_trait, vec![Arg::Type(other)]);
        self.add_goal(goal);
        None
    }

    /// What the index of `x[i]` is converted to, and the type that has the `Index`, if the index is still open. As in rustc
    /// (`check_expr_index`, `rustc_hir_typeck/src/expr.rs`), the type is chosen before the index says anything, and it is
    /// asked for an open type: one impl says what the index is, and with several the index is what it is.
    #[allow(clippy::type_complexity)]
    fn index(&mut self, of: TyAt, at: TyAt) -> Found<Result<(TyAt, Option<TyAt>), TypeGap>> {
        if self.unknowns_in(at).is_empty() {
            return Ok(Ok((at, None)));
        }
        let of = self.tree(of);
        let (own, question) = self.question(at);
        let step = self
            .impls
            .index_step(&self.site, &of, (&own, &question.vars))?;
        let step = match step {
            Ok(step) => step,
            Err(doubts) => return Ok(Err(self.gap_from(&doubts))),
        };
        if matches!(step, Ty::Array(..) | Ty::Slice(_)) && self.open_kind(at) == Some(VarKind::Int)
        {
            self.equal(at, self.basic.usize);
            return Ok(Ok((at, None)));
        }
        let place = self.take(&step, &TypeGap::Later);
        let input = self.open();
        let other = Arg::Type(self.tree(input));
        let goal = self.impls.goal_of_std(step, "ops::Index", vec![other]);
        let is_known = self.learn(goal.clone())?;
        self.coerce(at, input)?;
        if !is_known {
            self.add_goal(goal);
        }
        Ok(Ok((input, Some(place))))
    }

    fn literal_of(
        &mut self,
        path: PathId,
        fields: &[(Name, ExprId)],
        rest: Option<ExprId>,
        expected: Expected,
    ) -> Found<TyAt> {
        let meant = self.meant;
        let ty = match meant.constructor(path) {
            Ok(own) => self.take(&own.of, &TypeGap::Later),
            Err(gap) => self.hole(gap),
        };
        self.shaped_as(ty, expected)?;
        let types = self.fields_in(path, ty)?;
        for (name, value) in fields {
            let ty = self.field_of(&types, self.code.text(*name));
            self.wanted.insert(*value, Wanted::Field(path, *name));
            self.expr_as(*value, ty)?;
        }
        if let Some(rest) = rest {
            self.expr_as(rest, ty)?;
        }
        Ok(ty)
    }

    fn field_of(&mut self, types: &Result<Fields, TypeGap>, name: &str) -> TyAt {
        match types {
            Ok(types) => match field_named(types, name) {
                Some(ty) => ty,
                None => self.hole(TypeGap::Missed),
            },
            Err(gap) => self.hole(gap.clone()),
        }
    }

    // ---- Blocks ----

    /// Reads the code of a closure or `async` block, which is `id`, and notes that what it takes has to be found.
    fn take_in(
        &mut self,
        id: ExprId,
        parts: Parts,
        read: impl FnOnce(&mut Self) -> Found<()>,
    ) -> Found<()> {
        let (start, site) = (self.bound.len(), self.site.clone());
        self.taking += 1;
        read(self)?;
        self.taking -= 1;
        self.closures.push(Taking {
            id,
            site,
            inside: self.bound[start..].to_vec(),
            parts,
        });
        Ok(())
    }

    /// `of`: the expression that the block is.
    fn block_as(
        &mut self,
        of: ExprId,
        kind: BlockKind,
        id: BlockId,
        expected: Expected,
    ) -> Found<TyAt> {
        Ok(match kind {
            BlockKind::Plain | BlockKind::Unsafe | BlockKind::Const => self.block(id, expected)?,
            BlockKind::Labeled(label) => {
                let values = self.place_of(expected.is());
                self.loops.push(Loop {
                    label: Some(label),
                    is_loop: false,
                    values,
                    has_macro: false,
                });
                let before = self.ends;
                let ty = self.block(id, expected)?;
                let mut own = self.loops.pop().expect("it was put there above");
                if own.has_macro {
                    self.ends = before;
                    return Ok(self.hole(TypeGap::End));
                }
                if own.values.count() == 0 {
                    return Ok(ty);
                }
                self.ends = before;
                match self.code[id].statements.last() {
                    Some(Statement::Expr {
                        code,
                        end: StatementEnd::Value,
                    }) => self.join(&mut own.values, Some(*code), ty)?,
                    _ => self.join(&mut own.values, None, ty)?,
                }
                self.joined(own.values)
            }
            BlockKind::Async { .. } => {
                // What the place asks of it says nothing of its code (`deduce_sig_from_projection`).
                let (given, captures) = (self.open(), self.open_until(TypeGap::Captures));
                let parts = Parts {
                    kind: None,
                    is_late: false,
                    captures,
                };
                let waits = std::mem::take(&mut self.waits);
                self.take_in(of, parts, |typing| typing.block_apart(id, given))?;
                let waits = std::mem::replace(&mut self.waits, waits);
                let own = CodeId::async_block(self.code.number_of(of), waits);
                let parts = [captures, given].map(Part::Type);
                self.table.make(Kind::Code(own), &parts)
            }
            BlockKind::Try => {
                let given = self.hole(TypeGap::Async);
                self.block_apart(id, given)?;
                self.hole(TypeGap::Async)
            }
        })
    }

    fn block_apart(&mut self, id: BlockId, given: TyAt) -> Found<()> {
        let said = self.said.take();
        self.apart(given, |typing| {
            let ty = typing.block(id, Expected::Is(given))?;
            typing.coerce(ty, given)
        })?;
        self.said = said;
        Ok(())
    }

    /// For code with a `return` of its own.
    fn apart<T>(&mut self, given: TyAt, run: impl FnOnce(&mut Self) -> Found<T>) -> Found<T> {
        let given = std::mem::replace(&mut self.given, given);
        let loops = std::mem::take(&mut self.loops);
        let ends = std::mem::replace(&mut self.ends, Ends::No);
        let found = run(self)?;
        (self.given, self.loops, self.ends) = (given, loops, ends);
        Ok(found)
    }

    fn block(&mut self, id: BlockId, expected: Expected) -> Found<TyAt> {
        let site = match self.meant.sites.get(&id) {
            Some(site) => std::mem::replace(&mut self.site, site.clone()),
            None => self.site.clone(),
        };
        let Block { statements, .. } = &self.code[id];
        let mut tail = None;
        for statement in statements {
            match statement {
                Statement::Let {
                    pat,
                    ty,
                    value,
                    other,
                } => {
                    if let (Some(ty), Some(value)) = (ty, value) {
                        self.note_said(*value, *ty);
                    }
                    match (ty, value) {
                        (Some(ty), _) => self.note_life(*pat, self.life_written(*ty, Life::New)),
                        (None, Some(_)) => self.note_life(*pat, Life::New),
                        (None, None) => {}
                    }
                    let written = ty.map(|ty| self.written(ty));
                    let found = match (value, written) {
                        (Some(value), Some(ty)) => Some(self.expr_as(*value, ty)?),
                        (Some(value), None) => Some(self.free(*value)?),
                        (None, _) => None,
                    };
                    if let Some(other) = other {
                        let before = self.ends;
                        self.expr_as(*other, self.basic.never)?;
                        self.ends = before;
                    }
                    let ty = match (written, found) {
                        (Some(ty), _) => ty,
                        (None, Some(ty)) if self.kind(ty) == Kind::Never => self.never_comes(),
                        (None, Some(ty)) => ty,
                        (None, None) => self.open(),
                    };
                    self.pat(*pat, ty, Taken::Moved)?;
                }
                Statement::Expr {
                    code,
                    end: StatementEnd::Semicolon,
                } => {
                    self.free(*code)?;
                }
                // `if x {}` among other statements
                Statement::Expr {
                    code,
                    end: StatementEnd::Block,
                } => {
                    self.expr_as(*code, self.basic.unit)?;
                }
                Statement::Expr {
                    code,
                    end: StatementEnd::Value,
                } => {
                    tail = Some(match expected.is() {
                        Some(ty) => {
                            self.expr_as(*code, ty)?;
                            ty
                        }
                        // It is converted to what the block is, and that is not said yet (`check_expr_block`,
                        // `rustc_hir_typeck/src/fn_ctxt/checks.rs`).
                        None => match self.expr(*code, expected)? {
                            ty if self.kind(ty) == Kind::Never => self.never_comes(),
                            ty => ty,
                        },
                    });
                }
                // `macro_rules!`
                Statement::Macro(_) => {}
            }
        }
        self.site = site;
        Ok(match (tail, self.ends) {
            (Some(ty), _) => ty,
            (None, Ends::No) => self.basic.unit,
            (None, Ends::Yes) => self.basic.never,
            (None, Ends::Maybe) => self.hole(TypeGap::End),
        })
    }

    /// A closure takes what is written, and what the place asks (`check_expr_closure`, `rustc_hir_typeck/src/closure.rs`). Its
    /// code is read with that.
    fn closure(&mut self, id: ExprId, own: &Closure, expected: Expected) -> Found<TyAt> {
        let Closure {
            params,
            output,
            is_async,
            is_move: _,
            body,
        } = own;
        let (asked, gap) = match expected.any() {
            _ if *is_async => (CallAsked::NOTHING, Some(TypeGap::Closure)),
            Some(place) => self.asked_at(place)?,
            None => (CallAsked::NOTHING, None),
        };
        // What the place asks is looked at again when it is known.
        let later = match (&gap, expected.any()) {
            (Some(gap), Some(place)) if !is_async && !self.unknowns_in(place).is_empty() => {
                let kind = self.open_until(TypeGap::Captures);
                let types: Vec<_> = (0..=params.len()).map(|_| self.open()).collect();
                let (given, params) = types.split_first().expect("one is for the output");
                let look = Look::Closure {
                    place,
                    kind,
                    params: params.to_vec(),
                    given: *given,
                };
                let touches: Vec<_> = types.iter().copied().chain([kind]).collect();
                self.look_later(look, gap.clone(), &touches);
                Some((kind, types))
            }
            _ => None,
        };
        let kind = match (asked.kind, &gap) {
            // Nothing can ask for more.
            (Some(kind @ CallKind::Fn), _) | (Some(kind), None) => {
                self.table.builtin(kind.builtin())
            }
            (_, Some(gap)) => match &later {
                Some((kind, _)) => *kind,
                None => self.hole(gap.clone()),
            },
            // What its code does decides it.
            (None, None) => self.open_until(TypeGap::Captures),
        };
        let captures = self.open_until(TypeGap::Captures);
        let parts = Parts {
            kind: (later.is_some() || self.is_open(kind)).then_some(kind),
            is_late: later.is_some(),
            captures,
        };
        let inputs = asked.inputs.as_ref();
        let inputs = inputs.filter(|inputs| inputs.len() == params.len());
        let mut types = Vec::new();
        let later = later.map(|(_, types)| types);
        let later = |at: usize| later.as_ref().map(|types| types[at]);
        let given = self.said(*output, asked.output.as_ref(), (&gap, later(0)));
        let mut read = |typing: &mut Self| {
            for (at, Param { pat, ty }) in params.iter().enumerate() {
                if let (Some(ty), None) = (ty, inputs) {
                    typing.note_life(*pat, typing.life_written(*ty, Life::Unknown));
                }
                let asked = inputs.map(|inputs| &inputs[at]);
                let ty = typing.said(*ty, asked, (&gap, later(at + 1)));
                typing.pat(*pat, ty, Taken::Moved)?;
                types.push(ty);
            }
            // Of a type that the place asks for too, rustc takes the lifetimes that are there.
            let output = output.filter(|_| asked.output.is_none());
            if let Some(written) = output {
                typing.note_said(*body, written);
            }
            let said = std::mem::replace(&mut typing.said, output);
            typing.apart(given, |typing| typing.expr_as(*body, given).map(|_| ()))?;
            typing.said = said;
            Ok(())
        };
        if *is_async {
            read(self)?;
            return Ok(self.hole(TypeGap::Closure));
        }
        let waits = self.waits;
        self.take_in(id, parts, read)?;
        self.waits = waits;
        let parts = [kind, captures, given].into_iter().chain(types);
        let parts: Vec<_> = parts.map(Part::Type).collect();
        let own = CodeId::closure(self.code.number_of(id), &asked);
        Ok(self.table.make(Kind::Code(own), &parts))
    }

    /// What a closure takes or returns. If nothing says it, the rest of the code does, but for a `gap`. `later`: what stands
    /// for it until the place is known.
    fn said(
        &mut self,
        written: Option<TypeRefId>,
        asked: Option<&Ty>,
        (gap, later): (&Option<TypeGap>, Option<TyAt>),
    ) -> TyAt {
        let written = written.map(|ty| self.written(ty));
        let asked = asked.map(|ty| self.take(ty, &TypeGap::Written)).or(later);
        match (written, asked, gap) {
            (Some(written), Some(asked), _) => {
                self.equal(written, asked);
                written
            }
            (Some(ty), None, _) | (None, Some(ty), _) => ty,
            (None, None, Some(gap)) => self.hole(gap.clone()),
            (None, None, None) => self.open(),
        }
    }

    // ---- Patterns ----

    /// Gives a type to each name in the pattern (`rustc_hir_typeck::pat`).
    fn pat(&mut self, id: PatId, ty: TyAt, taken: Taken) -> Found<()> {
        let code = self.code;
        match &code[id] {
            Pat::Bind {
                local,
                is_plain: _,
                inner,
            } => {
                if self.meant.constants.contains(&id) {
                    return Ok(());
                }
                let own = &code[*local];
                let ty_of_name = match taken {
                    _ if own.is_ref => self.table.reference(own.is_mut, ty),
                    // `mut x` takes the value as it is, also behind a `&`.
                    Taken::Borrowed { is_mut } if !own.is_mut => self.table.reference(is_mut, ty),
                    Taken::Borrowed { .. } | Taken::Moved => ty,
                };
                // `A(x) | B(x)`, or a pattern that is looked at again.
                let before = self.locals[code.number_of(*local)];
                if self.taking > 0 && before.is_none() {
                    self.bound.push(*local);
                }
                self.locals[code.number_of(*local)] = Some(ty_of_name);
                if let Some(before) = before {
                    self.equal(before, ty_of_name);
                }
                match inner {
                    Some(inner) => self.pat(*inner, ty, taken),
                    None => Ok(()),
                }
            }
            Pat::TupleStruct(path, parts) => {
                let (ty, taken) = self.through(ty, taken)?;
                if self.is_withheld(ty) {
                    return self.pat_later(id, ty, taken);
                }
                let fields = self.fields_in(*path, ty)?;
                let types = fields.map(|fields| fields.into_iter().map(|(_, ty)| ty).collect());
                self.parts(parts, types, taken)
            }
            Pat::Struct(path, parts) => {
                let (ty, taken) = self.through(ty, taken)?;
                if self.is_withheld(ty) {
                    return self.pat_later(id, ty, taken);
                }
                let fields = self.fields_in(*path, ty)?;
                for (name, part) in parts {
                    let own = self.field_of(&fields, code.text(*name));
                    self.pat(*part, own, taken)?;
                }
                Ok(())
            }
            Pat::Tuple(parts) => {
                let (ty, taken) = self.through(ty, taken)?;
                if self.is_withheld(ty) {
                    return self.pat_later(id, ty, taken);
                }
                let has_rest = parts.iter().any(|part| matches!(code[*part], Pat::Rest));
                let types = self.types_of_tuple(ty, parts.len(), has_rest);
                self.parts(parts, types, taken)
            }
            Pat::Slice(parts) => {
                let (ty, taken) = self.through(ty, taken)?;
                if self.is_withheld(ty) {
                    return self.pat_later(id, ty, taken);
                }
                let types = match self.table.kind(ty) {
                    Kind::Slice => Ok((self.inner(ty), ty)),
                    // The length of the rest is not written anywhere.
                    Kind::Array => {
                        let part = self.inner(ty);
                        let len = Const::Open(Some(OpenId::InCode(CodePlace::Rest(id))));
                        Ok((part, self.array(part, len)))
                    }
                    _ => Err(self.gap_of_part(ty)),
                };
                for own in parts {
                    let is_rest = match &code[*own] {
                        Pat::Bind { inner, .. } => {
                            inner.is_some_and(|inner| matches!(code[inner], Pat::Rest))
                        }
                        _ => false,
                    };
                    let ty = match &types {
                        Ok((_, rest)) if is_rest => *rest,
                        Ok((part, _)) => *part,
                        Err(gap) => self.hole(gap.clone()),
                    };
                    self.pat(*own, ty, taken)?;
                }
                Ok(())
            }
            Pat::Or(parts) => parts.iter().try_for_each(|part| self.pat(*part, ty, taken)),
            Pat::Ref(inner) => {
                let ty = self.known(ty)?;
                if self.is_withheld(ty) {
                    return self.pat_later(id, ty, taken);
                }
                let ty = match self.table.kind(ty) {
                    Kind::Reference(_) => self.inner(ty),
                    _ => {
                        let gap = self.gap_of_part(ty);
                        self.withhold(ty, &gap);
                        self.hole(gap)
                    }
                };
                self.pat(*inner, ty, Taken::Moved)
            }
            Pat::Value(value) => self.constant(*value, ty),
            Pat::Range { start, end, .. } => {
                let mut ends = start.iter().chain(end);
                ends.try_for_each(|value| self.constant(*value, ty))
            }
            Pat::Typed(inner, own) => {
                let own = self.written(*own);
                self.equal(own, ty);
                self.pat(*inner, own, taken)
            }
            Pat::Macro(call) => match code[*call].made {
                Expanded::Pat(made) => self.pat(made, ty, taken),
                // It was read there.
                _ if self.unknowns.is_choosing() => Ok(()),
                made => {
                    let hole = self.not_made(*call, made);
                    let gap = self.gap_of(hole);
                    self.withhold(ty, &gap);
                    Ok(())
                }
            },
            Pat::Path(path) => {
                let (ty, _) = self.through(ty, taken)?;
                let _ = self.fields_in(*path, ty)?;
                Ok(())
            }
            Pat::Unread => {
                self.withhold(ty, &TypeGap::Unread);
                Ok(())
            }
            Pat::Wild | Pat::Rest => Ok(()),
        }
    }

    /// A number or constant that a value is compared with.
    fn constant(&mut self, id: ExprId, ty: TyAt) -> Found<()> {
        let (ty, _) = self.through(ty, Taken::Moved)?;
        match &self.code[id] {
            Expr::Path(path) if !self.meant.values.contains_key(path) => {
                self.exprs[self.code.number_of(id)] = Some(ty);
            }
            _ => {
                let own = match self.exprs[self.code.number_of(id)] {
                    Some(own) => own,
                    None => self.free(id)?,
                };
                if self.is_withheld(ty) {
                    // It can be behind a `&` that nobody sees here.
                    let gap = self.gap_of(ty);
                    self.look_later(Look::Constant { own, ty }, gap, &[own]);
                } else if self.is_number(own) {
                    self.equal(own, ty);
                }
            }
        }
        Ok(())
    }

    /// `ty` without its `&`, as a pattern that is none looks through them.
    fn through(&mut self, ty: TyAt, taken: Taken) -> Found<(TyAt, Taken)> {
        let (mut ty, mut taken) = (self.known(ty)?, taken);
        while let Kind::Reference(is_mut) = self.table.kind(ty) {
            let was_mut = match taken {
                Taken::Moved => true,
                Taken::Borrowed { is_mut } => is_mut,
            };
            taken = Taken::Borrowed {
                is_mut: is_mut && was_mut,
            };
            ty = self.known(self.inner(ty))?;
        }
        Ok((ty, taken))
    }

    /// Why a part of a `ty` is not known.
    fn gap_of_part(&self, ty: TyAt) -> TypeGap {
        match self.kind(ty) {
            Kind::Unknown(_) => self.gap_of(ty),
            // Such as the enum of another package
            _ if self.is_outside(ty) => TypeGap::Package,
            _ => TypeGap::Missed,
        }
    }

    /// The fields of `ty` that `path` takes apart, or why nobody knows them.
    fn fields_in(&mut self, path: PathId, ty: TyAt) -> Found<Result<Fields, TypeGap>> {
        let meant = self.meant;
        let own = match meant.constructor(path) {
            Ok(own) => own,
            Err(gap) => {
                self.withhold(ty, &gap);
                return Ok(Err(gap));
            }
        };
        if self.is_open(ty) {
            let of = self.take(&own.of, &TypeGap::Later);
            self.equal(ty, of);
        }
        self.fields_with(own, ty)
    }

    fn fields_with(&mut self, own: &Constructor, ty: TyAt) -> Found<Result<Fields, TypeGap>> {
        if self.is_unknown(ty) {
            return Ok(Err(self.gap_of(ty)));
        }
        let whole = self.tree(ty);
        let Some(fields) = self.impls.fields_of(&whole, own.variant.as_deref())? else {
            return Ok(Err(match whole {
                Ty::Item(TypeKey::Std(_), _) => TypeGap::Std,
                _ => self.gap_of_part(ty),
            }));
        };
        let fields = match fields {
            Answer::All(fields) => fields.into_iter(),
            Answer::AtLeast(some) => return Ok(Err(self.gap_from(some.gaps()))),
        };
        let fields = fields.map(|(name, ty)| (name, self.take(&ty, &TypeGap::Written)));
        Ok(Ok(fields.collect()))
    }

    /// The parts of a tuple, where `..` stands for those that are left out.
    fn parts(
        &mut self,
        parts: &[PatId],
        types: Result<Vec<TyAt>, TypeGap>,
        taken: Taken,
    ) -> Found<()> {
        let is_rest = |id: &PatId| matches!(self.code[*id], Pat::Rest);
        let rest = parts.iter().position(is_rest);
        for (at, part) in parts.iter().enumerate() {
            if Some(at) != rest {
                let own = self.type_of_part(&types, at, (rest, parts.len()));
                self.pat(*part, own, taken)?;
            }
        }
        Ok(())
    }

    /// The types in a tuple that a pattern with `count` parts takes apart.
    fn types_of_tuple(
        &mut self,
        ty: TyAt,
        count: usize,
        has_rest: bool,
    ) -> Result<Vec<TyAt>, TypeGap> {
        if self.is_open(ty) && !has_rest {
            let types: Vec<_> = (0..count).map(|_| self.open()).collect();
            let own = self.table.tuple(types);
            self.equal(ty, own);
        }
        let ty = self.head(ty);
        match self.table.kind(ty) {
            Kind::Tuple => Ok(self.table.types(ty).collect()),
            _ => Err(self.gap_of_part(ty)),
        }
    }

    /// The type of the part at `at` of `count`. `rest`: where the `..` is.
    fn type_of_part(
        &mut self,
        types: &Result<Vec<TyAt>, TypeGap>,
        at: usize,
        (rest, count): (Option<usize>, usize),
    ) -> TyAt {
        let own = match types {
            Err(gap) => return self.hole(gap.clone()),
            // Counted from the end
            Ok(types) if rest.is_some_and(|rest| at > rest) => {
                let at = (types.len() + at).checked_sub(count);
                at.and_then(|at| types.get(at).copied())
            }
            Ok(types) => types.get(at).copied(),
        };
        own.unwrap_or_else(|| self.hole(TypeGap::Missed))
    }
}

/// The type of the field with this name or number.
fn field_named(fields: &Fields, name: &str) -> Option<TyAt> {
    let number = name.parse::<usize>().ok();
    let mut fields = fields.iter().enumerate();
    let found = fields.find(|(at, (own, _))| match own {
        Some(own) => own == name,
        None => Some(*at) == number,
    });
    found.map(|(_, (_, ty))| *ty)
}

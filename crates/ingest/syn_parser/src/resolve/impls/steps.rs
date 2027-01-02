//! What a function of `std` runs when it is used with certain types, by what its code does ([`Step`]).
//!
//! Its author did not know these types, so a step is a question: which `clone` is that of this `T`? Each has to have an answer.
//! If one has none, nothing is said of the whole call, and it stays one of a function that nobody has read.

use std::{cell::Cell, collections::HashSet};

use super::{
    AssocId, CodeSite, ImplKey, Impls,
    known::{StdItem, Step, StepArg},
    lives::Lives,
    methods::{Declared, Method, Runs, name_in_std},
    operation::{opened, without_vars},
    scheme::{Scheme, SchemeOf},
    solve::{By, Choice, Eval, Solver, Values},
    ty::{Arg, CodeOf, Const, Goal, Leaf, StdId, TraitKey, TraitRef, Ty, put_for},
};
use crate::error::SynParserError;

type Found<T> = Result<T, SynParserError>;

/// The most functions of `std` that one call is followed through.
const MOST: usize = 200;

/// What a function is used with, for each parameter of its [`Scheme`]. `None` if it is not known.
pub(super) type Given = Vec<Option<StepArg>>;

/// What a function of `std` runs. Each one of `std` in it has been read, so it is [`Runs::Nothing`].
#[derive(Debug, Default)]
pub struct Ran {
    pub methods: Vec<Method>,
    /// Where a value is dropped, if it was not moved away before.
    pub dropped: Vec<Method>,
}

/// The function that the types choose for a method of a trait.
enum Chosen {
    Own(AssocId),
    /// With what its parameters are.
    Std(StdItem, Given),
    /// The compiler makes it, and it calls these.
    Made(Vec<(StdItem, Given)>),
}

impl<'a> Impls<'a> {
    /// Whether the code of `std` is read now for its record: see [`Step`](super::known::Step).
    pub fn reads_source(&self) -> bool {
        self.links.known.is_of_source() && !self.lists_runs()
    }

    /// Whether the code of this function can say what it runs, or is to be read now.
    pub fn has_steps(&self, scheme: &Scheme) -> bool {
        match scheme.of {
            _ if self.reads_source() => true,
            SchemeOf::Std(item) => self.links.known.can_have_steps(item),
            SchemeOf::Function(_) | SchemeOf::Assoc(_) => false,
        }
    }

    /// What the function runs if its parameters are `args`. `None` if that is not all known.
    pub fn ran_by(
        &self,
        site: &CodeSite<'a>,
        scheme: &Scheme,
        args: Vec<Option<Arg>>,
    ) -> Found<Option<Ran>> {
        let SchemeOf::Std(item) = scheme.of else {
            return Ok(None);
        };
        // With the record of another release, no answer about `std` is whole.
        if self.release_doubt.is_some() || args.len() != scheme.params.len() {
            return Ok(None);
        }
        let given = args.into_iter().map(|arg| arg.map(StepArg::Is));
        self.ran_by_steps(site.known(), item, given.collect())
    }

    /// The same for a method of a trait or any other function of `std`, where `known` holds.
    pub(super) fn ran_by_steps(
        &self,
        known: &[Goal],
        item: StdItem,
        given: Given,
    ) -> Found<Option<Ran>> {
        // That list has each function of `std` itself, see `std_runs`.
        if self.lists_runs() {
            return Ok(None);
        }
        let mut ran = Ran::default();
        let (mut kept, mut given_away) = (Vec::new(), Vec::new());
        let mut seen = HashSet::new();
        let given = given.into_iter().map(|arg| arg.filter(is_known));
        let mut next = vec![(item, given.collect::<Given>())];
        while let Some((item, given)) = next.pop() {
            if !seen.insert((item, given.clone())) {
                continue;
            }
            if seen.len() > MOST {
                return Ok(None);
            }
            let (item, given) = match item {
                StdItem::OfTrait(id, at) => match self.chosen(known, (id, at), given)? {
                    None => return Ok(None),
                    Some(Chosen::Own(id)) => {
                        add(&mut ran.methods, self.read_method(item, Runs::One(id)));
                        continue;
                    }
                    Some(Chosen::Made(calls)) => {
                        add(&mut ran.methods, self.read_method(item, Runs::Nothing));
                        next.extend(calls);
                        continue;
                    }
                    Some(Chosen::Std(item, given)) => (item, given),
                },
                item => (item, given),
            };
            let Some(steps) = self.links.known.steps_of(item) else {
                return Ok(None);
            };
            add(&mut ran.methods, self.read_method(item, Runs::Nothing));
            let scheme = self.scheme(SchemeOf::Std(item))?;
            if scheme.params.len() != given.len() {
                return Ok(None);
            }
            let asked = |ty: &Ty| asked(&scheme.params, &given, ty);
            for step in steps {
                let is_given = matches!(step, Step::DropGiven(_));
                match step {
                    Step::Call(item, args) => {
                        let args = args
                            .iter()
                            .map(|arg| asked_arg(&scheme.params, &given, arg));
                        next.push((*item, args.collect()));
                    }
                    Step::Value(ty) => match asked(ty) {
                        // Its code counts where it stands or is named.
                        Some(StepArg::Function | StepArg::Closure(_)) => {}
                        Some(StepArg::Is(Arg::Type(ty))) if is_code(&ty) => {}
                        _ => return Ok(None),
                    },
                    Step::Drop(ty) | Step::DropGiven(ty) => {
                        // A function holds nothing. A closure drops what it holds, and a type is dropped as itself.
                        let types = match asked(ty) {
                            Some(StepArg::Function) => Vec::new(),
                            Some(StepArg::Closure(held)) => StepArg::held_types(&held),
                            Some(StepArg::Is(Arg::Type(ty))) => vec![ty],
                            _ => return Ok(None),
                        };
                        match is_given {
                            true => given_away.extend(types),
                            false => kept.extend(types),
                        }
                    }
                }
            }
        }
        for (types, is_given) in [(kept, false), (given_away, true)] {
            // As in `CodeValues::given`.
            if is_given && ran.dropped.is_empty() {
                break;
            }
            for ty in types {
                let mut solver = Solver::new(self, known);
                let (methods, gaps) = opened(self.drops_in(&mut solver, &ty)?);
                if !gaps.is_empty() {
                    return Ok(None);
                }
                for method in methods {
                    add(&mut ran.dropped, without_vars(method));
                }
            }
        }
        Ok(Some(ran))
    }

    /// The method of a trait of `std` for the types that it is used with: `Self`, those of the trait, and its own.
    fn chosen(
        &self,
        goals: &[Goal],
        (id, at): (StdId, u32),
        given: Given,
    ) -> Found<Option<Chosen>> {
        let known = self.links.known;
        let item = StdItem::OfTrait(id, at);
        let name = known.method_name(id, at as usize);
        let around = 1 + known.params_of_trait(id).len();
        let Some((of_trait, own)) = given.split_at_checked(around) else {
            return Ok(None);
        };
        let is_known = |arg: &Option<StepArg>| match arg {
            Some(StepArg::Is(arg)) => Some(arg.clone()),
            // A closure is no type that a trait could be for: its code counts where it stands.
            Some(StepArg::Function | StepArg::Closure(_)) | None => None,
        };
        let of_trait: Option<Vec<_>> = of_trait.iter().map(is_known).collect();
        let Some((Arg::Type(subject), args)) = of_trait
            .as_ref()
            .and_then(|all| Some((all.first()?, &all[1..])))
        else {
            return Ok(None);
        };
        let mut solver = Solver::new(self, goals);
        let subject = solver.normal(subject)?;
        let of_trait = TraitRef {
            key: TraitKey::Std(id),
            args: args.to_vec(),
            lives: Lives::NONE,
        };
        let (key, values, more) = match solver.choose(&subject, &of_trait)? {
            Choice::Found {
                by: By::Impl(key),
                values,
                more,
                ..
            } => (key, values, more),
            Choice::Found {
                by: By::Language, ..
            } => match self.impl_by_language(&mut solver, &subject, &of_trait)? {
                Some(own) => own,
                None => return Ok(self.made_clone(item, &subject)),
            },
            Choice::Found { by: By::Bound, .. } | Choice::No | Choice::Maybe(_) => return Ok(None),
        };
        if solver.prove(more)? != Eval::Yes {
            return Ok(None);
        }
        // What the trait has runs where the impl leaves the method out.
        let of_impl = match key {
            ImplKey::Own(id) if self.unread.in_impls.contains_key(&id) => return Ok(None),
            ImplKey::Own(id) => match self.given_by(id, name) {
                Some(own) => return Ok(Some(Chosen::Own(own))),
                None => None,
            },
            ImplKey::Std(id) => known.method_of_impl(id, name),
        };
        let Some(item) = of_impl else {
            return Ok(Some(Chosen::Std(item, given)));
        };
        let params = self.def(key).params.iter().map(|param| {
            let (Arg::Type(Ty::Param(key)) | Arg::Const(Const::Param(key))) = param else {
                return None;
            };
            let value = solver.resolve_arg(values.get(key)?);
            (!has_vars(&value)).then_some(StepArg::Is(value))
        });
        Ok(Some(Chosen::Std(
            item,
            params.chain(own.iter().cloned()).collect(),
        )))
    }

    /// The impl in the source of `std` where a rule of the solver has answered: `u8: Clone`. `None` if there is none, or several.
    fn impl_by_language(
        &self,
        solver: &mut Solver<'_, 'a>,
        of: &Ty,
        of_trait: &TraitRef,
    ) -> Found<Option<(ImplKey, Values, Vec<Goal>)>> {
        let TraitKey::Std(id) = of_trait.key else {
            return Ok(None);
        };
        let mut fitting = Vec::new();
        for def in self.links.known.impls_of(id, Some(of)) {
            let mark = solver.mark();
            // `impl<F: FnPtr> Ord for F` is none for a tuple.
            if !def.is_negative
                && let Some((_, more)) = solver.fit(def, of, of_trait)?
                && solver.prove(more)? != Eval::No
            {
                fitting.push(def);
            }
            solver.undo(mark);
        }
        let [def] = fitting[..] else {
            return Ok(None);
        };
        let mark = solver.mark();
        let found = solver.fit(def, of, of_trait)?;
        let is_sure = solver.is_sure_since(mark);
        Ok(found
            .filter(|_| is_sure)
            .map(|(values, more)| (def.key, values, more)))
    }

    /// For a tuple rustc makes the code of `clone`, a call for each field (`build_clone_shim` and `clone_fields`,
    /// `rustc_mir_transform/src/shim.rs`). It does so for closures too, whose fields are not asked here.
    fn made_clone(&self, item: StdItem, of: &Ty) -> Option<Chosen> {
        let (StdItem::OfTrait(id, at), Ty::Tuple(parts)) = (item, of) else {
            return None;
        };
        let known = self.links.known;
        if known.trait_of(id).std_path() != "clone::Clone"
            || known.method_name(id, at as usize) != "clone"
        {
            return None;
        }
        let calls = parts
            .iter()
            .map(|part| (item, vec![Some(StepArg::Is(Arg::Type(part.clone())))]));
        Some(Chosen::Made(calls.collect()))
    }

    /// A function of `std` by its path: that of the trait for a method of an impl.
    fn read_method(&self, item: StdItem, runs: Runs) -> Method {
        let known = self.links.known;
        let path = match item {
            StdItem::Function(id) | StdItem::Const(id) => known.path_of_function(id),
            StdItem::OfTrait(id, _) | StdItem::ConstOfTrait(id, _) => {
                let mut path = known.trait_of(id).full_path();
                path.push(known.name_of(item).to_string());
                path
            }
            StdItem::OfImpl(id, _) | StdItem::ConstOfImpl(id, _) => {
                let def = known.impl_of(id);
                let mut path = match &def.of_trait {
                    Some(TraitRef {
                        key: TraitKey::Std(id),
                        ..
                    }) => known.trait_of(*id).full_path(),
                    _ => match &name_in_std(&def.self_type, known).unwrap_or_default()[..] {
                        [own] => ["std", "primitive", own].map(str::to_string).to_vec(),
                        path => path.to_vec(),
                    },
                };
                path.push(known.name_of(item).to_string());
                path
            }
        };
        Method {
            declared: Declared::Outside(path),
            of_std: None,
            runs,
            by: Vec::new(),
            on: Ty::Open(None),
            of_trait: None,
            output: Ty::Open(None),
        }
    }
}

fn add(methods: &mut Vec<Method>, method: Method) {
    if !methods.contains(&method) {
        methods.push(method);
    }
}

/// The argument `arg` of a step, for who uses the function with `given`. `None` if it has a part that is not known.
fn asked_arg(params: &[Arg], given: &Given, arg: &StepArg) -> Option<StepArg> {
    Some(match arg {
        StepArg::Is(Arg::Type(ty)) => asked(params, given, ty)?,
        StepArg::Is(Arg::Const(value)) => asked_const(params, given, value)?,
        StepArg::Is(Arg::Open(_)) => arg.clone(),
        StepArg::Function => StepArg::Function,
        StepArg::Closure(held) => {
            let parts = held.iter().map(|part| asked_arg(params, given, part));
            StepArg::Closure(parts.collect::<Option<_>>()?)
        }
    })
}

/// The type `ty` of a step, for who uses the function with `given`. `None` if it has a part that is not known.
fn asked(params: &[Arg], given: &Given, ty: &Ty) -> Option<StepArg> {
    if let Some(at) = params
        .iter()
        .position(|own| matches!(own, Arg::Type(own) if own == ty))
    {
        return given[at].clone();
    }
    asked_ty(params, given, ty).map(|ty| StepArg::Is(Arg::Type(ty)))
}

fn asked_ty(params: &[Arg], given: &Given, ty: &Ty) -> Option<Ty> {
    let is_lost = Cell::new(false);
    let ty = ty.replace(&|leaf| put_in(params, given, &leaf, &is_lost));
    (!is_lost.get()).then_some(ty)
}

/// Whether all the parts of the argument are known, so that the question has an answer.
fn is_known(arg: &StepArg) -> bool {
    match arg {
        StepArg::Is(arg) => !has_vars(arg),
        StepArg::Function => true,
        StepArg::Closure(held) => held.iter().all(is_known),
    }
}

fn asked_const(params: &[Arg], given: &Given, value: &Const) -> Option<StepArg> {
    let is_lost = Cell::new(false);
    let value = value.replace(&|leaf| put_in(params, given, &leaf, &is_lost));
    (!is_lost.get()).then_some(StepArg::Is(Arg::Const(value)))
}

/// What stands for this parameter. Notes if nothing is known of it.
fn put_in(params: &[Arg], given: &Given, leaf: &Leaf<'_>, is_lost: &Cell<bool>) -> Option<Arg> {
    let of = (params.chunks(1)).position(|own| put_for(own, own, leaf).is_some())?;
    match &given[of] {
        Some(StepArg::Is(value)) => Some(value.clone()),
        // A closure inside a type is dropped as what it holds, and nothing else can be asked of it there: who calls it
        // finds a tuple, which is no function (`Step::Value`), and so the call stays open.
        Some(StepArg::Closure(held)) => Some(Arg::Type(Ty::Tuple(StepArg::held_types(held)))),
        Some(StepArg::Function) | None => {
            is_lost.set(true);
            None
        }
    }
}

fn has_vars(arg: &Arg) -> bool {
    match arg {
        Arg::Type(ty) => ty.without_vars() != *ty,
        Arg::Const(value) => matches!(value, Const::Var(_)),
        Arg::Open(_) => false,
    }
}

/// Whether a value of this type is a function or closure of this package, or a reference to one: its code counts where it
/// stands.
fn is_code(ty: &Ty) -> bool {
    match ty {
        Ty::Reference(_, inner) => is_code(inner),
        Ty::Code(own) => matches!(own.id.of, CodeOf::Closure | CodeOf::Function { .. }),
        _ => false,
    }
}

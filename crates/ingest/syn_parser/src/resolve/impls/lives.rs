//! What the types here leave out of lifetimes, where rustc looks at them when it chooses an impl.
//!
//! `F: Fn(&u8)` asks for a function that takes the reference for every lifetime. `fn(&u8)` does, and `fn(&'a u8)` does not:
//! its `'a` is one lifetime, which somebody else has chosen. rustc puts a lifetime that equals no other in place of the one in
//! the bound, and what makes it equal to another one does not fit (`leak_check` in
//! `rustc_infer/src/infer/region_constraints/leak_check.rs`). The same holds for `for<'a> T: Shape<'a>` and
//! `impl Shape<'static> for Lamp`.
//!
//! Only counts are kept, not which lifetime stands where. So the answer to "does it hold for every lifetime" is "yes" or "not
//! known", never "no".

use std::collections::{HashMap, HashSet};

use super::{
    ImplDef,
    lower::{Links, Lowered, Place, params_of},
    ty::{Arg, AssocOf, CodeId, CodeOf, Goal, TraitRef, Ty},
};
use crate::parser::{
    nodes::{AnyTypeId, ImplNode, OrdinaryTypeUseId, ParamData, TypeDefNode},
    type_nodes::{
        AssocValue, Bound, FunctionTypeNode, GenericArg, GenericArgs, SegmentArgs, TypeNode,
    },
    types::{GenericParamKind, GenericParamNode},
};

/// The lifetimes in a `fn(..)`, or in a bound such as `Fn(..)` or `for<'a> T: Shape<'a>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Lives {
    /// How many it brings itself: those in `for<..>` and those without a name in `fn(&u8)`.
    own: u8,
    /// In how many places these stand, without what the function returns.
    places: u8,
    /// One is of somebody else: `'static`, or `'a` of the function around.
    has_other: bool,
    /// What the function returns.
    output: Output,
    /// Whether the source was there to look at.
    is_seen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Output {
    has_own: bool,
    has_other: bool,
}

impl Lives {
    pub(super) const NONE: Self = Self {
        own: 0,
        places: 0,
        has_other: false,
        output: Output {
            has_own: false,
            has_other: false,
        },
        is_seen: true,
    };

    /// Of something in the record of `std`, which does not keep them.
    pub(super) const UNSEEN: Self = Self {
        is_seen: false,
        ..Self::NONE
    };

    /// Of what a goal for every lifetime asks further. Which places its lifetimes have there is not known.
    pub(super) const SOME: Self = Self {
        own: 1,
        ..Self::UNSEEN
    };

    /// Of a trait with `args` in the record of `std`. It is taken as one for every lifetime if it can be `Fn(&T)`. That
    /// `for<'a> T: Shape<'a>` stands in `std` is not seen.
    pub(super) fn in_record(args: &[Arg]) -> Self {
        match args {
            [Arg::Type(inputs @ Ty::Tuple(_))] if inputs.has_lives() => Self::SOME,
            _ => Self::NONE,
        }
    }

    pub(super) fn with_other(self) -> Self {
        Self {
            has_other: true,
            ..self
        }
    }

    /// Of what is above a bound with these: `above` as it is written there, `is_same` if it takes the same arguments.
    pub(super) fn of_above(self, above: Self, is_same: bool) -> Self {
        match (self.own > 0, is_same) {
            (true, true) => self,
            (true, false) => Self::SOME,
            (false, _) => above,
        }
    }

    /// Without those of somebody else. They fit if the types do: rustc compares them after it has chosen.
    fn without_other(self) -> Self {
        Self {
            has_other: false,
            output: Output {
                has_other: false,
                ..self.output
            },
            ..self
        }
    }

    /// Whether each lifetime can be any other, on its own.
    fn is_free(self) -> bool {
        self.is_seen && !self.has_other && self.own == self.places
    }

    /// Whether two function types that are the same without lifetimes are known to be so with them.
    pub(super) fn are_same(a: Self, b: Self) -> bool {
        let is_plain = |of: Self| of.own == 0 && of.is_seen;
        let is_whole = a.own == 1 || a.own == a.places && !a.output.has_own;
        let has_other = a.has_other || a.output.has_other;
        is_plain(a) && is_plain(b) || a == b && a.is_seen && is_whole && !has_other
    }
}

impl TraitRef {
    /// Whether it has to hold for every lifetime.
    pub(super) fn is_for_all(&self) -> bool {
        self.lives.own > 0
    }

    /// Whether something with `fact`, which fits without lifetimes, is known to fit with them.
    pub(super) fn is_met_by(&self, fact: Lives) -> bool {
        // `fn(&'a Buffer<'a>)` for `Fn(&'x Buffer<'x>)`: with one lifetime there is only one way to have as many places.
        let is_one = |of: Lives| of.is_seen && of.own == 1 && !of.has_other;
        let is_same = is_one(self.lives) && is_one(fact) && self.lives.places == fact.places;
        !self.is_for_all() || fact.is_free() || is_same
    }

    /// The same for a closure or function. What a closure takes comes from a bound, and it takes that for every lifetime that the
    /// bound names.
    pub(super) fn is_met_by_code(&self, id: CodeId) -> bool {
        self.is_as_closure(id) || self.is_met_by(id.lives)
    }

    fn is_as_closure(&self, id: CodeId) -> bool {
        id.of == CodeOf::Closure && self.lives.without_other() == id.lives.without_other()
    }

    /// The same for the header of an impl that fits `ty` with this trait.
    pub(super) fn is_met_by_impl(&self, ty: &Ty, def: &ImplDef) -> bool {
        let of = self.lives;
        // `impl<'a> Shape<'a> for Lamp<'a>` for `for<'x> Lamp<'x>: Shape<'x>`: there is nothing else to be equal to.
        let is_alone = of.own == 1 && of.is_seen && !of.has_other && !ty.has_lives();
        !self.is_for_all()
            || def.lives.is_seen && !def.lives.has_other && is_alone
            || def.lives.is_free() && !def.has_repeated_param()
    }

    /// What `def` asks if this trait is asked of a type: `written` is what stands there, and `goal` the same with this type.
    /// What is asked for every lifetime is so further on: `impl<A, F: Fn<A>> Fn<A> for &F`.
    pub(super) fn asked_further(&self, written: &Goal, goal: Goal, def: &ImplDef) -> Goal {
        match written.of_trait() {
            Some(of) if self.is_for_all() => {
                let is_same = is_as_header(of, def);
                goal.with_lives(&|of| self.lives.of_above(of.lives, is_same))
            }
            _ => goal,
        }
    }

    /// The same for a type that `def` gives, such as `<F as FnOnce<A>>::Output`.
    pub(super) fn given_further(&self, written: &Ty, ty: Ty, def: &ImplDef) -> Ty {
        match (written, ty) {
            (Ty::Assoc(written), Ty::Assoc(mut of)) if self.is_for_all() => {
                let is_same = is_as_header(&written.of_trait, def);
                of.of_trait.lives = self.lives.of_above(of.of_trait.lives, is_same);
                Ty::Assoc(of)
            }
            (_, ty) => ty,
        }
    }

    pub(super) fn can_give_as_code(&self, id: CodeId) -> bool {
        self.is_as_closure(id) || self.can_give(id.lives)
    }

    /// Whether what a function returns can be a type that is the same for every lifetime. `fn(&u8) -> &u8` is no
    /// `Fn(&u8) -> T`.
    pub(super) fn can_give(&self, fact: Lives) -> bool {
        // With two, it can be the other one: `for<'a> fn(&'a u8, &u8) -> &'a u8`.
        let is_same = self.lives.output.has_own && self.lives.own == 1 && fact.own == 1;
        !self.is_for_all() || fact.is_seen && (!fact.output.has_own || is_same)
    }
}

/// Whether `of`, in an impl, takes what the trait of the impl takes.
fn is_as_header(of: &TraitRef, def: &ImplDef) -> bool {
    let header = def.of_trait.as_ref();
    let has_same = header.is_some_and(|header| header.args == of.args);
    has_same && !of.args.is_empty() && of.lives.own == 0
}

impl Goal {
    fn of_trait(&self) -> Option<&TraitRef> {
        match self {
            Goal::Has(_, of_trait) | Goal::Equal(AssocOf { of_trait, .. }, _) => Some(of_trait),
            Goal::Unknown(_) => None,
        }
    }

    pub(super) fn with_lives(mut self, change: &dyn Fn(&TraitRef) -> Lives) -> Goal {
        if let Goal::Has(_, of_trait) | Goal::Equal(AssocOf { of_trait, .. }, _) = &mut self {
            of_trait.lives = change(of_trait);
        }
        self
    }
}

impl ImplDef {
    /// `impl<T> Add<T> for T`: whatever is in one `T` is in the other one.
    fn has_repeated_param(&self) -> bool {
        let mut seen = HashSet::new();
        let mut is_known = |ty: &Ty| match ty {
            Ty::Param(key) => !seen.insert(key.clone()),
            _ => false,
        };
        let of_trait = self.of_trait.iter();
        self.self_type.any(&mut is_known) || of_trait.into_iter().any(|of| of.any(&mut is_known))
    }

    /// The header of one in the record of `std`, where only types are kept. Of the 4,800 with a lifetime in Rust 1.101, 82 do
    /// not fit for any. None of these has just one reference, as `impl<A, F: Fn<A>> Fn<A> for &F` has, or is like
    /// `impl<A, F: Fn<A>> Fn<A> for Box<F>`, where `A` takes the lifetimes that are asked for.
    pub(super) fn lives_in_record(self_type: &Ty, of_trait: Option<&TraitRef>) -> Lives {
        let args = of_trait.map_or(&[][..], |of| &of.args);
        let is_param = |arg: &Arg| matches!(arg, Arg::Type(Ty::Param(_)));
        let takes_any = !args.is_empty() && args.iter().all(is_param);
        let in_args = of_trait.map_or(0, TraitRef::count_with_lives);
        let is_free = match self_type.count_with_lives() + in_args {
            0 => true,
            1 => takes_any || matches!(self_type, Ty::Reference(..)) || in_args == 1,
            _ => false,
        };
        match is_free {
            true => Lives::NONE,
            false => Lives::UNSEEN,
        }
    }
}

/// One place of a lifetime.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Life {
    Own(u32),
    Other,
    /// Of a `fn(..)` or `Fn(..)` further inside.
    Inner,
}

/// What lifetimes without a name are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unnamed {
    /// Each one is new, as in `fn(&u8)`.
    New,
    /// The one of the input, as in what a function returns.
    OfInput,
    Other,
    Inner,
}

struct Walk<'w, 'a> {
    links: &'w Links<'a>,
    names: HashMap<String, Life>,
    unnamed: Unnamed,
    next: u32,
    found: Vec<Life>,
    /// Where in `found` that begins which the function returns.
    output: Option<usize>,
    /// Whether `Self` has lifetimes.
    has_self: bool,
}

impl<'w, 'a> Walk<'w, 'a> {
    fn new<'n>(
        links: &'w Links<'a>,
        place: Option<&Place<'a>>,
        names: impl Iterator<Item = &'n String>,
        unnamed: Unnamed,
    ) -> Self {
        let names: HashMap<_, _> = names.cloned().zip((0..).map(Life::Own)).collect();
        Self {
            links,
            next: names.len() as u32,
            names,
            unnamed,
            found: Vec::new(),
            output: None,
            has_self: place.is_some_and(|place| place.has_lives),
        }
    }

    fn lives(self) -> Lives {
        let (inputs, output) = self.found.split_at(self.output.unwrap_or(self.found.len()));
        let is_own = |one: &&Life| matches!(one, Life::Own(_));
        let own = inputs.iter().filter(is_own);
        let each: HashSet<_> = own.clone().collect();
        let count = |len: usize| u8::try_from(len).unwrap_or(u8::MAX);
        Lives {
            own: count(each.len()),
            places: count(own.count()),
            has_other: inputs.contains(&Life::Other),
            output: Output {
                has_own: output.iter().any(|one| is_own(&one)),
                has_other: output.contains(&Life::Other),
            },
            is_seen: true,
        }
    }

    fn life(&mut self, name: Option<&str>) -> Life {
        match name {
            Some(name) if name != "_" => self.names.get(name).copied().unwrap_or(Life::Other),
            _ => match self.unnamed {
                Unnamed::Inner => Life::Inner,
                Unnamed::Other => Life::Other,
                Unnamed::OfInput => {
                    let mut own = self.found.iter();
                    let own = own.find(|one| matches!(one, Life::Own(_)));
                    own.copied().unwrap_or(Life::Other)
                }
                Unnamed::New => {
                    self.next += 1;
                    Life::Own(self.next - 1)
                }
            },
        }
    }

    /// `change` with other names, which are gone after it.
    fn inside(
        &mut self,
        names: HashMap<String, Life>,
        unnamed: Unnamed,
        change: impl FnOnce(&mut Self) -> Lowered<()>,
    ) -> Lowered<()> {
        let names = std::mem::replace(&mut self.names, names);
        let unnamed = std::mem::replace(&mut self.unnamed, unnamed);
        change(self)?;
        (self.names, self.unnamed) = (names, unnamed);
        Ok(())
    }

    fn all(&mut self, ids: &[OrdinaryTypeUseId]) -> Lowered<()> {
        ids.iter().try_for_each(|id| self.ty((*id).into()))
    }

    fn output(&mut self, id: Option<OrdinaryTypeUseId>) -> Lowered<()> {
        self.output = Some(self.found.len());
        self.unnamed = Unnamed::OfInput;
        id.map_or(Ok(()), |id| self.ty(id.into()))
    }

    /// The names here with those of another `for<..>` further inside, which do not count.
    fn names_with(&self, more: &[String]) -> HashMap<String, Life> {
        let mut names = self.names.clone();
        names.extend(more.iter().map(|name| (name.clone(), Life::Inner)));
        names
    }

    fn bounds(&mut self, bounds: &[Bound]) -> Lowered<()> {
        bounds.iter().try_for_each(|bound| {
            let names = self.names_with(&bound.for_lifetimes);
            self.inside(names, self.unnamed, |walk| walk.ty(bound.trait_ref.into()))
        })
    }

    /// `fn(A) -> B` or `Fn(A) -> B` inside of something else.
    fn function(
        &mut self,
        names: &[String],
        inputs: &[OrdinaryTypeUseId],
        output: Option<OrdinaryTypeUseId>,
    ) -> Lowered<()> {
        self.inside(self.names_with(names), Unnamed::Inner, |walk| {
            walk.all(inputs)?;
            output.map_or(Ok(()), |id| walk.ty(id.into()))
        })
    }

    fn args(&mut self, args: &[SegmentArgs]) -> Lowered<()> {
        for of in args {
            match &of.args {
                GenericArgs::Angle(args) => args.iter().try_for_each(|arg| self.arg(arg))?,
                GenericArgs::Fn { inputs, output } => self.function(&[], inputs, *output)?,
            }
        }
        Ok(())
    }

    /// The arguments of the bound itself, so what is new in `Fn(&u8)` counts.
    fn args_of_bound(&mut self, args: &[SegmentArgs]) -> Lowered<()> {
        for of in args {
            match &of.args {
                GenericArgs::Angle(args) => args.iter().try_for_each(|arg| self.arg(arg))?,
                GenericArgs::Fn { inputs, output } => {
                    self.unnamed = Unnamed::New;
                    self.all(inputs)?;
                    self.output(*output)?;
                }
            }
        }
        Ok(())
    }

    fn arg(&mut self, arg: &GenericArg) -> Lowered<()> {
        match arg {
            GenericArg::Lifetime(name) => {
                let life = self.life(Some(name));
                self.found.push(life);
            }
            GenericArg::Type(id) => self.ty((*id).into())?,
            GenericArg::Assoc { value, .. } => match value {
                AssocValue::Type(id) => self.ty((*id).into())?,
                AssocValue::Bounds(id) => self.ty(AnyTypeId::from(OrdinaryTypeUseId::from(*id)))?,
                AssocValue::Const(_) => {}
            },
            GenericArg::Const(_) => {}
        }
        Ok(())
    }

    fn ty(&mut self, id: AnyTypeId) -> Lowered<()> {
        match self.links.node(id)? {
            TypeNode::Reference(node) => {
                let life = self.life(node.lifetime.as_deref());
                self.found.push(life);
                // `&'a dyn Shape` is `&'a (dyn Shape + 'a)`, and that is no second choice.
                match self.links.node(node.referenced)? {
                    TypeNode::TraitObject(of) if of.lifetimes.is_empty() => {
                        self.bounds(&of.bounds)?
                    }
                    _ => self.ty(node.referenced.into())?,
                }
            }
            TypeNode::Named(node) => {
                if let Some(of) = &node.qualifier {
                    self.ty(of.self_type.into())?;
                    of.of_trait.map_or(Ok(()), |id| self.ty(id.into()))?;
                }
                // Its lifetimes are those of the impl around.
                if node.path[..1] == ["Self"] && self.has_self {
                    self.found.push(Life::Other);
                }
                let def = self.links.def_at(node.id().into());
                let Some(def) = def.map(|id| self.links.def(id)).transpose()? else {
                    return self.args(&node.args);
                };
                let declared = lifetimes_in(params_of(def));
                let start = self.found.len();
                self.args(&node.args)?;
                let is_given = node.args.iter().any(|of| match &of.args {
                    GenericArgs::Angle(args) => args
                        .iter()
                        .any(|arg| matches!(arg, GenericArg::Lifetime(_))),
                    GenericArgs::Fn { .. } => false,
                });
                if !is_given {
                    for _ in declared.clone() {
                        let life = self.life(None);
                        self.found.push(life);
                    }
                }
                if let TypeDefNode::TypeAlias(alias) = def {
                    // What the alias does with them counts: `type Stream<'a> = &'a Buffer<'a>`.
                    let given = self.found.split_off(start);
                    let names = declared.clone().cloned();
                    let names = names.zip(given.iter().copied()).collect();
                    self.inside(names, Unnamed::Inner, |walk| walk.ty(alias.type_id.into()))?;
                    // Those in types that are put in, wherever they go: more than once, to be safe.
                    let more = given.into_iter().skip(declared.count());
                    self.found.extend(more.flat_map(|life| [life, life]));
                }
            }
            TypeNode::Function(node) => {
                self.function(&node.for_lifetimes, &node.parameters, node.return_type)?;
            }
            TypeNode::TraitObject(node) => {
                // `Box<dyn Shape>` is `Box<dyn Shape + 'static>`.
                if node.lifetimes.is_empty() {
                    self.found.push(Life::Other);
                }
                for name in &node.lifetimes {
                    let life = self.life(Some(name));
                    self.found.push(life);
                }
                self.bounds(&node.bounds)?;
            }
            TypeNode::ImplTrait(node) => self.bounds(&node.bounds)?,
            TypeNode::TraitRef(node) => self.args(&node.args)?,
            node => {
                let inner = node.child_type_ids();
                inner.into_iter().try_for_each(|id| self.ty(id))?;
            }
        }
        Ok(())
    }
}

impl Lives {
    /// Of a function in a record. One reference is free, as in [`ImplDef::lives_in_record`].
    pub(super) fn of_recorded<'t>(inputs: impl Iterator<Item = &'t Ty>, output: &Ty) -> Self {
        let mut references = 0;
        for ty in inputs {
            ty.any(&mut |part| {
                references += match part {
                    Ty::Reference(..) => 1,
                    Ty::Object(_) | Ty::Opaque(..) | Ty::Param(_) => 2,
                    _ => 0,
                };
                false
            });
        }
        match references {
            0 | 1 => Self {
                own: references,
                places: references,
                output: Output {
                    has_own: output.has_lives(),
                    has_other: false,
                },
                ..Self::NONE
            },
            _ => Self::UNSEEN,
        }
    }
}

impl<'a> Links<'a> {
    /// Of a function or method with these parameters, used as a value. A lifetime with a bound is chosen where the function is
    /// named, and so is each type, which can have a lifetime in it.
    pub(super) fn lives_of_declared(
        &self,
        params: &[GenericParamNode],
        inputs: &[ParamData],
        output: Option<OrdinaryTypeUseId>,
        place: &Place<'a>,
    ) -> Lowered<Lives> {
        let names = params.iter().filter_map(|param| match &param.kind {
            GenericParamKind::Lifetime { name, bounds } if bounds.is_empty() => Some(name),
            _ => None,
        });
        let mut walk = Walk::new(self, Some(place), names, Unnamed::New);
        inputs
            .iter()
            .try_for_each(|own| walk.ty(own.type_id.into()))?;
        walk.output(output)?;
        let has_types = params
            .iter()
            .any(|param| matches!(param.kind, GenericParamKind::Type { .. }));
        let lives = walk.lives();
        Ok(match has_types {
            true => lives.with_other(),
            false => lives,
        })
    }

    /// Of `for<'a> fn(&'a u8, &u8) -> &'a u8`.
    pub(super) fn lives_of_function(
        &self,
        node: &FunctionTypeNode,
        place: &Place<'a>,
    ) -> Lowered<Lives> {
        let names = node.for_lifetimes.iter();
        let mut walk = Walk::new(self, Some(place), names, Unnamed::New);
        walk.all(&node.parameters)?;
        walk.output(node.return_type)?;
        Ok(walk.lives())
    }

    /// Of `for<'a> &'a T: Shape<'a>`. `around` is what stands before the bound.
    pub(super) fn lives_of_bound(
        &self,
        around: Around<'_>,
        bound: &Bound,
        place: &Place<'a>,
    ) -> Lowered<Lives> {
        let names = around.names.iter().chain(&bound.for_lifetimes);
        let mut walk = Walk::new(self, Some(place), names, Unnamed::Other);
        around.subject.map_or(Ok(()), |id| walk.ty(id.into()))?;
        if let TypeNode::TraitRef(node) = self.node(bound.trait_ref)? {
            walk.args_of_bound(&node.args)?;
        }
        Ok(walk.lives())
    }

    /// Of `Fn(&u8)` in `Box<Fn(&u8)>`, as it was written before edition 2021.
    pub(super) fn lives_of_args(&self, args: &[SegmentArgs], place: &Place<'a>) -> Lowered<Lives> {
        let mut walk = Walk::new(self, Some(place), [].iter(), Unnamed::Other);
        walk.args_of_bound(args)?;
        Ok(walk.lives())
    }

    /// Of the header of `node`. `impl Shape<'static> for Lamp` and `impl<'a> Shape<'a> for &'a Lamp` do not fit for any
    /// lifetimes.
    pub(super) fn lives_of_impl(&self, node: &ImplNode, place: &Place<'a>) -> Lowered<Lives> {
        let names = lifetimes_in(&node.generic_params);
        let mut walk = Walk::new(self, Some(place), names, Unnamed::New);
        walk.ty(node.self_type.into())?;
        node.trait_type.map_or(Ok(()), |id| walk.ty(id.into()))?;
        Ok(walk.lives())
    }

    /// Whether a lifetime is in the type that `node` is for.
    pub(super) fn has_lives_in_self(&self, node: &ImplNode) -> Lowered<bool> {
        let names = lifetimes_in(&node.generic_params);
        let mut walk = Walk::new(self, None, names, Unnamed::New);
        walk.ty(node.self_type.into())?;
        Ok(!walk.found.is_empty())
    }

    /// Of a bound above the trait with `params`, where `of_trait` has those of `lives`.
    pub(super) fn lives_above(
        &self,
        lives: Lives,
        params: &[GenericParamNode],
        bound: &Bound,
        place: &Place<'a>,
    ) -> Lowered<Lives> {
        let own = self.lives_of_bound(Around::default(), bound, place)?;
        let names: Vec<_> = lifetimes_in(params).cloned().collect();
        let around = Around {
            names: &names,
            subject: None,
        };
        // `trait Shape<'a>: Outline<'a>`, but not `Outline<'static>`
        let above = self.lives_of_bound(around, bound, place)?;
        Ok(lives.of_above(own, bound.for_lifetimes.is_empty() && above.is_free()))
    }
}

/// What stands before a bound: `for<'a> &'a T` in `for<'a> &'a T: Shape`.
#[derive(Clone, Copy, Default)]
pub(super) struct Around<'b> {
    pub(super) names: &'b [String],
    /// The type, if it can have lifetimes of its own.
    pub(super) subject: Option<OrdinaryTypeUseId>,
}

pub(super) fn lifetimes_in(params: &[GenericParamNode]) -> impl Iterator<Item = &String> + Clone {
    params.iter().filter_map(|param| match &param.kind {
        GenericParamKind::Lifetime { name, .. } => Some(name),
        _ => None,
    })
}

//! What a function of the standard library takes, gives and asks for.

use super::{
    known::{Known, StdItem},
    lives::Lives,
    solve::Solver,
    ty::{self, Arg, Goal, Leaf, ParamKey, TraitKey, TraitRef, Ty},
    *,
};

/// A function, method or const of the standard library with an unknown for each parameter, also for those of the impl or
/// trait around it.
#[derive(Debug, Clone)]
pub(super) struct Signature {
    /// The type of the impl, or that which has the trait.
    pub(super) self_type: Option<Ty>,
    /// What the impl asks for.
    pub(super) around: Vec<Goal>,
    /// What it asks for itself.
    pub(super) asks: Vec<Goal>,
    /// The type of `self`. `None` for a function such as `default`.
    pub(super) receiver: Option<Ty>,
    /// The other parameters. `None` if ploke does not know them.
    pub(super) inputs: Option<Vec<Ty>>,
    /// What it gives, or the type of the const.
    pub(super) output: Ty,
    /// The parameters as they are declared, and what stands for each of them here.
    pub(super) names: Vec<Arg>,
    pub(super) values: Vec<Arg>,
}

impl<'a> Impls<'a> {
    /// `args` are those of `x.name::<..>()`. `around` says of the method of a trait which type has the trait, and with which
    /// arguments. Without it, both are unknowns.
    pub(super) fn signature_of_std(
        &self,
        solver: &mut Solver<'_, 'a>,
        item: StdItem,
        args: &[Arg],
        around: Option<(&Ty, &TraitRef)>,
    ) -> Signature {
        let known: &'a Known = self.links.known;
        let new_vars = |solver: &mut Solver<'_, 'a>, params: &[Arg]| {
            let vars = params.iter().map(|param| solver.new_var_for(param));
            vars.collect::<Vec<Arg>>()
        };
        let (mut names, mut values) = (Vec::new(), Vec::new());
        let mut goals = Vec::new();
        let mut self_type = None;
        match item {
            StdItem::OfImpl(at, _) | StdItem::ConstOfImpl(at, _) => {
                let def = &known.impls[at as usize];
                names.extend(def.params.iter().cloned());
                self_type = Some(def.self_type.clone());
                goals.extend(def.asks.iter().cloned());
            }
            StdItem::OfTrait(id, _) | StdItem::ConstOfTrait(id, _) => {
                let key = TraitKey::Std(id);
                let own = Arg::Type(Ty::Param(ParamKey::SelfOf(Box::new(key.clone()))));
                names.push(own.clone());
                names.extend(known.params_of_trait(id));
                if let Arg::Type(own) = own {
                    let of_trait = TraitRef {
                        key,
                        args: names[1..].to_vec(),
                        lives: Lives::NONE,
                    };
                    goals.push(own.clone().has(of_trait));
                    self_type = Some(own);
                }
                if let Some((subject, of_trait)) = around {
                    values.push(Arg::Type(subject.clone()));
                    values.extend(of_trait.args.iter().cloned());
                }
            }
            StdItem::Function(_) | StdItem::Const(_) => {}
        }
        let more = new_vars(solver, &names[values.len().min(names.len())..]);
        values.extend(more);
        let own = known.params_of(item);
        // All or none of them are written.
        let more = own.iter().enumerate().map(|(at, name)| match args.get(at) {
            Some(arg) => arg.clone(),
            None => solver.new_var_for(name),
        });
        values.extend(more);
        names.extend(own);

        let put = |leaf: Leaf<'_>| ty::put_for(&names, &values, &leaf);
        let given = known.signature_of(item);
        let all = |goals: &[Goal]| goals.iter().map(|goal| goal.replace(&put)).collect();
        let mut found = Signature {
            self_type: self_type.map(|ty| ty.replace(&put)),
            around: all(&goals),
            asks: all(given.asks),
            receiver: given.receiver.map(|ty| ty.replace(&put)),
            inputs: given
                .inputs
                .map(|types| types.iter().map(|ty| ty.replace(&put)).collect()),
            output: given.output.replace(&put),
            names: Vec::new(),
            values: Vec::new(),
        };
        (found.names, found.values) = (names, values);
        found
    }
}

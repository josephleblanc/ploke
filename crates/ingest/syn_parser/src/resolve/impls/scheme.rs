//! What a function declares, with its parameters in it: who names it says what they stand for (`design-inference.md`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, RwLock};

use super::{
    known::StdItem,
    lives::Lives,
    lower::Place,
    methods::{AssocNode, Found, Home},
    ty::{self, Arg, Goal, Leaf, ParamKey, TraitKey, TraitRef, Ty},
    *,
};

/// A function, method or const as it is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scheme {
    /// The parameters as they stand in the types: those of the impl or trait, its own, and one for each `impl Shape` that it
    /// takes.
    pub params: Vec<Arg>,
    /// Those that `f::<..>` can write.
    pub own: Range<usize>,
    pub types: Declares,
    pub is_std: bool,
}

/// The types in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declares {
    /// The type of the impl, or that which has the trait.
    pub self_type: Option<Ty>,
    /// The trait that declares it.
    pub of_trait: Option<TraitRef>,
    /// The type of `self`. `None` for a function such as `default`.
    pub receiver: Option<Ty>,
    /// The other parameters. `None` if ploke does not know them, and for a const.
    pub inputs: Option<Vec<Ty>>,
    /// What it gives, or the type of the const.
    pub output: Ty,
    /// What it and the impl or trait around it ask for.
    pub asks: Vec<Goal>,
    pub is_const: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Named {
    Function(FunctionNodeId),
    Assoc(AssocId),
    Std(StdItem),
}

/// Each is made once.
#[derive(Default)]
pub(super) struct Schemes(RwLock<HashMap<Named, Arc<Scheme>>>);

impl Scheme {
    /// The types with `values` for the parameters.
    pub fn with(&self, values: &[Arg]) -> Declares {
        let put = |leaf: Leaf<'_>| ty::put_for(&self.params, values, &leaf);
        let own = &self.types;
        let one = |ty: &Option<Ty>| ty.as_ref().map(|ty| ty.replace(&put));
        let inputs = own.inputs.as_ref();
        Declares {
            self_type: one(&own.self_type),
            of_trait: own.of_trait.as_ref().map(|of| of.replace(&put)),
            receiver: one(&own.receiver),
            inputs: inputs.map(|types| types.iter().map(|ty| ty.replace(&put)).collect()),
            output: own.output.replace(&put),
            asks: own.asks.iter().map(|goal| goal.replace(&put)).collect(),
            is_const: own.is_const,
        }
    }

    /// `around`: the parameters of the impl or trait. Each `impl Shape` that it takes becomes a parameter.
    fn new(around: Vec<Arg>, own: Vec<Arg>, mut types: Declares) -> Self {
        let written = around.len()..around.len() + own.len();
        let mut params = around;
        params.extend(own);
        // `x: impl Shape, y: impl Shape` are two types, and the same is written.
        let hidden = Hidden::default();
        for input in types.inputs.iter_mut().flatten() {
            *input = hidden.with_vars(input);
        }
        let count = hidden.count.get();
        params.extend((0..count).map(|var| Arg::Type(Ty::Var(var))));
        types.asks.extend(hidden.asks.into_inner());
        Self {
            params,
            own: written,
            types,
            is_std: false,
        }
    }
}

/// The `impl Shape` of the parameters of a function.
#[derive(Default)]
struct Hidden {
    count: Cell<u32>,
    asks: RefCell<Vec<Goal>>,
}

impl Hidden {
    /// `ty` with a variable for each of them.
    fn with_vars(&self, ty: &Ty) -> Ty {
        let Ty::Opaque(id, goals) = ty else {
            return ty.each(&|part| self.with_vars(part));
        };
        let var = Ty::Var(self.count.replace(self.count.get() + 1));
        for goal in goals {
            // In what it asks for, it stands itself.
            let goal = goal.each(&|part| solve::swap_hidden(part, *id, &var));
            let goal = goal.each(&|part| self.with_vars(part));
            self.asks.borrow_mut().push(goal);
        }
        var
    }
}

/// Adds each `impl Shape` in `ty` once. In what one asks for, it stands again.
pub(super) fn add_hidden(ty: &Ty, hidden: &mut Vec<Ty>) {
    ty.any(&mut |part| {
        if let Ty::Opaque(id, _) = part
            && !hidden
                .iter()
                .any(|own| matches!(own, Ty::Opaque(own, _) if own == id))
        {
            hidden.push(part.clone());
        }
        false
    });
}

impl<'a> Impls<'a> {
    pub fn scheme_of_function(&self, id: FunctionNodeId) -> Found<Arc<Scheme>> {
        self.scheme(Named::Function(id))
    }

    /// `None` if only another package knows it.
    pub fn scheme_of_method(&self, method: &Method) -> Found<Option<Arc<Scheme>>> {
        let named = match (method.of_std, &method.declared, &method.runs) {
            (Some(item), ..) => Named::Std(item),
            (_, Declared::Here(id), _) => Named::Assoc(*id),
            // A trait of another package has it as our impl has it.
            (_, _, Runs::One(id)) => Named::Assoc(*id),
            _ => return Ok(None),
        };
        self.scheme(named).map(Some)
    }

    /// `Shape::unit`, of whatever type.
    pub fn scheme_of_item(&self, id: AssocId) -> Found<Arc<Scheme>> {
        self.scheme(Named::Assoc(id))
    }

    /// The function, method or constant at this path. `None` if there is none that ploke knows, or several.
    pub fn scheme_of_std(&self, path: &[String]) -> Found<Option<Arc<Scheme>>> {
        let is_std = path
            .first()
            .is_some_and(|name| matches!(&name[..], "std" | "core" | "alloc"));
        if !is_std {
            return Ok(None);
        }
        let known = self.links.known;
        let item = known.value_at(path).or_else(|| {
            let (name, around) = path.split_last()?;
            let id = known.trait_at(around)?;
            let at = known.method(id, name)?;
            Some(StdItem::OfTrait(id, at as u32))
        });
        item.map(|item| self.scheme(Named::Std(item))).transpose()
    }

    fn scheme(&self, named: Named) -> Found<Arc<Scheme>> {
        let known = self
            .schemes
            .0
            .read()
            .expect("no panic")
            .get(&named)
            .cloned();
        if let Some(known) = known {
            return Ok(known);
        }
        let made = Arc::new(match named {
            Named::Function(id) => self.declared_function(id)?,
            Named::Assoc(id) => self.declared_item(id)?,
            Named::Std(item) => self.declared_in_std(item),
        });
        let mut all = self.schemes.0.write().expect("no panic");
        Ok(all.entry(named).or_insert(made).clone())
    }

    fn declared_function(&self, id: FunctionNodeId) -> Found<Scheme> {
        let node = self.function_node(id)?;
        let place = Place::of(&node.generic_params, &node.where_predicates);
        let inputs = node.parameters.iter();
        let inputs = inputs.map(|param| self.links.lower(param.type_id, &place));
        let is_async = node.header.is_async;
        let types = Declares {
            self_type: None,
            of_trait: None,
            receiver: None,
            inputs: Some(inputs.collect::<Found<_>>()?),
            output: self.output_of(node.id.into(), &place, node.return_type, is_async)?,
            asks: self.links.asked_in(&place)?,
            is_const: false,
        };
        Ok(Scheme::new(
            Vec::new(),
            own_args(&node.generic_params),
            types,
        ))
    }

    fn declared_item(&self, id: AssocId) -> Found<Scheme> {
        let (home, node) = self.item_node(id)?;
        let (place, own) = match node {
            AssocNode::Method(node) => {
                (self.in_method(home, node)?, own_args(&node.generic_params))
            }
            AssocNode::Const(_) => (self.in_home(home)?, Vec::new()),
        };
        let mut asks = self.links.asked_in(&place)?;
        let (around, of_trait) = match home {
            Home::Impl(id) => (self.def(ImplKey::Own(id)).params.clone(), None),
            Home::Trait(id) => {
                let mut params: Vec<_> = place.self_type.iter().cloned().map(Arg::Type).collect();
                params.extend(own_args(&self.links.trait_node(id)?.generic_params));
                (params, place.of_trait.clone())
            }
        };
        if let (Some(own), Some(of_trait)) = (&place.self_type, &of_trait) {
            asks.push(own.clone().has(of_trait.clone()));
        }
        let (mut receiver, mut inputs) = (None, None);
        let output = match node {
            AssocNode::Method(node) => {
                let mut others = Vec::new();
                for param in &node.parameters {
                    let ty = self.links.lower(param.type_id, &place)?;
                    match param.is_self {
                        true => receiver = Some(ty),
                        false => others.push(ty),
                    }
                }
                inputs = Some(others);
                let is_async = node.header.is_async;
                self.output_of(node.id.into(), &place, node.return_type, is_async)?
            }
            AssocNode::Const(node) => self.links.lower(node.type_id, &place)?,
        };
        let types = Declares {
            self_type: place.self_type,
            of_trait,
            receiver,
            inputs,
            output,
            asks,
            is_const: matches!(id, AssocId::Const(_)),
        };
        Ok(Scheme::new(around, own, types))
    }

    fn declared_in_std(&self, item: StdItem) -> Scheme {
        let known = self.links.known;
        let mut around = Vec::new();
        let mut asks = Vec::new();
        let (mut self_type, mut of_trait) = (None, None);
        match item {
            StdItem::OfImpl(at, _) | StdItem::ConstOfImpl(at, _) => {
                let def = &known.impls[at as usize];
                around.extend(def.params.iter().cloned());
                asks.extend(def.asks.iter().cloned());
                self_type = Some(def.self_type.clone());
            }
            StdItem::OfTrait(id, _) | StdItem::ConstOfTrait(id, _) => {
                let key = TraitKey::Std(id);
                let own = Ty::Param(ParamKey::SelfOf(Box::new(key.clone())));
                let args = known.params_of_trait(id);
                let of = TraitRef {
                    key,
                    args,
                    lives: Lives::NONE,
                };
                around.push(Arg::Type(own.clone()));
                around.extend(of.args.iter().cloned());
                asks.push(own.clone().has(of.clone()));
                (self_type, of_trait) = (Some(own), Some(of));
            }
            StdItem::Function(_) | StdItem::Const(_) => {}
        }
        let given = known.signature_of(item);
        asks.extend(given.asks.iter().cloned());
        let types = Declares {
            self_type,
            of_trait,
            receiver: given.receiver.cloned(),
            inputs: given.inputs.map(<[Ty]>::to_vec),
            output: given.output.clone(),
            asks,
            is_const: item.is_const(),
        };
        Scheme {
            is_std: true,
            ..Scheme::new(around, known.params_of(item), types)
        }
    }
}

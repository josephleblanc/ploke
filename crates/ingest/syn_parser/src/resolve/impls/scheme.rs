//! What a function declares, with its parameters in it: who names it says what they stand for (`design-inference.md`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, RwLock};

use super::{
    known::StdItem,
    lives::Lives,
    methods::{AssocNode, Found, Home},
    ty::{self, Arg, Goal, Head, Leaf, PackageId, ParamKey, TraitKey, TraitRef, Ty},
    *,
};
use crate::parser::{nodes::Abi, types::GenericParamNode};

/// A function, method or const as it is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scheme {
    pub of: SchemeOf,
    pub head: Head,
    /// The parameters as they stand in the types: those of the impl or trait, its own, and one for each `impl Shape` that it
    /// takes.
    pub params: Vec<Arg>,
    /// What each of them takes.
    pub kinds: Vec<ParamKind>,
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

/// Which item it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SchemeOf {
    Function(FunctionNodeId),
    Assoc(AssocId),
    Std(StdItem),
}

/// Each is made once.
#[derive(Default)]
pub(super) struct Schemes(RwLock<HashMap<SchemeOf, Arc<Scheme>>>);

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
    fn new(
        (of, head): (SchemeOf, Head),
        around: (Vec<Arg>, Vec<ParamKind>),
        own: (Vec<Arg>, Vec<ParamKind>),
        mut types: Declares,
    ) -> Self {
        let ((mut params, mut kinds), (own, kinds_of_own)) = (around, own);
        let written = params.len()..params.len() + own.len();
        params.extend(own);
        kinds.extend(kinds_of_own);
        // `x: impl Shape, y: impl Shape` are two types, and the same is written.
        let hidden = Hidden::default();
        for input in types.inputs.iter_mut().flatten() {
            *input = hidden.with_vars(input);
        }
        let count = hidden.count.get();
        params.extend((0..count).map(|var| Arg::Type(Ty::Var(var))));
        kinds.resize(params.len(), ParamKind::Type);
        types.asks.extend(hidden.asks.into_inner());
        Self {
            of,
            head,
            params,
            kinds,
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
        let of_std = self.links.known.own_function(id);
        self.scheme(of_std.map_or(SchemeOf::Function(id), SchemeOf::Std))
    }

    /// `None` if only another package knows it.
    pub fn scheme_of_method(&self, method: &Method) -> Found<Option<Arc<Scheme>>> {
        let named = match (method.of_std, &method.declared, &method.runs) {
            (Some(item), ..) => SchemeOf::Std(item),
            (_, Declared::Here(id), _) => SchemeOf::Assoc(*id),
            // A trait of another package has it as our impl has it.
            (_, _, Runs::One(id)) => SchemeOf::Assoc(*id),
            _ => return Ok(None),
        };
        self.scheme(named).map(Some)
    }

    /// `Shape::unit`, of whatever type.
    pub fn scheme_of_item(&self, id: AssocId) -> Found<Arc<Scheme>> {
        let of_std = match id {
            AssocId::Method(id) => self.links.known.own_method(id),
            AssocId::Const(_) => None,
        };
        self.scheme(of_std.map_or(SchemeOf::Assoc(id), SchemeOf::Std))
    }

    /// The function, method or constant at this path. `None` if there is none that ploke knows, or several.
    pub fn scheme_of_std(&self, path: &[String]) -> Found<Option<Arc<Scheme>>> {
        let known = self.links.known;
        let item = known.value_at(path).or_else(|| {
            let (name, around) = path.split_last()?;
            let id = known.trait_at(around)?;
            known.item_of_trait(id, name)
        });
        item.map(|item| self.scheme(SchemeOf::Std(item)))
            .transpose()
    }

    pub(super) fn scheme(&self, named: SchemeOf) -> Found<Arc<Scheme>> {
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
            SchemeOf::Function(id) => self.declared_function(id)?,
            SchemeOf::Assoc(id) => self.declared_item(id)?,
            SchemeOf::Std(item) => self.declared_in_std(item),
        });
        let mut all = self.schemes.0.write().expect("no panic");
        Ok(all.entry(named).or_insert(made).clone())
    }

    /// The parameters of a function as its code has them, in the order of those of its [`Scheme`]: those with a name, and each
    /// `impl Shape`. `None` for other code.
    pub(super) fn params_in(&self, owner: CodeOwner) -> Found<Option<(Vec<Arg>, Vec<Ty>)>> {
        let (mut named, own, place, params) = match owner {
            CodeOwner::Function(id) => {
                let node = self.function_node(id)?;
                let place = self.links.in_function(node);
                (Vec::new(), &node.generic_params, place, &node.parameters)
            }
            CodeOwner::Method(id) => {
                let (home, node) = self.item_node(AssocId::Method(id))?;
                let AssocNode::Method(node) = node else {
                    return Ok(None);
                };
                let place = self.in_method(home, node)?;
                let around = match home {
                    Home::Impl(id) => own_args(&self.links.impl_nodes[&id].generic_params),
                    Home::Trait(id) => {
                        let itself = place.self_type.iter().cloned().map(Arg::Type);
                        let others = own_args(&self.links.trait_node(id)?.generic_params);
                        itself.chain(others).collect()
                    }
                };
                (around, &node.generic_params, place, &node.parameters)
            }
            CodeOwner::AssocConst(_) | CodeOwner::Item(_) | CodeOwner::Inside(_) => {
                return Ok(None);
            }
        };
        named.extend(own_args(own));
        let mut hidden = Vec::new();
        for param in params {
            add_hidden(&self.links.lower(param.type_id, &place)?, &mut hidden);
        }
        Ok(Some((named, hidden)))
    }

    fn with_kinds(&self, params: &[GenericParamNode]) -> Found<(Vec<Arg>, Vec<ParamKind>)> {
        Ok((own_args(params), self.links.kinds_of(params)?))
    }

    fn declared_function(&self, id: FunctionNodeId) -> Found<Scheme> {
        let node = self.function_node(id)?;
        let place = self.links.in_function(node);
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
        let head = Head {
            is_safe: !node.header.is_unsafe,
            is_rust: node.header.abi == Abi::Rust && node.variadic.is_none(),
            lives: self.links.lives_of_declared(
                &node.generic_params,
                &node.parameters,
                node.return_type,
                &place,
            )?,
        };
        Ok(Scheme::new(
            (SchemeOf::Function(id), head),
            (Vec::new(), Vec::new()),
            self.with_kinds(&node.generic_params)?,
            types,
        ))
    }

    fn declared_item(&self, id: AssocId) -> Found<Scheme> {
        let (home, node) = self.item_node(id)?;
        let (place, own) = match node {
            AssocNode::Method(node) => (
                self.in_method(home, node)?,
                self.with_kinds(&node.generic_params)?,
            ),
            AssocNode::Const(node) => {
                let place = self.links.in_item(self.in_home(home)?, node.id);
                (place, (Vec::new(), Vec::new()))
            }
        };
        let mut asks = self.links.asked_in(&place)?;
        let (around, of_trait) = match home {
            Home::Impl(id) => {
                let params = &self.links.impl_nodes[&id].generic_params;
                let (_, kinds) = self.with_kinds(params)?;
                ((self.def(ImplKey::Own(id)).params.clone(), kinds), None)
            }
            Home::Trait(id) => {
                let mut params: Vec<_> = place.self_type.iter().cloned().map(Arg::Type).collect();
                let mut kinds = vec![ParamKind::Type; params.len()];
                let (own, kinds_of_own) =
                    self.with_kinds(&self.links.trait_node(id)?.generic_params)?;
                params.extend(own);
                kinds.extend(kinds_of_own);
                ((params, kinds), place.of_trait.clone())
            }
        };
        if let (Some(own), Some(of_trait)) = (&place.self_type, &of_trait) {
            asks.push(own.clone().has(of_trait.clone()));
        }
        let (mut receiver, mut inputs) = (None, None);
        let mut head = Head::without_lives(true, true);
        let output = match node {
            AssocNode::Method(node) => {
                head = Head {
                    is_safe: !node.header.is_unsafe,
                    is_rust: node.header.abi == Abi::Rust && node.variadic.is_none(),
                    lives: self.links.lives_of_declared(
                        &node.generic_params,
                        &node.parameters,
                        node.return_type,
                        &place,
                    )?,
                };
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
        Ok(Scheme::new((SchemeOf::Assoc(id), head), around, own, types))
    }

    fn declared_in_std(&self, item: StdItem) -> Scheme {
        let known = self.links.known;
        let (mut around, mut kinds) = (Vec::new(), Vec::new());
        let mut asks = Vec::new();
        let (mut self_type, mut of_trait) = (None, None);
        match item {
            StdItem::OfImpl(at, _) | StdItem::ConstOfImpl(at, _) => {
                let def = known.impl_of(at);
                around.extend(def.params.iter().cloned());
                kinds.extend(def.params.iter().map(ParamKind::of));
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
                kinds.push(ParamKind::Type);
                kinds.extend(known.kinds_of_trait(id));
                asks.push(own.clone().has(of.clone()));
                (self_type, of_trait) = (Some(own), Some(of));
            }
            StdItem::Function(_) | StdItem::Const(_) => {}
        }
        let given = known.signature_of(item);
        asks.extend(given.asks.iter().cloned());
        let taken = given
            .receiver
            .into_iter()
            .chain(given.inputs.unwrap_or_default());
        let head = Head {
            is_safe: !given.is_unsafe,
            // The records have no ABI. The functions of C that `std` uses are not public.
            is_rust: item.home() == PackageId::STD,
            lives: match given.inputs {
                Some(_) => Lives::of_recorded(taken, given.output),
                None => Lives::UNSEEN,
            },
        };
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
            is_std: item.home() == PackageId::STD,
            ..Scheme::new(
                (SchemeOf::Std(item), head),
                (around, kinds),
                (known.params_of(item), known.kinds_of(item)),
                types,
            )
        }
    }
}

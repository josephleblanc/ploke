//! The types of what code names: functions, constants, fields and variants.

use ploke_core::Answer;

use super::{
    known::StdItem,
    methods::Found,
    solve::Solver,
    ty::{self, Arg, Leaf, Ty, TypeKey},
    *,
};
use crate::parser::nodes::{AssocConstNodeId, FieldNode};

/// What a call takes and gives. What only the call itself decides is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Called {
    pub inputs: Vec<Ty>,
    pub output: Ty,
}

/// What a path in code is as a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueType {
    Called(Called),
    /// It is no function.
    Is(Ty),
}

/// The enums of `std` that most code takes apart, for the list without variants: the type, the variant, and the parameter
/// that is the type of its only field. Not asked with a record of `std`.
const VARIANTS: [(&str, &str, Option<usize>); 14] = [
    ("option::Option", "Some", Some(0)),
    ("option::Option", "None", None),
    ("result::Result", "Ok", Some(0)),
    ("result::Result", "Err", Some(1)),
    ("ops::ControlFlow", "Break", Some(0)),
    ("ops::ControlFlow", "Continue", Some(1)),
    ("task::Poll", "Ready", Some(0)),
    ("task::Poll", "Pending", None),
    ("ops::Bound", "Included", Some(0)),
    ("ops::Bound", "Excluded", Some(0)),
    ("ops::Bound", "Unbounded", None),
    ("cmp::Ordering", "Less", None),
    ("cmp::Ordering", "Equal", None),
    ("cmp::Ordering", "Greater", None),
];

/// The fields of a struct or variant in their order. `None` for the name of one that is found by its place.
pub type FieldTypes = Vec<(Option<String>, Ty)>;

impl<'a> Impls<'a> {
    /// A written type with everything put in that is known. A `<Lamp as Shape>::Unit` stays open if it is not known which
    /// release of Rust the package is for: what stands there can be another type in another one.
    fn as_written(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Ty> {
        let is_doubtful =
            self.release_doubt.is_some() && ty.any(&mut |part| matches!(part, Ty::Assoc(_)));
        match is_doubtful {
            true => Ok(Ty::Open(None)),
            false => self.closed(solver, ty),
        }
    }

    /// The parameters of the code, with `self`, and what its value has to be. Its generic parameters stand for themselves.
    /// `None` for code that is no function.
    pub fn code_types(&self, site: &CodeSite<'a>, owner: CodeOwner) -> Found<Option<Called>> {
        let (place, inputs, output) = match owner {
            CodeOwner::Function(id) => {
                let node = self.function_node(id)?;
                let place = Place::of(&node.generic_params, &node.where_predicates);
                (place, &node.parameters, node.return_type)
            }
            CodeOwner::Method(id) => {
                let node = self.method_node(id)?;
                (self.around_method(id)?, &node.parameters, node.return_type)
            }
            CodeOwner::AssocConst(_) | CodeOwner::Item(_) | CodeOwner::Inside(_) => {
                return Ok(None);
            }
        };
        let mut solver = Solver::new(self, site.known());
        let inputs = inputs.iter().map(|param| {
            let ty = self.links.lower(param.type_id, &place)?;
            self.as_written(&mut solver, &ty)
        });
        let inputs = inputs.collect::<Found<_>>()?;
        let output = match output {
            Some(id) => self.as_written(&mut solver, &self.links.lower(id, &place)?)?,
            None => Ty::unit(),
        };
        Ok(Some(Called { inputs, output }))
    }

    /// The type of the constant of an impl or trait, for its own code.
    pub fn assoc_const_type(&self, site: &CodeSite<'a>, id: AssocConstNodeId) -> Found<Ty> {
        let ty = self.declared_type(AssocId::Const(id))?;
        self.as_written(&mut Solver::new(self, site.known()), &ty)
    }

    /// The type written as `id` where no parameter can be named, as for a const or static.
    pub fn plain_type(&self, id: OrdinaryTypeUseId) -> Found<Ty> {
        let ty = self.links.lower(id, &Place::of(&[], &[]))?;
        self.as_written(&mut Solver::new(self, &[]), &ty)
    }

    /// What `f::<args>` takes and gives.
    pub fn function_types(&self, id: FunctionNodeId, args: &[Arg]) -> Found<Answer<Called, Doubt>> {
        let node = self.function_node(id)?;
        let place = Place::of(&node.generic_params, &node.where_predicates);
        let mut solver = Solver::new(self, &[]);
        let (names, values) = self.arguments(&mut solver, &node.generic_params, args);
        let put = |leaf: Leaf<'_>| ty::put_for(&names, &values, &leaf);
        let mut inputs = Vec::new();
        for param in &node.parameters {
            let ty = self.links.lower(param.type_id, &place)?.replace(&put);
            // `impl Shape` as a parameter is whatever is passed.
            let is_hidden = ty.any(&mut |part| matches!(part, Ty::Opaque(..)));
            inputs.push(match is_hidden {
                true => Ty::Open(None),
                false => self.closed(&mut solver, &ty)?,
            });
        }
        let output = self.function_output_among(id, args)?;
        Ok(self.as_far_as_known(Answer::All(Called { inputs, output })))
    }

    /// What the function or constant of `std` at `path` takes and gives. `None` if there is none that ploke knows.
    pub fn value_of_std(
        &self,
        path: &[String],
        args: &[Arg],
    ) -> Found<Option<Answer<ValueType, Doubt>>> {
        let known = self.links.known;
        let library = path.first().map(|name| &name[..]);
        let is_std = matches!(library, Some("std" | "core" | "alloc"));
        let Some(item) = is_std.then(|| known.value_at(path)).flatten() else {
            return Ok(None);
        };
        let mut solver = Solver::new(self, &[]);
        let found = self.signature_of_std(&mut solver, item, args, None);
        let output = self.closed(&mut solver, &found.output)?;
        let value = if let StdItem::Const(_) = item {
            ValueType::Is(output)
        } else {
            let inputs = found.inputs.unwrap_or_default().into_iter();
            let inputs = inputs.map(|ty| self.closed(&mut solver, &ty));
            ValueType::Called(Called {
                inputs: inputs.collect::<Found<_>>()?,
                output,
            })
        };
        Ok(Some(self.as_far_as_known(Answer::All(value))))
    }

    /// The enum of `std` with `args`, and its variant, that `path` leads to.
    pub fn variant_of_std(&self, path: &[String], args: Vec<Arg>) -> Option<(Ty, String)> {
        let known = self.links.known;
        let (of, variant) = known.variant_at(path)?;
        // Also if the path names an alias, such as `std::io::Result::Ok`
        let of = of.with_missing(args, Missing::Open)?;
        let Ty::Item(TypeKey::Std(id), _) = &of else {
            return None;
        };
        let home = &known.type_of(*id).path[..];
        let is_own =
            known.is_whole() || VARIANTS.iter().any(|own| (own.0, own.1) == (home, variant));
        is_own.then(|| (of, variant.to_string()))
    }

    /// The type of `std` at `path`, such as `ops::Range`, with `args`.
    pub fn type_of_std(&self, path: &str, args: Vec<Arg>) -> Ty {
        let path = ["std"].into_iter().chain(path.split("::"));
        let path: Vec<_> = path.map(str::to_string).collect();
        self.outside_type(&path, args, Missing::Open)
    }

    /// The fields of a value of type `ty`, which is a struct or union, or an enum that has this variant now. `None` if
    /// ploke does not know them.
    pub fn fields_of(
        &self,
        ty: &Ty,
        variant: Option<&str>,
    ) -> Found<Option<Answer<FieldTypes, Doubt>>> {
        let found = match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                let found = self.fields_of_own(*id, args, variant)?;
                if self.links.by_script.contains(id) {
                    let doubts = vec![Doubt::Type(None)];
                    return Ok(found.map(|found| Answer::new(found, doubts)));
                }
                found
            }
            Ty::Item(TypeKey::Std(id), args) => {
                let known = self.links.known;
                let found = known.fields_with(*id, args, variant).or_else(|| {
                    if known.is_whole() {
                        return None;
                    }
                    let path = &known.type_of(*id).path[..];
                    let mut variants = VARIANTS.iter();
                    let is_own = |of: &&(&str, &str, _)| of.0 == path && Some(of.1) == variant;
                    match variants.find(is_own)?.2 {
                        Some(at) => match args.get(at)? {
                            Arg::Type(ty) => Some(vec![(None, ty.clone())]),
                            _ => None,
                        },
                        None => Some(Vec::new()),
                    }
                });
                return Ok(found.map(|found| self.as_far_as_known(Answer::All(found))));
            }
            _ => None,
        };
        Ok(found.map(Answer::All))
    }

    fn fields_of_own(
        &self,
        id: OrdinaryTypeDefId,
        args: &[Arg],
        variant: Option<&str>,
    ) -> Found<Option<FieldTypes>> {
        let node = self.links.def(id)?;
        let fields: &[FieldNode] = match (node, variant) {
            (TypeDefNode::Struct(node), None) => &node.fields,
            (TypeDefNode::Union(node), None) => &node.fields,
            (TypeDefNode::Enum(node), Some(name)) => {
                let mut variants = node.variants.iter();
                match variants.find(|own| own.name == name) {
                    Some(own) => &own.fields,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let place = self.links.in_def(id)?;
        let own = own_args(params_of(node));
        let mut solver = Solver::new(self, &[]);
        let fields = fields.iter().map(|field| {
            let ty = self.links.lower(field.type_id, &place)?;
            let ty = ty.replace(&|leaf| ty::put_for(&own, args, &leaf));
            Ok((field.name.clone(), self.as_written(&mut solver, &ty)?))
        });
        fields.collect::<Found<_>>().map(Some)
    }
}

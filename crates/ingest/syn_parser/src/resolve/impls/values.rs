//! The types of what code names: functions, constants, fields and variants.

use ploke_core::Answer;

use super::{
    methods::{AssocNode, Found},
    solve::Solver,
    ty::{self, Arg, Ty, TypeKey},
    *,
};
use crate::parser::nodes::{AssocConstNodeId, FieldNode};

/// What a call takes and gives. What only the call itself decides is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Called {
    pub inputs: Vec<Ty>,
    pub output: Ty,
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
            true => Ok(Ty::UNREAD),
            false => self.closed(solver, ty),
        }
    }

    /// The parameters of the code, with `self`, and what its value has to be. Its generic parameters stand for themselves.
    /// `None` for code that is no function.
    pub fn code_types(&self, site: &CodeSite<'a>, owner: CodeOwner) -> Found<Option<Called>> {
        let (place, inputs, output) = match owner {
            CodeOwner::Function(id) => {
                let node = self.function_node(id)?;
                let place = self.links.in_function(node).from_inside();
                (place, &node.parameters, node.return_type)
            }
            CodeOwner::Method(id) => {
                let node = self.method_node(id)?;
                let place = self.around_method(id)?.from_inside();
                (place, &node.parameters, node.return_type)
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
        let (home, node) = self.item_node(AssocId::Const(id))?;
        let AssocNode::Const(node) = node else {
            return Err(internal(format!("{id} is not a const")));
        };
        let ty = self
            .links
            .lower(node.type_id, &self.in_home(home)?.from_inside())?;
        self.as_written(&mut Solver::new(self, site.known()), &ty)
    }

    /// The type written as `id` where no parameter can be named, as for a const or static, for its own code.
    pub fn plain_type(&self, id: OrdinaryTypeUseId) -> Found<Ty> {
        let ty = self.links.lower(id, &Place::of(&[], &[]))?;
        self.as_written(&mut Solver::new(self, &[]), &ty)
    }

    /// The type of the const or static `of`, written as `id`, for who uses it.
    pub fn type_of_value(&self, of: PrimaryNodeId, id: OrdinaryTypeUseId) -> Found<Ty> {
        match self.links.changed.get(&of.as_any()) {
            Some(call) => Ok(Ty::Open(Some(OpenId::Macro(*call)))),
            None => self.plain_type(id),
        }
    }

    /// The enum of `std` with `args`, and its variant, that `path` leads to.
    pub fn variant_of_std(&self, path: &[String], args: &[WrittenArg]) -> Option<(Ty, String)> {
        let known = self.links.known;
        let (of, variant) = known.variant_at(path)?;
        // Also if the path names an alias, such as `std::io::Result::Ok`
        let of = of.with_missing(args, Missing::Open)?;
        let is_own = match &of {
            Ty::Item(TypeKey::Std(id), _) => {
                let home = known.type_of(*id).std_path();
                known.has_all_of(&of)
                    || VARIANTS.iter().any(|own| (own.0, own.1) == (home, variant))
            }
            Ty::Item(TypeKey::Own(_), _) => true,
            _ => false,
        };
        is_own.then(|| (of, variant.to_string()))
    }

    /// The type of `std` at `path`, such as `ops::Range`, with `args`.
    pub fn type_of_std(&self, path: &str, args: Vec<Ty>) -> Ty {
        let args = args.into_iter();
        let args: Vec<_> = args
            .map(|ty| WrittenArg::of_type(ty, OpenId::Unread))
            .collect();
        let path = ["std"].into_iter().chain(path.split("::"));
        let path: Vec<_> = path.map(str::to_string).collect();
        self.outside_type(&path, &args, Missing::Open)
    }

    /// The fields of a value of type `ty`, which is a struct or union, or an enum that has this variant now. `None` if
    /// ploke does not know them.
    pub fn fields_of(
        &self,
        ty: &Ty,
        variant: Option<&str>,
    ) -> Found<Option<Answer<FieldTypes, Doubt>>> {
        let found = match ty {
            Ty::Item(TypeKey::Own(id), args) => self.fields_of_own(*id, args, variant)?,
            Ty::Item(TypeKey::Std(id), args) => {
                let known = self.links.known;
                let found = known.fields_with(*id, args, variant).or_else(|| {
                    if known.is_whole() {
                        return None;
                    }
                    let path = known.type_of(*id).std_path();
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
        let Some(fields) = fields_of_node(node, variant) else {
            return Ok(None);
        };
        let place = self.links.in_def(id)?;
        let own = own_args(params_of(node));
        let mut solver = Solver::new(self, &[]);
        let fields = fields.iter().map(|field| {
            let ty = self.links.lower_field(field, &place)?;
            let ty = ty.replace(&|leaf| ty::put_for(&own, args, &leaf));
            Ok((field.name.clone(), self.as_written(&mut solver, &ty)?))
        });
        fields.collect::<Found<_>>().map(Some)
    }
}

/// `None` if it has no fields, or no such variant.
pub(super) fn fields_of_node<'n>(
    node: &'n TypeDefNode,
    variant: Option<&str>,
) -> Option<&'n [FieldNode]> {
    match (node, variant) {
        (TypeDefNode::Struct(node), None) => Some(&node.fields),
        (TypeDefNode::Union(node), None) => Some(&node.fields),
        (TypeDefNode::Enum(node), Some(name)) => {
            let mut variants = node.variants.iter();
            let own = variants.find(|own| own.name == name);
            own.map(|own| &own.fields[..])
        }
        _ => None,
    }
}

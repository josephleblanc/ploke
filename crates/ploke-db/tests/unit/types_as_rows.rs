//! The rows of types, of what types contain, and of where types are used, compared with the parsed graph.
//!
//! As in [`nodes_as_rows`](super::nodes_as_rows): everything is taken apart without `..`, and compared both ways.

use std::collections::BTreeMap;

use cozo::DataValue;
use syn_parser::parser::graph::CodeGraph;
use syn_parser::parser::nodes::*;
use syn_parser::parser::type_nodes::*;
use syn_parser::parser::types::{
    GenericParamKind, GenericParamNode, TypeWherePredicate, WherePredicate,
};

use super::nodes_as_rows::{Expected, Values, int, maybe, node, put, string, strings};
use super::source_to_rows::Tables;

const TYPES: [&str; 14] = [
    "named_type",
    "reference_type",
    "slice_type",
    "array_type",
    "tuple_type",
    "function_type",
    "never_type",
    "inferred_type",
    "raw_pointer_type",
    "trait_object_type",
    "impl_trait_type",
    "trait_ref_type",
    "paren_type",
    "macro_type",
];
/// Tables that say more about the place of a type use. Each use has a row in one of them at most.
const SLOTS: [&str; 9] = [
    "type_use_param_slot",
    "type_use_field_slot",
    "type_use_trait_super_slot",
    "type_use_generic_bound_slot",
    "type_use_generic_param_bound_slot",
    "type_use_where_subject_slot",
    "type_use_where_bound_slot",
    "type_use_where_generic_param_bound_slot",
    "type_use_associated_type_bound_slot",
];

fn list<T: ToCozoUuid + Copy>(ids: &[T]) -> DataValue {
    DataValue::List(ids.iter().map(|id| id.to_cozo_uuid()).collect())
}

fn traits(bounds: &[Bound]) -> DataValue {
    let ids = bounds.iter().map(|bound| bound.trait_ref.to_cozo_uuid());
    DataValue::List(ids.collect())
}

/// What is written in front of the trait.
fn modifiers(bound: &Bound) -> Values {
    let polarity = match bound.polarity {
        Polarity::Positive => "Positive",
        Polarity::Maybe => "Maybe",
    };
    vec![
        ("is_tilde_const", flag(bound.is_tilde_const)),
        ("polarity", string(polarity)),
        ("for_lifetimes", strings(&bound.for_lifetimes)),
    ]
}

fn flag(value: bool) -> DataValue {
    DataValue::from(value)
}

#[derive(Default)]
struct Types(Expected);

impl Types {
    /// `at` is `None` where a type has one child of this kind, which is stored as -1.
    fn child(
        &mut self,
        parent: impl ToCozoUuid,
        kind: &str,
        at: Option<usize>,
        child: impl ToCozoUuid,
    ) {
        let values = vec![
            ("parent_type_id", parent.to_cozo_uuid()),
            ("child_type_id", child.to_cozo_uuid()),
            ("kind", string(kind)),
            ("position", at.map_or(DataValue::from(-1), int)),
            ("is_tilde_const", flag(false)),
            ("for_lifetimes", strings(&[])),
        ];
        self.0.row("type_contains", values);
    }

    fn children<T: ToCozoUuid + Copy>(
        &mut self,
        parent: impl ToCozoUuid + Copy,
        kind: &str,
        all: &[T],
    ) {
        for (at, child) in all.iter().enumerate() {
            self.child(parent, kind, Some(at), *child);
        }
    }

    fn child_bounds(&mut self, parent: impl ToCozoUuid + Copy, bounds: &[Bound]) {
        for (at, bound) in bounds.iter().enumerate() {
            let mut values = vec![
                ("parent_type_id", parent.to_cozo_uuid()),
                ("child_type_id", bound.trait_ref.to_cozo_uuid()),
                ("kind", string("TraitBound")),
                ("position", int(at)),
            ];
            values.extend(modifiers(bound));
            self.0.row("type_contains", values);
        }
    }

    fn type_row(&mut self, table: &str, id: impl ToCozoUuid, mut values: Values) {
        values.push(("type_id", id.to_cozo_uuid()));
        self.0.row(table, values);
    }

    fn arguments(&mut self, id: impl ToCozoUuid + Copy, args: &[SegmentArgs]) {
        let mut position = 0;
        for SegmentArgs { segment, args } in args {
            let nothing = || DataValue::Null;
            let rows: Vec<_> = match args {
                GenericArgs::Fn { inputs, output } => {
                    let inputs = inputs.iter().map(|id| ("FunctionParam", id));
                    let output = output.iter().map(|id| ("FunctionReturn", id));
                    let all = inputs.chain(output);
                    all.map(|(kind, id)| (kind, nothing(), nothing(), nothing(), Some((kind, *id))))
                        .collect()
                }
                GenericArgs::Angle(args) => args
                    .iter()
                    .map(|arg| match arg {
                        GenericArg::Lifetime(name) => {
                            ("Lifetime", string(name), nothing(), nothing(), None)
                        }
                        GenericArg::Type(id) => {
                            let child = Some(("Argument", *id));
                            ("Type", nothing(), nothing(), nothing(), child)
                        }
                        GenericArg::Const(value) => {
                            ("Const", nothing(), nothing(), string(value), None)
                        }
                        GenericArg::Assoc {
                            name,
                            own_args,
                            value,
                        } => {
                            let (kind, value, child) = match value {
                                AssocValue::Type(id) => ("AssocType", nothing(), Some(*id)),
                                AssocValue::Const(value) => ("AssocConst", string(value), None),
                                AssocValue::Bounds(id) => {
                                    ("AssocBounds", nothing(), Some((*id).into()))
                                }
                            };
                            let child = child.map(|id| ("Argument", id));
                            (kind, string(name), maybe(own_args), value, child)
                        }
                    })
                    .collect(),
            };
            for (kind, name, own_args, value, child) in rows {
                if let Some((kind, child)) = child {
                    self.child(id, kind, Some(position), child);
                }
                let values = vec![
                    ("position", int(position)),
                    ("segment", int(*segment)),
                    ("kind", string(kind)),
                    ("name", name),
                    ("own_args", own_args),
                    ("value", value),
                ];
                self.type_row("type_argument", id, values);
                position += 1;
            }
        }
    }

    fn a_type(&mut self, of: &TypeNode) {
        match of {
            TypeNode::Named(node) => {
                let id = node.id();
                let NamedType {
                    path,
                    args,
                    qualifier,
                } = node.shape();
                self.type_row("named_type", id, vec![("path", strings(path))]);
                if let Some(Qualifier {
                    self_type,
                    of_trait,
                }) = qualifier
                {
                    self.child(id, "QualifiedSelf", None, *self_type);
                    if let Some(of_trait) = of_trait {
                        self.child(id, "QualifiedTrait", None, *of_trait);
                    }
                }
                self.arguments(id, args);
            }
            TypeNode::Reference(node) => {
                let id = node.id();
                let ReferenceType {
                    lifetime,
                    is_mutable,
                    referenced,
                } = node.shape();
                let values = vec![
                    ("lifetime", maybe(lifetime)),
                    ("is_mutable", flag(*is_mutable)),
                    ("references_type", referenced.to_cozo_uuid()),
                ];
                self.type_row("reference_type", id, values);
                self.child(id, "Referenced", None, *referenced);
            }
            TypeNode::Slice(node) => {
                let id = node.id();
                let SliceType { element } = node.shape();
                self.type_row(
                    "slice_type",
                    id,
                    vec![("element_type", element.to_cozo_uuid())],
                );
                self.child(id, "Element", None, *element);
            }
            TypeNode::Array(node) => {
                let id = node.id();
                let ArrayType { element, length } = node.shape();
                let values = vec![
                    ("element_type", element.to_cozo_uuid()),
                    ("length", string(length)),
                ];
                self.type_row("array_type", id, values);
                self.child(id, "Element", None, *element);
            }
            TypeNode::Tuple(node) => {
                let id = node.id();
                let TupleType { elements } = node.shape();
                self.type_row("tuple_type", id, vec![("element_types", list(elements))]);
                self.children(id, "Element", elements);
            }
            TypeNode::Function(node) => {
                let id = node.id();
                let FunctionType {
                    for_lifetimes,
                    is_variadic,
                    parameters,
                    return_type,
                    is_unsafe,
                    is_extern,
                    abi,
                    names,
                } = node.shape();
                let ParamNames {
                    parameters: names,
                    variadic,
                } = names;
                let values = vec![
                    ("for_lifetimes", strings(for_lifetimes)),
                    ("is_variadic", flag(*is_variadic)),
                    ("is_unsafe", flag(*is_unsafe)),
                    ("is_extern", flag(*is_extern)),
                    ("abi", maybe(abi)),
                    (
                        "param_names",
                        DataValue::List(names.iter().map(maybe).collect()),
                    ),
                    ("variadic_name", maybe(variadic)),
                ];
                self.type_row("function_type", id, values);
                self.children(id, "FunctionParam", parameters);
                if let Some(of) = return_type {
                    self.child(id, "FunctionReturn", None, *of);
                }
            }
            TypeNode::Never(node) => {
                let id = node.id();
                let NeverType {} = node.shape();
                self.type_row("never_type", id, vec![]);
            }
            TypeNode::Inferred(node) => {
                let id = node.id();
                let InferredType {} = node.shape();
                self.type_row("inferred_type", id, vec![]);
            }
            TypeNode::RawPointer(node) => {
                let id = node.id();
                let RawPointerType {
                    is_mutable,
                    pointee,
                } = node.shape();
                let values = vec![
                    ("is_mutable", flag(*is_mutable)),
                    ("points_to", pointee.to_cozo_uuid()),
                ];
                self.type_row("raw_pointer_type", id, values);
                self.child(id, "Pointee", None, *pointee);
            }
            TypeNode::TraitObject(node) => {
                let id = node.id();
                let TraitObjectType {
                    dyn_token,
                    bounds,
                    lifetimes,
                } = node.shape();
                let values = vec![
                    ("dyn_token", flag(*dyn_token)),
                    ("trait_bounds", traits(bounds)),
                    ("lifetimes", strings(lifetimes)),
                ];
                self.type_row("trait_object_type", id, values);
                self.child_bounds(id, bounds);
            }
            TypeNode::ImplTrait(node) => {
                let id = node.id();
                let ImplTraitType {
                    bounds,
                    lifetimes,
                    captures,
                } = node.shape();
                let captures = captures.as_deref().map_or(DataValue::Null, strings);
                let values = vec![
                    ("trait_bounds", traits(bounds)),
                    ("lifetimes", strings(lifetimes)),
                    ("captures", captures),
                ];
                self.type_row("impl_trait_type", id, values);
                self.child_bounds(id, bounds);
            }
            TypeNode::TraitRef(node) => {
                let id = node.id();
                let TraitRef { path, args } = node.shape();
                self.type_row("trait_ref_type", id, vec![("path", strings(path))]);
                self.arguments(id, args);
            }
            TypeNode::Paren(node) => {
                let id = node.id();
                let ParenType { inner } = node.shape();
                self.type_row("paren_type", id, vec![("inner_type", inner.to_cozo_uuid())]);
                self.child(id, "Inner", None, *inner);
            }
            TypeNode::Macro(node) => {
                let id = node.id();
                let MacroType {
                    name,
                    tokens,
                    brackets,
                } = node.shape();
                let brackets = match brackets {
                    MacroBrackets::Paren => "Paren",
                    MacroBrackets::Brace => "Brace",
                    MacroBrackets::Bracket => "Bracket",
                };
                let values = vec![
                    ("name", string(name)),
                    ("tokens", string(tokens)),
                    ("brackets", string(brackets)),
                ];
                self.type_row("macro_type", id, values);
            }
        }
    }

    /// `place`: the columns of the slot table.
    fn used(
        &mut self,
        role: &str,
        owner: impl Into<AnyNodeId>,
        root: impl ToCozoUuid,
        mut place: Values,
    ) {
        for (column, value) in [
            ("is_tilde_const", flag(false)),
            ("for_lifetimes", strings(&[])),
        ] {
            if !place.iter().any(|(given, _)| *given == column) {
                place.push((column, value));
            }
        }
        place.push(("role", string(role)));
        place.push(("owner_id", node(owner)));
        place.push(("root_type_id", root.to_cozo_uuid()));
        self.0.row("type_use", place);
    }

    fn used_bound(
        &mut self,
        role: &str,
        owner: impl Into<AnyNodeId>,
        bound: &Bound,
        place: Values,
    ) {
        let place = [place, modifiers(bound)].concat();
        self.used(role, owner, bound.trait_ref, place);
    }

    fn lifetimes(
        &mut self,
        owner: impl Into<AnyNodeId>,
        kind: &str,
        index: usize,
        subject: Option<&String>,
        names: &[String],
    ) {
        let owner = owner.into();
        for (at, name) in names.iter().enumerate() {
            let values = vec![
                ("owner_id", node(owner)),
                ("kind", string(kind)),
                ("index", int(index)),
                ("position", int(at)),
                ("lifetime", string(name)),
                ("subject", maybe(&subject.cloned())),
            ];
            self.0.row("lifetime_bound", values);
        }
    }

    fn bounds(
        &mut self,
        owner: impl Into<AnyNodeId>,
        generics: &[GenericParamNode],
        predicates: &[WherePredicate],
        scope: Scope<'_>,
    ) {
        let owner = owner.into();
        for (index, generic) in generics.iter().enumerate() {
            let (bounds, lifetimes) = match &generic.kind {
                GenericParamKind::Type {
                    name: _,
                    bounds,
                    lifetimes,
                    default,
                } => {
                    if let Some(of) = *default {
                        self.used("GenericParamDefault", generic.id, of, vec![]);
                    }
                    (bounds, lifetimes)
                }
                GenericParamKind::Const { type_id, .. } => {
                    self.used("ConstParamType", generic.id, *type_id, vec![]);
                    continue;
                }
                GenericParamKind::Lifetime { .. } => continue,
            };
            self.lifetimes(owner, "GenericParam", index, None, lifetimes);
            for (at, bound) in bounds.iter().enumerate() {
                let place = vec![
                    ("generic_param_index", int(index)),
                    ("bound_index", int(at)),
                ];
                self.used_bound("GenericBound", owner, bound, place.clone());
                let place = [place, vec![("containing_owner_id", node(owner))]].concat();
                self.used_bound("GenericParamBound", generic.id, bound, place);
            }
        }
        for (index, predicate) in predicates.iter().enumerate() {
            let predicate = match predicate {
                WherePredicate::Type(predicate) => predicate,
                WherePredicate::Lifetime { lifetime, bounds } => {
                    self.lifetimes(owner, "WhereLifetime", index, Some(lifetime), bounds);
                    continue;
                }
            };
            let TypeWherePredicate {
                for_lifetimes,
                subject,
                bounds,
                lifetimes,
            } = predicate;
            self.lifetimes(owner, "WhereType", index, None, lifetimes);
            let place = vec![("predicate_index", int(index))];
            let names = vec![("for_lifetimes", strings(for_lifetimes))];
            self.used(
                "WherePredicateSubject",
                owner,
                *subject,
                [place.clone(), names].concat(),
            );
            // `T: Bound` is also a bound of the parameter `T`, of this item or of the impl or trait around it.
            let parameter = scope.parameter(generics, (*subject).into());
            for (at, bound) in bounds.iter().enumerate() {
                let place = [place.clone(), vec![("bound_index", int(at))]].concat();
                self.used_bound("WherePredicateBound", owner, bound, place.clone());
                if let Some(parameter) = parameter {
                    let place = [place, vec![("containing_owner_id", node(owner))]].concat();
                    self.used_bound("WhereGenericParamBound", parameter.id, bound, place);
                }
            }
        }
    }

    fn fields(&mut self, fields: &[FieldNode]) {
        for (index, field) in fields.iter().enumerate() {
            let place = vec![("field_index", int(index))];
            self.used("FieldType", field.id, field.type_id, place);
        }
    }

    fn methods(&mut self, methods: &[MethodNode], scope: Scope<'_>) {
        for method in methods {
            self.bounds(
                method.id,
                &method.generic_params,
                &method.where_predicates,
                scope,
            );
            for (index, parameter) in method.parameters.iter().enumerate() {
                let place = vec![("param_index", int(index))];
                self.used("MethodParam", method.id, parameter.type_id, place);
            }
            if let Some(of) = method.return_type {
                self.used("MethodReturn", method.id, of, vec![]);
            }
        }
    }

    fn associated(&mut self, consts: &[AssocConstNode], all: &[AssocTypeNode], scope: Scope<'_>) {
        for item in consts {
            self.used("ConstType", item.id, item.type_id, vec![]);
        }
        for item in all {
            self.lifetimes(item.id, "AssocType", 0, None, &item.lifetimes);
            self.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
            if let Some(of) = item.type_id {
                self.used("TypeAliasTarget", item.id, of, vec![]);
            }
        }
    }
}

/// What a name in a `where` can stand for besides the parameters of its own item.
#[derive(Clone, Copy)]
struct Scope<'a> {
    types: &'a [TypeNode],
    /// The parameters of the impl or trait around the item.
    around: &'a [GenericParamNode],
    /// `T` in `impl<T> Shape for T`, which is `Self` there.
    this: Option<&'a GenericParamNode>,
}

impl<'a> Scope<'a> {
    /// The type parameter that a type is, if it is only its name.
    fn parameter(
        &self,
        own: &'a [GenericParamNode],
        of: AnyTypeId,
    ) -> Option<&'a GenericParamNode> {
        let written = self.types.iter().find(|node| node.id() == of);
        let Some(TypeNode::Named(written)) = written else {
            return None;
        };
        let [name] = &written.path[..] else {
            return None;
        };
        if !written.args.is_empty() || written.qualifier.is_some() {
            return None;
        }
        if name == "Self" {
            return self.this;
        }
        let all = own.iter().chain(self.around);
        let mut types = all.filter(|generic| matches!(generic.kind, GenericParamKind::Type { .. }));
        types.find(|generic| generic.kind.name() == Some(name))
    }
}

/// The nodes that use types are taken apart in `nodes_as_rows`, which says which fields are left to this test.
pub fn expected(graph: &CodeGraph) -> Vec<String> {
    let types = &graph.type_graph;
    let scope = Scope {
        types,
        around: &[],
        this: None,
    };
    let mut all = Types::default();
    types.iter().for_each(|of| all.a_type(of));
    for item in &graph.functions {
        all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
        for (index, parameter) in item.parameters.iter().enumerate() {
            let place = vec![("param_index", int(index))];
            all.used("FunctionParam", item.id, parameter.type_id, place);
        }
        if let Some(of) = item.return_type {
            all.used("FunctionReturn", item.id, of, vec![]);
        }
    }
    for item in &graph.defined_types {
        match item {
            TypeDefNode::Struct(item) => {
                all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
                all.fields(&item.fields);
            }
            TypeDefNode::Union(item) => {
                all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
                all.fields(&item.fields);
            }
            TypeDefNode::Enum(item) => {
                all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
                item.variants
                    .iter()
                    .for_each(|variant| all.fields(&variant.fields));
            }
            TypeDefNode::TypeAlias(item) => {
                all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
                all.used("TypeAliasTarget", item.id, item.type_id, vec![]);
            }
        }
    }
    for item in &graph.traits {
        let scope = Scope {
            around: &item.generic_params,
            ..scope
        };
        all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
        all.lifetimes(item.id, "TraitSuper", 0, None, &item.super_lifetimes);
        for (index, of) in item.super_traits.iter().enumerate() {
            all.used_bound(
                "TraitSuper",
                item.id,
                of,
                vec![("supertrait_index", int(index))],
            );
        }
        for bound in &item.associated_type_bounds {
            let place = vec![
                ("associated_type_index", int(bound.associated_type_index)),
                ("associated_type_name", string(&bound.associated_type_name)),
                ("bound_index", int(bound.bound_index)),
            ];
            all.used_bound("AssociatedTypeBound", item.id, &bound.bound, place);
        }
        all.methods(&item.methods, scope);
        all.associated(&item.assoc_consts, &item.assoc_types, scope);
    }
    for item in &graph.impls {
        let scope = Scope {
            around: &item.generic_params,
            this: scope.parameter(&item.generic_params, item.self_type.into()),
            ..scope
        };
        all.bounds(item.id, &item.generic_params, &item.where_predicates, scope);
        all.used("ImplSelf", item.id, item.self_type, vec![]);
        if let Some(of) = item.trait_type {
            all.used("ImplTrait", item.id, of, vec![]);
        }
        all.methods(&item.methods, scope);
        all.associated(&item.assoc_consts, &item.assoc_types, scope);
    }
    for item in &graph.consts {
        all.used("ConstType", item.id, item.type_id, vec![]);
    }
    for item in &graph.statics {
        all.used("StaticType", item.id, item.type_id, vec![]);
    }
    all.0.into_rows()
}

/// A type use is shown together with its row in one of [`SLOTS`]. Its own ID is only what joins the two.
pub fn stored(tables: &Tables) -> Vec<String> {
    let mut rows = Vec::new();
    for table in TYPES
        .into_iter()
        .chain(["type_contains", "type_argument", "lifetime_bound"])
    {
        for row in tables.of(table) {
            put(&mut rows, table, row.clone());
        }
    }
    let mut slots = BTreeMap::new();
    for slot in SLOTS.into_iter().flat_map(|table| tables.of(table)) {
        let mut slot = slot.clone();
        let id = slot.remove("type_use_id").expect("the use");
        assert!(slots.insert(id, slot).is_none(), "two slots for one use");
    }
    for row in tables.of("type_use") {
        let mut row = row.clone();
        let id = row.remove("id").expect("an ID");
        row.extend(slots.remove(&id).unwrap_or_default());
        put(&mut rows, "type_use", row);
    }
    assert!(slots.is_empty(), "slots without a use: {slots:?}");
    rows
}

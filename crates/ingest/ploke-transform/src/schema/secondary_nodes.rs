use super::*;
use crate::define_schema;
// NOTE: Likely the following fields are temporary.
//  - function_id (id of the owning function)
//  - param_index (could be rolled into the name? might be better here.)
// TODO: Test and evaluate with queries.
define_schema!(ParamNodeSchema {
    "param" keyed_by [param_index],
    function_id: "Uuid",
    is_mutable: "Bool",
    is_self: "Bool",
    name: "String?",
    param_index: "Int",
    type_id: "Uuid",
});

// TODO: Link to:
//  - fields (FieldNode)
//  - attributes (Attribute)
//  -> Change discriminant to Int
define_schema!(VariantNodeSchema {
    "variant",
    id: "Uuid",
    name: "String",
    owner_id: "Uuid",
    index: "Int",
    discriminant: "String?",
    cfgs: "[String]?"
});

// TODO: Link to:
//  - attributes (Attribute)
//
// Added:
//  - owner_id
//  - index
// NOTE: Currently somewhat overloaded, due to having fields without names from enum variants,
// but I might want to change this so the fields nave names assigned by index+variant parent in the
// code_visitor
define_schema!(FieldNodeSchema {
    "field",
    id: "Uuid",
    name: "String?",
    owner_id: "Uuid",
    index: "Int",
    type_id: "Uuid",
    vis_kind: "String",
    vis_path: "[String]?",
    cfgs: "[String]?"
});

// NOTE: Leaving it in for now, but may remove
//  - owner_id (AnyNodeId)
//  - attr_index (possibly, could actually be useful)
define_schema!(AttributeNodeSchema {
    "attribute" keyed_by [index],
    name: "String",
    owner_id: "Uuid",
    index: "Int",
    args: "[String]",
    value: "String?"
});

// NOTE: Split GenericParamNode into:
//  - GenericTypeNode
//  - GenericLifetimeNode
//  - GenericConstNode
// NOTE: Likely temporary, consider removing later
//  - owner_id (will likely remove after debugging)
//  - param_index (might want to keep this one)
define_schema!(GenericTypeNodeSchema {
    "generic_type",
    id: "Uuid",
    name: "String",
    owner_id: "Uuid",
    param_index: "Int",
    kind: "String",
    bounds: "[Uuid]",
    default: "Uuid?",
});

define_schema!(GenericLifetimeNodeSchema {
    "generic_lifetime",
    id: "Uuid",
    name: "String",
    owner_id: "Uuid",
    param_index: "Int",
    kind: "String",
    bounds: "[String]",
});

define_schema!(GenericConstNodeSchema {
    "generic_const",
    id: "Uuid",
    name: "String",
    owner_id: "Uuid",
    param_index: "Int",
    kind: "String",
    type_id: "Uuid",
    default: "String?",
});

// `'a` in the bounds of an item: `T: 'a`, `trait Tr: 'a`, `type Out: 'a;` and `where T: 'a`. The bounds of a lifetime are
// in `generic_lifetime`. The place is the index among all bounds, which traits share by the `bound_index` of their
// `type_use`. Before it comes the index of the predicate, if it is in a `where`.
define_schema!(LifetimeBoundSchema {
    "lifetime_bound" keyed_by [place],
    owner_id: "Uuid",
    place: "[Int]",
    name: "String",
});

// `where 'a: 'b + 'c`. The index counts every predicate of the item, those of types too. Those are in the tables of
// `type_use`.
define_schema!(LifetimePredicateSchema {
    "lifetime_predicate" keyed_by [predicate_index],
    owner_id: "Uuid",
    predicate_index: "Int",
    lifetime: "String",
    bounds: "[String]",
});

use super::*;
use crate::define_schema;

// TODO: Link to:
//  - parameters (ParamData)
//  - generic_params (GenericParamNode)
//  - attributes (Attribute)
// NOTE: Temporary field (probably remove later)
//  - owner_id (impl id)
// ANCHOR: method_node_schema
define_schema!(MethodNodeSchema {
    "method",
    id: "Uuid",
    name: "String",
    span: "[Int; 2]?",
    vis_kind: "String",
    vis_path: "[String]?",
    docstring: "String?",
    body: "String?",
    tracking_hash: "Uuid",
    cfgs: "[String]",
    is_const: "Bool",
    is_async: "Bool",
    is_unsafe: "Bool",
    is_extern: "Bool",
    abi: "String?",
    is_variadic: "Bool",
    variadic_name: "String?",
    owner_id: "Uuid",
});
// ANCHOR_END: method_node_schema

// `const` in an impl or a trait. A free one is in `const`.
define_schema!(AssocConstNodeSchema {
    "assoc_const",
    id: "Uuid",
    name: "String",
    span: "[Int; 2]?",
    vis_kind: "String",
    vis_path: "[String]?",
    ty_id: "Uuid",
    value: "String?",
    docstring: "String?",
    tracking_hash: "Uuid",
    cfgs: "[String]",
    owner_id: "Uuid",
});

// `type` in an impl or a trait. A free one is in `type_alias`. `ty_id` is null without a default.
define_schema!(AssocTypeNodeSchema {
    "assoc_type",
    id: "Uuid",
    name: "String",
    span: "[Int; 2]?",
    vis_kind: "String",
    vis_path: "[String]?",
    ty_id: "Uuid?",
    docstring: "String?",
    tracking_hash: "Uuid",
    cfgs: "[String]",
    owner_id: "Uuid",
});

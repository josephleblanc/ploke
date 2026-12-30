use super::*;
use crate::define_schema;

/// Helper function to insert all currnetly handled types' relations into the cozo database at
/// once. Logs the created script inside the `create_and_insert` function using target: "db" on
/// "info"
pub fn create_and_insert_types(db: &Db<MemStorage>) -> Result<(), TransformError> {
    NamedTypeSchema::SCHEMA.create_and_insert(db)?;
    ReferenceTypeSchema::SCHEMA.create_and_insert(db)?;
    SliceTypeSchema::SCHEMA.create_and_insert(db)?;
    ArrayTypeSchema::SCHEMA.create_and_insert(db)?;
    TupleTypeSchema::SCHEMA.create_and_insert(db)?;
    FunctionTypeSchema::SCHEMA.create_and_insert(db)?;
    NeverTypeSchema::SCHEMA.create_and_insert(db)?;
    InferredTypeSchema::SCHEMA.create_and_insert(db)?;
    RawPointerTypeSchema::SCHEMA.create_and_insert(db)?;
    TraitObjectTypeSchema::SCHEMA.create_and_insert(db)?;
    ImplTraitTypeSchema::SCHEMA.create_and_insert(db)?;
    TraitRefTypeSchema::SCHEMA.create_and_insert(db)?;
    ParenTypeSchema::SCHEMA.create_and_insert(db)?;
    MacroTypeSchema::SCHEMA.create_and_insert(db)?;
    TypeArgumentSchema::SCHEMA.create_and_insert(db)?;

    Ok(())
}

define_schema!(NamedTypeSchema {
    "named_type",
    type_id: "Uuid",
    path: "[String]",
});

define_schema!(ReferenceTypeSchema {
    "reference_type",
    type_id: "Uuid",
    lifetime: "String?",
    is_mutable: "Bool",
    references_type: "Uuid",
});

define_schema!(SliceTypeSchema {
    "slice_type",
    type_id: "Uuid",
    element_type: "Uuid",
});

define_schema!(ArrayTypeSchema {
    "array_type",
    type_id: "Uuid",
    element_type: "Uuid",
    length: "String",
});

// Tuple type schema for the cozo database.
// The element_types are a list of possibly repeating `TypeIds` in order of their use in the
// tuple.
define_schema!(TupleTypeSchema {
    "tuple_type",
    type_id: "Uuid",
    element_types: "[Uuid]"
});

// `param_names` has a name or null for each parameter, and is empty if none has a name.
define_schema!(FunctionTypeSchema {
    "function_type",
    type_id: "Uuid",
    for_lifetimes: "[String]",
    is_variadic: "Bool",
    is_unsafe: "Bool",
    is_extern: "Bool",
    abi: "String?",
    param_names: "[String?]",
    variadic_name: "String?",
});

define_schema!(NeverTypeSchema {
    "never_type",
    type_id: "Uuid",
});

define_schema!(InferredTypeSchema {
    "inferred_type",
    type_id: "Uuid",
});

// points_to is in related_types[0]
define_schema!(RawPointerTypeSchema {
    "raw_pointer_type",
    type_id: "Uuid",
    is_mutable: "Bool",
    points_to: "Uuid"
});

define_schema!(TraitObjectTypeSchema {
    "trait_object_type",
    type_id: "Uuid",
    dyn_token: "Bool",
    trait_bounds: "[Uuid]?",
    lifetimes: "[String]",
});

define_schema!(ImplTraitTypeSchema {
    "impl_trait_type",
    type_id: "Uuid",
    trait_bounds: "[Uuid]?",
    lifetimes: "[String]",
    captures: "[String]?",
});

define_schema!(TraitRefTypeSchema {
    "trait_ref_type",
    type_id: "Uuid",
    path: "[String]",
});

define_schema!(ParenTypeSchema {
    "paren_type",
    type_id: "Uuid",
    inner_type: "Uuid",
});

// macro tokens are just the literal string from the macro for now.
define_schema!(MacroTypeSchema {
    "macro_type",
    type_id: "Uuid",
    name: "String",
    tokens: "String",
    brackets: "String",
});

// The generic arguments in the path of a type or trait, one row for each. The type of an argument, if it has one, is in
// `type_contains` at the same position.
// `segment` is the segment of the path that has the argument.
// `name` is that of a lifetime, or `Item` in `Item<'a> = u8`, where `own_args` is `<'a>`.
// `value` is a constant as written.
define_schema!(TypeArgumentSchema {
    "type_argument" keyed_by [position],
    type_id: "Uuid",
    position: "Int",
    segment: "Int",
    kind: "String",
    name: "String?",
    own_args: "String?",
    value: "String?",
});

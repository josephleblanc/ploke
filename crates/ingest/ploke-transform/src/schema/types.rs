use super::*;
use crate::define_schema;

/// Helper function to insert all currnetly handled types' relations into the cozo database at
/// once. Logs the created script inside the `create_and_insert` function using target: "db" on
/// "info"
pub fn create_and_insert_types(db: &Db<MemStorage>) -> Result<(), TransformError> {
    NamedTypeSchema::SCHEMA.create_and_insert(db)?;
    PathArgumentSchema::SCHEMA.create_and_insert(db)?;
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
    TraitBoundTypeSchema::SCHEMA.create_and_insert(db)?;
    ParenTypeSchema::SCHEMA.create_and_insert(db)?;
    MacroTypeSchema::SCHEMA.create_and_insert(db)?;

    Ok(())
}

define_schema!(NamedTypeSchema {
    "named_type",
    type_id: "Uuid",
    path: "[String]",
    global: "Bool",
});

// What `type_contains` does not say about the arguments of a `named_type` or `trait_bound_type`. The place is
// that of `TypePath::visit_arguments`. A type in the arguments has only its row in `type_contains`; for
// `Item = T` that has `T`, and this the name `Item` with the same place.
define_schema!(PathArgumentSchema {
    "path_argument" keyed_by [place],
    type_id: "Uuid",
    place: "[Int]",
    kind: "String",
    name: "String?",
    text: "String?",
});

define_schema!(ReferenceTypeSchema {
    "reference_type",
    type_id: "Uuid",
    lifetime: "String?",
    is_mutable: "Bool",
    references_type: "Uuid",
});

// TODO: Add length
define_schema!(SliceTypeSchema {
    "slice_type",
    type_id: "Uuid",
    element_type: "Uuid",
});

define_schema!(ArrayTypeSchema {
    "array_type",
    type_id: "Uuid",
    element_type: "Uuid",
    size: "Int?",
});

// Tuple type schema for the cozo database.
// The element_types are a list of possibly repeating `TypeIds` in order of their use in the
// tuple.
define_schema!(TupleTypeSchema {
    "tuple_type",
    type_id: "Uuid",
    element_types: "[Uuid]"
});

define_schema!(FunctionTypeSchema {
    "function_type",
    type_id: "Uuid",
    is_unsafe: "Bool",
    is_extern: "Bool",
    abi: "String?",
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
    trait_bounds: "[Uuid]?"
});

define_schema!(ImplTraitTypeSchema {
    "impl_trait_type",
    type_id: "Uuid",
    trait_bounds: "[Uuid]?",
});

define_schema!(TraitBoundTypeSchema {
    "trait_bound_type",
    type_id: "Uuid",
    path: "[String]",
    global: "Bool",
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
});

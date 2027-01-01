//! The items of `fixture_nodes` and `fixture_proc_macros` that the tables of the other files leave out: modules, and
//! items that others need. [`super::super::every_item`] shows if one is missing.

use crate::common::ParanoidArgs;
use crate::common::item_rows;
use crate::common::rows::*;
use ploke_core::ItemKind;
use syn_parser::parser::nodes::Attribute;
use syn_parser::parser::nodes::expected::{ExpectedModuleKind, ItemText};
use syn_parser::parser::nodes::*;
use syn_parser::parser::types::VisibilityKind::{self, Crate, Inherited, Public, Restricted};

/// An item of `fixture_nodes`.
const fn at(
    item_kind: ItemKind,
    relative_file_path: &'static str,
    expected_path: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    ParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path,
        expected_path,
        ident,
        item_kind,
        expected_cfg: None,
    }
}

fn restricted(path: &str) -> VisibilityKind {
    Restricted(vec![path.to_string()])
}

// --- Type aliases ---

const ALIASES: &[&str] = &["crate", "type_alias"];
const INNER_ALIASES: &[&str] = &["crate", "type_alias", "inner"];

const fn alias(path: &'static [&'static str], ident: &'static str) -> ParanoidArgs<'static> {
    at(ItemKind::TypeAlias, "src/type_alias.rs", path, ident)
}

pub fn alias_row(
    name: &'static str,
    visibility: VisibilityKind,
    all: &'static str,
) -> ExpectedTypeAliasNode {
    ExpectedTypeAliasNode {
        name,
        text: whole(all),
        visibility,
        type_id_check: true,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        cfgs: vec![],
    }
}

item_rows! {
    TYPE_ALIASES: TypeAliasNode, as_type_alias;
    alias_private: alias(ALIASES, "InternalCounter")
        => alias_row("InternalCounter", Inherited, "type InternalCounter = i32;"),
    alias_crate: alias(ALIASES, "CrateBuffer")
        => alias_row("CrateBuffer", Crate, "pub(crate) type CrateBuffer = Vec<u8>;"),
    alias_documented_tuple: alias(ALIASES, "Point") => ExpectedTypeAliasNode {
        docstring: Some("Documented public alias for a tuple type"),
        ..alias_row("Point", Public, "/// Documented public alias for a tuple type\npub type Point = (i32, i32);")
    },
    alias_function_pointer: alias(ALIASES, "MathOperation")
        => alias_row("MathOperation", Inherited, "type MathOperation = fn(i32, i32) -> i32;"),
    alias_with_attribute: alias(ALIASES, "OldId") => ExpectedTypeAliasNode {
        attributes: vec![attribute("deprecated", &["note = \"Use NewId instead\""])],
        ..alias_row("OldId", Public, "#[deprecated(note = \"Use NewId instead\")]\npub type OldId = String;")
    },
    alias_of_alias: alias(ALIASES, "IdAlias")
        => alias_row("IdAlias", Public, "pub type IdAlias = SimpleId;"),
    alias_with_where_clause: alias(ALIASES, "ComplexGeneric") => ExpectedTypeAliasNode {
        generic_params: vec![type_param("T", 0)],
        // Two traits and `'static`
        where_bounds: vec![3],
        ..alias_row(
            "ComplexGeneric",
            Public,
            "pub type ComplexGeneric<T>\nwhere\n    T: Clone + Send + 'static,\n= Option<T>;",
        )
    },
    alias_in_module: alias(INNER_ALIASES, "InnerSecret")
        => alias_row("InnerSecret", Inherited, "type InnerSecret = bool;"),
    alias_public_in_module: alias(INNER_ALIASES, "InnerPublic")
        => alias_row("InnerPublic", Public, "pub type InnerPublic = f64;"),
    alias_super_visible: alias(INNER_ALIASES, "OuterPoint")
        => alias_row("OuterPoint", restricted("super"), "pub(super) type OuterPoint = super::Point;"),
    alias_of_inner: alias(ALIASES, "UseInner")
        => alias_row("UseInner", Inherited, "type UseInner = inner::InnerPublic;"),
    alias_of_super_visible: alias(ALIASES, "UseOuterPoint")
        => alias_row("UseOuterPoint", Inherited, "type UseOuterPoint = inner::OuterPoint;"),
    alias_reference: alias(ALIASES, "StrSlice") => ExpectedTypeAliasNode {
        generic_params: vec![lifetime_param("a")],
        ..alias_row("StrSlice", Public, "pub type StrSlice<'a> = &'a str;")
    },
    alias_mutable_reference: alias(ALIASES, "MutStrSlice") => ExpectedTypeAliasNode {
        generic_params: vec![lifetime_param("a")],
        ..alias_row("MutStrSlice", Public, "pub type MutStrSlice<'a> = &'a mut str;")
    },
    alias_raw_pointer: alias(ALIASES, "ConstRawPtr")
        => alias_row("ConstRawPtr", Inherited, "type ConstRawPtr = *const u8;"),
    alias_mutable_raw_pointer: alias(ALIASES, "MutRawPtr")
        => alias_row("MutRawPtr", Inherited, "type MutRawPtr = *mut u8;"),
    alias_array: alias(ALIASES, "ByteArray")
        => alias_row("ByteArray", Public, "pub type ByteArray = [u8; 256];"),
    alias_trait_object: alias(ALIASES, "DynDrawable")
        => alias_row("DynDrawable", Public, "pub type DynDrawable = dyn std::fmt::Debug;"),
    alias_in_consts: at(ItemKind::TypeAlias, "src/const_static.rs", &["crate", "const_static"], "MyInt")
        => ExpectedTypeAliasNode {
            docstring: Some("Type alias used in a constant."),
            ..alias_row("MyInt", Inherited, "/// Type alias used in a constant.\ntype MyInt = i32;")
        },
    alias_of_inner_union: at(ItemKind::TypeAlias, "src/unions.rs", &["crate", "unions"], "UseInnerUnion")
        => alias_row("UseInnerUnion", Inherited, "type UseInnerUnion = inner::InnerPublic;"),
}

// --- Modules ---

const ROOT: &[&str] = &["crate"];

const fn module(
    file: &'static str,
    parent: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    at(ItemKind::Module, file, parent, ident)
}

/// `pub mod name;`
pub fn declared(name: &'static str, all: &'static str) -> ExpectedModuleNode {
    ExpectedModuleNode {
        name,
        path: vec!["crate", name],
        visibility: Public,
        attributes: vec![],
        docstring: None,
        imports: vec![],
        exports_count: 0,
        text: whole(all),
        module_def: ExpectedModuleKind::Declaration,
        cfgs: vec![],
    }
}

/// One `#![allow(..)]` for each name.
fn allowed(names: &[&str]) -> Vec<Attribute> {
    names
        .iter()
        .map(|name| attribute("allow", &[name]))
        .collect()
}

/// A file, with the number of its items, its `#![..]`, and whether it starts with `//!`.
pub fn file(
    name: &'static str,
    file_path: &'static str,
    imports: Vec<&'static str>,
    (items_count, file_attrs, file_docs_is_some): (usize, Vec<Attribute>, bool),
) -> ExpectedModuleNode {
    ExpectedModuleNode {
        visibility: Inherited,
        imports,
        text: ItemText::FILE,
        module_def: ExpectedModuleKind::FileBased {
            file_path,
            items_count,
            file_attrs,
            file_docs_is_some,
        },
        ..declared(name, "")
    }
}

/// `mod name { .. }`. `text` runs from its first line to the brace with that indentation.
pub fn inline(
    path: Vec<&'static str>,
    visibility: VisibilityKind,
    text: ItemText,
    imports: Vec<&'static str>,
    items_count: usize,
) -> ExpectedModuleNode {
    ExpectedModuleNode {
        path: path.clone(),
        visibility,
        imports,
        text,
        module_def: ExpectedModuleKind::Inline { items_count },
        ..declared(path[path.len() - 1], "")
    }
}

item_rows! {
    MODULES: ModuleNode, as_module;
    root_of_fixture_nodes: module("src/lib.rs", &[], "crate") => ExpectedModuleNode {
        path: vec!["crate"],
        visibility: Public,
        ..file("crate", "fixture_nodes/src/lib.rs", vec![], (9, vec![], false))
    },
    declares_const_static: module("src/lib.rs", ROOT, "const_static") => declared("const_static", "pub mod const_static;"),
    declares_enums: module("src/lib.rs", ROOT, "enums") => declared("enums", "pub mod enums;"),
    declares_impls: module("src/lib.rs", ROOT, "impls") => declared("impls", "pub mod impls;"),
    declares_imports: module("src/lib.rs", ROOT, "imports") => declared("imports", "pub mod imports;"),
    declares_macros: module("src/lib.rs", ROOT, "macros") => declared("macros", "pub mod macros;"),
    declares_structs: module("src/lib.rs", ROOT, "structs") => declared("structs", "pub mod structs;"),
    declares_traits: module("src/lib.rs", ROOT, "traits") => declared("traits", "pub mod traits;"),
    declares_type_alias: module("src/lib.rs", ROOT, "type_alias") => declared("type_alias", "pub mod type_alias;"),
    declares_unions: module("src/lib.rs", ROOT, "unions") => declared("unions", "pub mod unions;"),
    file_const_static: module("src/const_static.rs", ROOT, "const_static")
        => file("const_static", "src/const_static.rs", vec![], (22, allowed(&["dead_code", "unused_mut"]), true)),
    // Without `CfgEnum`, whose feature is off.
    file_enums: module("src/enums.rs", ROOT, "enums") => file("enums", "src/enums.rs", vec![], (18, vec![], false)),
    file_impls: module("src/impls.rs", ROOT, "impls") => file("impls", "src/impls.rs", vec!["Debug"], (21, vec![], false)),
    file_imports: module("src/imports.rs", ROOT, "imports") => file(
        "imports",
        "src/imports.rs",
        vec![
            "TupleStruct", "UnitStruct", "HashMap", "fmt", "Arc", "MySimpleStruct", "IoResult", "EnumVariant1",
            "TOP_LEVEL_BOOL", "TOP_LEVEL_COUNTER", "IntOrFloat", "documented_macro", "EnumWithData", "SampleEnum1",
            "MyGenTrait", "SimpleTrait", "fs", "File", "Path", "PathBuf", "TraitsMod", "CrateVisibleStruct",
            "CfgStructAlias", "CfgTraitAlias", "crate::traits::*", "std::env::*", "SubItem", "AttributedStruct",
            "SimpleId", "Duration", "serde", "SerdeAlias",
        ],
        // The imports, 3 modules, 5 functions and 4 items in their code. Arguments are kept as tokens, so with spaces.
        (44, allowed(&["unused_imports", "clippy :: single_component_path_imports"]), true),
    ),
    file_macros: module("src/macros.rs", ROOT, "macros")
        => file("macros", "src/macros.rs", vec!["documented_macro"], (5, allowed(&["unused_macros"]), true)),
    file_structs: module("src/structs.rs", ROOT, "structs") => file("structs", "src/structs.rs", vec![], (8, vec![], false)),
    file_traits: module("src/traits.rs", ROOT, "traits") => file("traits", "src/traits.rs", vec!["Debug"], (20, vec![], false)),
    file_type_alias: module("src/type_alias.rs", ROOT, "type_alias")
        => file("type_alias", "src/type_alias.rs", vec![], (20, vec![], false)),
    file_unions: module("src/unions.rs", ROOT, "unions") => file("unions", "src/unions.rs", vec![], (9, vec![], false)),
    inline_in_const_static: module("src/const_static.rs", &["crate", "const_static"], "inner_mod")
        => inline(vec!["crate", "const_static", "inner_mod"], Inherited, text("mod inner_mod {", "\n}"), vec![], 2),
    inline_in_impls: module("src/impls.rs", &["crate", "impls"], "inner")
        => inline(vec!["crate", "impls", "inner"], Inherited, text("mod inner {", "\n}"), vec!["SimpleStruct", "SimpleTrait"], 5),
    inline_in_traits: module("src/traits.rs", &["crate", "traits"], "inner")
        => inline(vec!["crate", "traits", "inner"], Inherited, text("mod inner {", "\n}"), vec![], 3),
    inline_in_type_alias: module("src/type_alias.rs", ALIASES, "inner")
        => inline(vec!["crate", "type_alias", "inner"], Inherited, text("mod inner {", "\n}"), vec![], 3),
    inline_in_unions: module("src/unions.rs", &["crate", "unions"], "inner")
        => inline(vec!["crate", "unions", "inner"], Inherited, text("mod inner {", "\n}"), vec![], 2),
    inline_trait_chain: module("src/imports.rs", IMPORTS, "trait_chain") => inline(
        vec!["crate", "imports", "trait_chain"], Public, text("pub mod trait_chain {", "\n}"), vec!["ChainPublicTraitAlias"], 1,
    ),
    inline_trait_chain_stage: module("src/imports.rs", IMPORTS, "trait_chain_stage") => inline(
        vec!["crate", "imports", "trait_chain_stage"],
        Public,
        text("pub mod trait_chain_stage {", "\n}"),
        vec!["StageOneTraitAlias"],
        1,
    ),
    inline_sub_imports: module("src/imports.rs", IMPORTS, "sub_imports") => inline(
        vec!["crate", "imports", "sub_imports"],
        Public,
        text("pub mod sub_imports {", "\n}"),
        vec!["fmt", "DocumentedEnum", "Arc", "NestedItem", "TupleStruct"],
        9,
    ),
    inline_nested_sub: module("src/imports.rs", SUB_IMPORTS, "nested_sub") => inline(
        vec!["crate", "imports", "sub_imports", "nested_sub"], Public, text("pub mod nested_sub {", "\n    }"), vec![], 1,
    ),
    inline_restricted_scope: module("src/imports.rs", SUB_IMPORTS, "restricted_scope") => inline(
        vec!["crate", "imports", "sub_imports", "restricted_scope"],
        Public,
        text("pub mod restricted_scope {", "\n    }"),
        vec!["RestrictedTraitAlias"],
        1,
    ),
    root_of_proc_macros: ParanoidArgs { fixture: "fixture_proc_macros", ..module("src/lib.rs", &[], "crate") }
        => ExpectedModuleNode {
            path: vec!["crate"],
            visibility: Public,
            ..file("crate", "fixture_proc_macros/src/lib.rs", vec!["TokenStream"], (4, vec![], true))
        },
}

// --- Structs ---

const IMPORTS: &[&str] = &["crate", "imports"];
const SUB_IMPORTS: &[&str] = &["crate", "imports", "sub_imports"];
const CONSTS: &[&str] = &["crate", "const_static"];
const IMPLS: &[&str] = &["crate", "impls"];

const fn structure(
    file: &'static str,
    path: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    at(ItemKind::Struct, file, path, ident)
}

pub fn struct_row(
    name: &'static str,
    visibility: VisibilityKind,
    text: ItemText,
) -> ExpectedStructNode {
    ExpectedStructNode {
        name,
        visibility,
        fields: vec![],
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        text,
        cfgs: vec![],
    }
}

item_rows! {
    STRUCTS: StructNode, as_struct;
    struct_container: structure("src/const_static.rs", CONSTS, "Container")
        => struct_row("Container", Inherited, whole("struct Container;")),
    struct_simple_in_consts: structure("src/const_static.rs", CONSTS, "SimpleStruct") => ExpectedStructNode {
        fields: vec![field("x", Inherited), field("y", Inherited)],
        ..struct_row("SimpleStruct", Inherited, text("struct SimpleStruct {", "\n}"))
    },
    struct_simple_in_impls: structure("src/impls.rs", IMPLS, "SimpleStruct") => ExpectedStructNode {
        fields: vec![field("data", Public)],
        ..struct_row("SimpleStruct", Public, text("pub struct SimpleStruct {", "\n}"))
    },
    struct_private_in_impls: structure("src/impls.rs", IMPLS, "PrivateStruct") => ExpectedStructNode {
        fields: vec![field("secret", Inherited)],
        ..struct_row("PrivateStruct", Inherited, text("struct PrivateStruct {", "\n}"))
    },
    struct_generic_in_impls: structure("src/impls.rs", IMPLS, "GenericStruct") => ExpectedStructNode {
        fields: vec![field("value", Public)],
        generic_params: vec![type_param("T", 0)],
        ..struct_row("GenericStruct", Public, text("pub struct GenericStruct<T> {", "\n}"))
    },
    struct_in_inner_of_impls: structure("src/impls.rs", &["crate", "impls", "inner"], "InnerStruct")
        => struct_row("InnerStruct", Inherited, whole("struct InnerStruct;")),
    struct_sub_item: structure("src/imports.rs", SUB_IMPORTS, "SubItem")
        => struct_row("SubItem", Public, whole("pub struct SubItem;")),
    struct_nested_item: structure("src/imports.rs", &["crate", "imports", "sub_imports", "nested_sub"], "NestedItem")
        => struct_row("NestedItem", Public, whole("pub struct NestedItem;")),
    struct_cfg_only: structure("src/structs.rs", &["crate", "structs"], "CfgOnlyStruct") => ExpectedStructNode {
        docstring: Some("Struct used for cfg-gated import coverage."),
        ..struct_row(
            "CfgOnlyStruct",
            Public,
            whole("/// Struct used for cfg-gated import coverage.\npub struct CfgOnlyStruct;"),
        )
    },
}

// --- Functions ---

const fn function(
    file: &'static str,
    path: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    at(ItemKind::Function, file, path, ident)
}

/// Public, with a body and no result.
pub fn function_row(
    name: &'static str,
    parameters: Vec<ExpectedParamData>,
    text: ItemText,
) -> ExpectedFunctionNode {
    ExpectedFunctionNode {
        header: plain_header(),
        variadic: None,
        name,
        visibility: Public,
        parameters,
        return_type_is_some: false,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        body_is_some: true,
        text,
        cfgs: vec![],
    }
}

item_rows! {
    FUNCTIONS: FunctionNode, as_function;
    function_const: function("src/const_static.rs", CONSTS, "five") => ExpectedFunctionNode {
        header: ExpectedFnHeader {
            is_const: true,
            ..plain_header()
        },
        visibility: Inherited,
        return_type_is_some: true,
        ..function_row("five", vec![], text("const fn five() -> i32 {", "\n}"))
    },
    function_with_attribute: function("src/const_static.rs", CONSTS, "use_all_const_static") => ExpectedFunctionNode {
        attributes: vec![attribute("allow", &["unused_variables", "clippy :: let_unit_value"])],
        ..function_row(
            "use_all_const_static",
            vec![],
            text("#[allow(unused_variables, clippy::let_unit_value)]\npub fn use_all_const_static() {", "\n}"),
        )
    },
    function_for_tests: ParanoidArgs {
        expected_cfg: Some(&["test"]),
        ..function("src/enums.rs", &["crate", "enums"], "ensure_features")
    } => ExpectedFunctionNode {
        visibility: Inherited,
        cfgs: vec!["test"],
        ..function_row("ensure_features", vec![], text("#[cfg(test)]\nfn ensure_features() {", "\n}"))
    },
    function_import_param: function("src/imports.rs", IMPORTS, "renamed_local_struct_import_param") => function_row(
        "renamed_local_struct_import_param",
        vec![param("_value")],
        whole("pub fn renamed_local_struct_import_param(_value: MySimpleStruct) {}"),
    ),
    function_glob_bound: function("src/imports.rs", IMPORTS, "glob_imported_documented_trait_bound") => ExpectedFunctionNode {
        generic_params: vec![type_param("T", 1)],
        ..function_row(
            "glob_imported_documented_trait_bound",
            vec![param("_value")],
            whole("pub fn glob_imported_documented_trait_bound<T: DocumentedTrait>(_value: &T) {}"),
        )
    },
    function_reexport_bound: function("src/imports.rs", IMPORTS, "multi_hop_reexport_trait_bound") => ExpectedFunctionNode {
        generic_params: vec![type_param("T", 1)],
        ..function_row(
            "multi_hop_reexport_trait_bound",
            vec![param("_value")],
            whole("pub fn multi_hop_reexport_trait_bound<T: trait_chain::ChainPublicTraitAlias>(_value: &T) {}"),
        )
    },
    function_alias_param: function("src/imports.rs", IMPORTS, "crate_boundary_type_alias_param") => function_row(
        "crate_boundary_type_alias_param",
        vec![param("_value")],
        whole("pub fn crate_boundary_type_alias_param(_value: SimpleId) {}"),
    ),
    function_with_items_inside: function("src/imports.rs", IMPORTS, "use_imported_items")
        => function_row("use_imported_items", vec![], text("pub fn use_imported_items() {", "\n}")),
    function_in_sub_imports: function("src/imports.rs", SUB_IMPORTS, "tuple_struct_from_grandparent_import") => function_row(
        "tuple_struct_from_grandparent_import",
        vec![param("_value")],
        whole("pub fn tuple_struct_from_grandparent_import(_value: TupleStruct) {}"),
    ),
}

// --- Traits ---

pub fn trait_row(
    name: &'static str,
    visibility: VisibilityKind,
    methods: Vec<&'static str>,
    first: &'static str,
) -> ExpectedTraitNode {
    ExpectedTraitNode {
        is_unsafe: false,
        is_auto: false,
        super_lifetimes: vec![],
        name,
        visibility,
        methods,
        assoc_consts: vec![],
        assoc_types: vec![],
        associated_type_bounds: vec![],
        generic_params: vec![],
        where_bounds: vec![],
        super_traits_count: 0,
        attributes: vec![],
        docstring: None,
        text: text(first, "\n}"),
        cfgs: vec![],
    }
}

item_rows! {
    TRAITS: TraitNode, as_trait;
    trait_example: at(ItemKind::Trait, "src/const_static.rs", CONSTS, "ExampleTrait") => ExpectedTraitNode {
        assoc_consts: vec!["TRAIT_REQ_CONST"],
        ..trait_row("ExampleTrait", Inherited, vec![], "trait ExampleTrait {")
    },
    trait_simple_in_impls: at(ItemKind::Trait, "src/impls.rs", IMPLS, "SimpleTrait")
        => trait_row("SimpleTrait", Public, vec!["trait_method"], "pub trait SimpleTrait {"),
    trait_private_in_impls: at(ItemKind::Trait, "src/impls.rs", IMPLS, "PrivateTrait")
        => trait_row("PrivateTrait", Inherited, vec!["private_trait_method"], "trait PrivateTrait {"),
    trait_generic_in_impls: at(ItemKind::Trait, "src/impls.rs", IMPLS, "GenericTrait") => ExpectedTraitNode {
        generic_params: vec![type_param("T", 0)],
        ..trait_row("GenericTrait", Public, vec!["generic_trait_method"], "pub trait GenericTrait<T> {")
    },
    trait_with_items_in_impls: at(ItemKind::Trait, "src/impls.rs", IMPLS, "AssocTrait") => ExpectedTraitNode {
        assoc_consts: vec!["ID"],
        assoc_types: vec!["Output"],
        ..trait_row("AssocTrait", Public, vec!["create_output"], "pub trait AssocTrait {")
    },
}

// --- Enums ---

item_rows! {
    ENUMS: EnumNode, as_enum;
    // `ConditionalGeneric` is behind a feature that is off.
    enum_with_all_generics: at(ItemKind::Enum, "src/enums.rs", &["crate", "enums"], "GenericEnum") => ExpectedEnumNode {
        name: "GenericEnum",
        visibility: Public,
        variants: vec![
            ExpectedVariantNode { docstring: Some("Doc comment on a generic variant."), ..variant("GenericVariant", vec![tuple_field(Inherited)]) },
            variant("LifetimeVariant", vec![tuple_field(Inherited)]),
            variant("ConstGenericVariant", vec![tuple_field(Inherited)]),
        ],
        generic_params: vec![lifetime_param("a"), type_param("T", 2), const_param("N")],
        where_bounds: vec![1],
        attributes: vec![attribute("derive", &["Debug", "Clone"])],
        docstring: Some("Enum with lifetime, type, and const generic parameters, and a where clause."),
        text: text("/// Enum with lifetime, type, and const generic parameters", "\n}"),
        cfgs: vec![],
    },
}

// --- Imports ---

const fn import(
    file: &'static str,
    path: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    at(ItemKind::Import, file, path, ident)
}

pub fn import_row(
    source_path: Vec<&'static str>,
    visibility: VisibilityKind,
    text: ItemText,
) -> ExpectedImportNode {
    ExpectedImportNode {
        attributes: vec![],
        docstring: None,
        text,
        visible_name: source_path[source_path.len() - 1],
        source_path,
        original_name: None,
        is_glob: false,
        is_self_import: false,
        kind: ImportKind::UseStatement(visibility),
        cfgs: vec![],
    }
}

item_rows! {
    USES: ImportNode, as_import;
    import_debug_in_impls: import("src/impls.rs", IMPLS, "std::fmt::Debug")
        => import_row(vec!["std", "fmt", "Debug"], Inherited, whole("Debug").after("use std::fmt::")),
    import_debug_in_traits: import("src/traits.rs", &["crate", "traits"], "std::fmt::Debug")
        => import_row(vec!["std", "fmt", "Debug"], Inherited, whole("Debug").after("use std::fmt::")),
    import_struct_from_super: import("src/impls.rs", &["crate", "impls", "inner"], "super::SimpleStruct")
        => import_row(vec!["super", "SimpleStruct"], Inherited, whole("SimpleStruct").after("use super::{")),
    import_trait_from_super: import("src/impls.rs", &["crate", "impls", "inner"], "super::SimpleTrait")
        => import_row(vec!["super", "SimpleTrait"], Inherited, whole("SimpleTrait").after("use super::{")),
    import_of_macro: import("src/macros.rs", &["crate", "macros"], "crate::documented_macro") => import_row(
        vec!["crate", "documented_macro"],
        Public,
        whole("documented_macro").after("pub use crate::"),
    ),
    import_token_stream: ParanoidArgs { fixture: "fixture_proc_macros", ..import("src/lib.rs", ROOT, "proc_macro::TokenStream") }
        => import_row(vec!["proc_macro", "TokenStream"], Inherited, whole("TokenStream").after("use proc_macro::")),
}

//! Functions outside of impls and traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{BodyOf, ExpectedAbi, HashOf, Src};
use syn_parser::parser::nodes::{
    ExpectedFnHeader, ExpectedFunctionNode, ExpectedParamData, FunctionNode,
};
use syn_parser::parser::type_nodes::ExpectedVariadic;
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::{
    CONST_FN, FOREIGN_C, PLAIN, attribute, const_param, lifetime_param, outlives, param,
    pattern_param, type_param, value_attribute, where_predicate,
};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static FUNCTIONS: LazyLock<Table<FunctionNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

/// A function of `fixture_types/src/lib.rs`. The rows of other files write out what differs.
const TYPES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_types",
    relative_file_path: "src/lib.rs",
    ident: "",
    expected_path: &["crate"],
    item_kind: ItemKind::Function,
    expected_cfg: None,
};
const TYPES_INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "duplicate_names"],
    ..TYPES
};
const RETURNS: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/func/return_types.rs",
    expected_path: &["crate", "func", "return_types"],
    ..TYPES
};
const RETURNS_INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
    ..RETURNS
};
const NODES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    ..TYPES
};
const CONSTS: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/const_static.rs",
    expected_path: &["crate", "const_static"],
    ..NODES
};
const IMPORTS: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/imports.rs",
    expected_path: &["crate", "imports"],
    ..NODES
};
const NEW_MODULE: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/new_test_module.rs",
    expected_path: &["crate", "new_test_module"],
    ..NODES
};
const RARE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    relative_file_path: "src/functions.rs",
    expected_path: &["crate", "functions"],
    ..TYPES
};

/// A function with a body, and with nothing else: no parameters of either kind, no return type, no attributes, no
/// doc comment and no conditions. A row writes out what differs.
fn plain(name: &'static str, visibility: VisibilityKind, span: Src) -> ExpectedFunctionNode {
    ExpectedFunctionNode {
        name,
        span,
        visibility,
        header: PLAIN,
        parameters: vec![],
        variadic: None,
        return_type_is_some: false,
        generic_params: vec![],
        where_predicates: vec![],
        attributes: vec![],
        docstring: None,
        body: Some(BodyOf::Source),
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<FunctionNode>> {
    vec![
        row(
            "crate::process_tuple",
            ParanoidArgs {
                ident: "process_tuple",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                return_type_is_some: true,
                ..plain(
                    "process_tuple",
                    Public,
                    Src::Whole("pub fn process_tuple(p: Point) -> i32 {\n    p.0 + p.1\n}"),
                )
            },
        ),
        row(
            "crate::process_slice",
            ParanoidArgs {
                ident: "process_slice",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("s")],
                return_type_is_some: true,
                ..plain(
                    "process_slice",
                    Public,
                    Src::Whole("pub fn process_slice(s: &[u8]) -> usize {\n    s.len()\n}"),
                )
            },
        ),
        row(
            "crate::process_array",
            ParanoidArgs {
                ident: "process_array",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("a")],
                return_type_is_some: true,
                ..plain(
                    "process_array",
                    Public,
                    Src::Whole("pub fn process_array(a: Buffer) -> u8 {\n    a[0]\n}"),
                )
            },
        ),
        row(
            "crate::process_ref",
            ParanoidArgs {
                ident: "process_ref",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("r")],
                return_type_is_some: true,
                ..plain(
                    "process_ref",
                    Public,
                    Src::Whole("pub fn process_ref(r: &String) -> usize {\n    r.len()\n}"),
                )
            },
        ),
        row(
            "crate::process_mut_ref",
            ParanoidArgs {
                ident: "process_mut_ref",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("r")],
                ..plain(
                    "process_mut_ref",
                    Public,
                    Src::Whole(
                        "pub fn process_mut_ref(r: &mut String) {\n    r.push_str(\" modified\");\n}",
                    ),
                )
            },
        ),
        row(
            "crate::process_const_ptr",
            ParanoidArgs {
                ident: "process_const_ptr",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                return_type_is_some: true,
                ..plain(
                    "process_const_ptr",
                    Inherited,
                    Src::Whole(
                        "fn process_const_ptr(p: *const i32) -> i32 {\n    unsafe { *p }\n}",
                    ),
                )
            },
        ),
        row(
            "crate::process_mut_ptr",
            ParanoidArgs {
                ident: "process_mut_ptr",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                ..plain(
                    "process_mut_ptr",
                    Inherited,
                    Src::Whole(
                        "fn process_mut_ptr(p: *mut i32) {\n    unsafe {\n        *p = 42;\n    }\n}",
                    ),
                )
            },
        ),
        row(
            "crate::apply_op",
            ParanoidArgs {
                ident: "apply_op",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("a"), param("b"), param("op")],
                return_type_is_some: true,
                ..plain(
                    "apply_op",
                    Public,
                    Src::Whole(
                        "pub fn apply_op(a: i32, b: i32, op: MathOperation) -> i32 {\n    op(a, b)\n}",
                    ),
                )
            },
        ),
        row(
            "crate::draw_object",
            ParanoidArgs {
                ident: "draw_object",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("obj")],
                ..plain(
                    "draw_object",
                    Public,
                    Src::Whole("pub fn draw_object(obj: &dyn Drawable) {\n    obj.draw();\n}"),
                )
            },
        ),
        row(
            "crate::process_impl_trait_arg",
            ParanoidArgs {
                ident: "process_impl_trait_arg",
                ..TYPES
            },
            ExpectedFunctionNode {
                parameters: vec![param("arg")],
                ..plain(
                    "process_impl_trait_arg",
                    Public,
                    Src::Whole(
                        "pub fn process_impl_trait_arg(arg: impl Debug) {\n    println!(\"{:?}\", arg);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::create_impl_trait_return",
            ParanoidArgs {
                ident: "create_impl_trait_return",
                ..TYPES
            },
            ExpectedFunctionNode {
                return_type_is_some: true,
                ..plain(
                    "create_impl_trait_return",
                    Public,
                    Src::Whole(
                        "pub fn create_impl_trait_return() -> impl Debug {\n    \"Return value implementing Debug\"\n}",
                    ),
                )
            },
        ),
        row(
            "crate::inferred_type_example",
            ParanoidArgs {
                ident: "inferred_type_example",
                ..TYPES
            },
            plain(
                "inferred_type_example",
                Public,
                Src::Whole(
                    "pub fn inferred_type_example() {\n    let x = 5; // Type of x is inferred as i32\n    let _y: _ = \"hello\".to_string(); // Explicit inference placeholder\n}",
                ),
            ),
        ),
        row(
            "crate::duplicate_names::process_tuple",
            ParanoidArgs {
                ident: "process_tuple",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                return_type_is_some: true,
                ..plain(
                    "process_tuple",
                    Public,
                    Src::Whole("pub fn process_tuple(p: Point) -> i32 {\n        p.0 + p.1\n    }"),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_slice",
            ParanoidArgs {
                ident: "process_slice",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("s")],
                return_type_is_some: true,
                ..plain(
                    "process_slice",
                    Public,
                    Src::Whole("pub fn process_slice(s: &[u8]) -> usize {\n        s.len()\n    }"),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_array",
            ParanoidArgs {
                ident: "process_array",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("a")],
                return_type_is_some: true,
                ..plain(
                    "process_array",
                    Public,
                    Src::Whole("pub fn process_array(a: Buffer) -> u8 {\n        a[0]\n    }"),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_ref",
            ParanoidArgs {
                ident: "process_ref",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("r")],
                return_type_is_some: true,
                ..plain(
                    "process_ref",
                    Public,
                    Src::Whole("pub fn process_ref(r: &String) -> usize {\n        r.len()\n    }"),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_mut_ref",
            ParanoidArgs {
                ident: "process_mut_ref",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("r")],
                ..plain(
                    "process_mut_ref",
                    Public,
                    Src::Whole(
                        "pub fn process_mut_ref(r: &mut String) {\n        r.push_str(\" modified\");\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_const_ptr",
            ParanoidArgs {
                ident: "process_const_ptr",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                return_type_is_some: true,
                ..plain(
                    "process_const_ptr",
                    Inherited,
                    Src::Whole(
                        "fn process_const_ptr(p: *const i32) -> i32 {\n        unsafe { *p }\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_mut_ptr",
            ParanoidArgs {
                ident: "process_mut_ptr",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("p")],
                ..plain(
                    "process_mut_ptr",
                    Inherited,
                    Src::Whole(
                        "fn process_mut_ptr(p: *mut i32) {\n        unsafe {\n            *p = 42;\n        }\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::apply_op",
            ParanoidArgs {
                ident: "apply_op",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("a"), param("b"), param("op")],
                return_type_is_some: true,
                ..plain(
                    "apply_op",
                    Public,
                    Src::Whole(
                        "pub fn apply_op(a: i32, b: i32, op: MathOperation) -> i32 {\n        op(a, b)\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::draw_object",
            ParanoidArgs {
                ident: "draw_object",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("obj")],
                ..plain(
                    "draw_object",
                    Public,
                    Src::Whole(
                        "pub fn draw_object(obj: &dyn Drawable) {\n        obj.draw();\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::process_impl_trait_arg",
            ParanoidArgs {
                ident: "process_impl_trait_arg",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("arg")],
                ..plain(
                    "process_impl_trait_arg",
                    Public,
                    Src::Whole(
                        "pub fn process_impl_trait_arg(arg: impl Debug) {\n        println!(\"{:?}\", arg);\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::create_impl_trait_return",
            ParanoidArgs {
                ident: "create_impl_trait_return",
                ..TYPES_INNER
            },
            ExpectedFunctionNode {
                return_type_is_some: true,
                ..plain(
                    "create_impl_trait_return",
                    Public,
                    Src::Whole(
                        "pub fn create_impl_trait_return() -> impl Debug {\n        \"Return value implementing Debug\"\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::duplicate_names::inferred_type_example",
            ParanoidArgs {
                ident: "inferred_type_example",
                ..TYPES_INNER
            },
            plain(
                "inferred_type_example",
                Public,
                Src::Whole(
                    "pub fn inferred_type_example() {\n        let x = 5; // Type of x is inferred as i32\n        let _y: _ = \"hello\".to_string(); // Explicit inference placeholder\n    }",
                ),
            ),
        ),
        row(
            "crate::func::return_types::consumes_point",
            ParanoidArgs {
                ident: "consumes_point",
                ..RETURNS
            },
            ExpectedFunctionNode {
                parameters: vec![param("point")],
                return_type_is_some: true,
                ..plain(
                    "consumes_point",
                    Crate,
                    Src::Whole(
                        "pub(crate) fn consumes_point(point: Point) -> bool {\n    point.0 != point.1\n}",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::generic_func",
            ParanoidArgs {
                ident: "generic_func",
                ..RETURNS
            },
            ExpectedFunctionNode {
                parameters: vec![param("first"), param("unused_param")],
                return_type_is_some: true,
                generic_params: vec![type_param("T", 2), type_param("S", 2)],
                ..plain(
                    "generic_func",
                    Crate,
                    Src::Whole(
                        "pub(crate) fn generic_func<T: Display + Clone, S: Send + Sync>(first: T, unused_param: S) -> T {\n    println!(\"T is: {}\", first);\n    first\n}",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::math_operation_consumer",
            ParanoidArgs {
                ident: "math_operation_consumer",
                ..RETURNS
            },
            ExpectedFunctionNode {
                parameters: vec![param("func_param"), param("x"), param("y")],
                return_type_is_some: true,
                ..plain(
                    "math_operation_consumer",
                    Inherited,
                    Src::Whole(
                        "fn math_operation_consumer(func_param: MathOperation, x: i32, y: i32) -> i32 {\n    func_param(x, y)\n}",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::math_operation_producer",
            ParanoidArgs {
                ident: "math_operation_producer",
                ..RETURNS
            },
            ExpectedFunctionNode {
                return_type_is_some: true,
                ..plain(
                    "math_operation_producer",
                    Inherited,
                    Src::Whole(
                        "fn math_operation_producer() -> MathOperation {\n    (|x, y| x + y) as _\n}",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::restricted_duplicate::consumes_point",
            ParanoidArgs {
                ident: "consumes_point",
                ..RETURNS_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("point")],
                return_type_is_some: true,
                ..plain(
                    "consumes_point",
                    Crate,
                    Src::Whole(
                        "pub(crate) fn consumes_point(point: Point) -> bool {\n        point.0 != point.1\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::restricted_duplicate::generic_func",
            ParanoidArgs {
                ident: "generic_func",
                ..RETURNS_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("first"), param("unused_param")],
                return_type_is_some: true,
                generic_params: vec![type_param("T", 2), type_param("S", 2)],
                ..plain(
                    "generic_func",
                    Crate,
                    Src::Whole(
                        "pub(crate) fn generic_func<T: Display + Clone, S: Send + Sync>(first: T, unused_param: S) -> T {\n        println!(\"T is: {}\", first);\n        first\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::restricted_duplicate::math_operation_consumer",
            ParanoidArgs {
                ident: "math_operation_consumer",
                ..RETURNS_INNER
            },
            ExpectedFunctionNode {
                parameters: vec![param("func_param"), param("x"), param("y")],
                return_type_is_some: true,
                ..plain(
                    "math_operation_consumer",
                    Inherited,
                    Src::Whole(
                        "fn math_operation_consumer(func_param: MathOperation, x: i32, y: i32) -> i32 {\n        func_param(x, y)\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::func::return_types::restricted_duplicate::math_operation_producer",
            ParanoidArgs {
                ident: "math_operation_producer",
                ..RETURNS_INNER
            },
            ExpectedFunctionNode {
                return_type_is_some: true,
                ..plain(
                    "math_operation_producer",
                    Inherited,
                    Src::Whole(
                        "fn math_operation_producer() -> MathOperation {\n        (|x, y| x + y) as _\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::const_static::five",
            ParanoidArgs {
                ident: "five",
                ..CONSTS
            },
            ExpectedFunctionNode {
                header: CONST_FN,
                return_type_is_some: true,
                ..plain(
                    "five",
                    Inherited,
                    Src::Whole("const fn five() -> i32 {\n    5\n}"),
                )
            },
        ),
        row(
            "crate::const_static::use_all_const_static",
            ParanoidArgs {
                ident: "use_all_const_static",
                ..CONSTS
            },
            ExpectedFunctionNode {
                attributes: vec![attribute(
                    "allow",
                    &["unused_variables", "clippy :: let_unit_value"],
                )],
                ..plain(
                    "use_all_const_static",
                    Public,
                    Src::Ends {
                        first: "#[allow(unused_variables, clippy::let_unit_value)]\npub fn use_all_const_static() {",
                        last: "}",
                        lines: 42,
                    },
                )
            },
        ),
        row(
            "crate::enums::ensure_features",
            ParanoidArgs {
                ident: "ensure_features",
                relative_file_path: "src/enums.rs",
                expected_path: &["crate", "enums"],
                expected_cfg: Some(&["test"]),
                ..CONSTS
            },
            ExpectedFunctionNode {
                cfgs: vec!["test"],
                ..plain(
                    "ensure_features",
                    Inherited,
                    Src::Ends {
                        first: "#[cfg(test)]\nfn ensure_features() {",
                        last: "}",
                        lines: 11,
                    },
                )
            },
        ),
        row(
            "crate::imports::sub_imports::tuple_struct_from_grandparent_import",
            ParanoidArgs {
                ident: "tuple_struct_from_grandparent_import",
                expected_path: &["crate", "imports", "sub_imports"],
                ..IMPORTS
            },
            ExpectedFunctionNode {
                parameters: vec![param("_value")],
                ..plain(
                    "tuple_struct_from_grandparent_import",
                    Public,
                    Src::Whole(
                        "pub fn tuple_struct_from_grandparent_import(_value: TupleStruct) {}",
                    ),
                )
            },
        ),
        row(
            "crate::imports::renamed_local_struct_import_param",
            ParanoidArgs {
                ident: "renamed_local_struct_import_param",
                ..IMPORTS
            },
            ExpectedFunctionNode {
                parameters: vec![param("_value")],
                ..plain(
                    "renamed_local_struct_import_param",
                    Public,
                    Src::Whole(
                        "pub fn renamed_local_struct_import_param(_value: MySimpleStruct) {}",
                    ),
                )
            },
        ),
        row(
            "crate::imports::glob_imported_documented_trait_bound",
            ParanoidArgs {
                ident: "glob_imported_documented_trait_bound",
                ..IMPORTS
            },
            ExpectedFunctionNode {
                parameters: vec![param("_value")],
                generic_params: vec![type_param("T", 1)],
                ..plain(
                    "glob_imported_documented_trait_bound",
                    Public,
                    Src::Whole(
                        "pub fn glob_imported_documented_trait_bound<T: DocumentedTrait>(_value: &T) {}",
                    ),
                )
            },
        ),
        row(
            "crate::imports::multi_hop_reexport_trait_bound",
            ParanoidArgs {
                ident: "multi_hop_reexport_trait_bound",
                ..IMPORTS
            },
            ExpectedFunctionNode {
                parameters: vec![param("_value")],
                generic_params: vec![type_param("T", 1)],
                ..plain(
                    "multi_hop_reexport_trait_bound",
                    Public,
                    Src::Whole(
                        "pub fn multi_hop_reexport_trait_bound<T: trait_chain::ChainPublicTraitAlias>(_value: &T) {}",
                    ),
                )
            },
        ),
        row(
            "crate::imports::crate_boundary_type_alias_param",
            ParanoidArgs {
                ident: "crate_boundary_type_alias_param",
                ..IMPORTS
            },
            ExpectedFunctionNode {
                parameters: vec![param("_value")],
                ..plain(
                    "crate_boundary_type_alias_param",
                    Public,
                    Src::Whole("pub fn crate_boundary_type_alias_param(_value: SimpleId) {}"),
                )
            },
        ),
        row(
            "crate::imports::use_imported_items",
            ParanoidArgs {
                ident: "use_imported_items",
                ..IMPORTS
            },
            plain(
                "use_imported_items",
                Public,
                Src::Ends {
                    first: "pub fn use_imported_items() {",
                    last: "}",
                    lines: 80,
                },
            ),
        ),
        row(
            "crate::new_test_module::demonstrate_new_module",
            ParanoidArgs {
                ident: "demonstrate_new_module",
                ..NEW_MODULE
            },
            ExpectedFunctionNode {
                return_type_is_some: true,
                docstring: Some("Test helper function to demonstrate usage"),
                ..plain(
                    "demonstrate_new_module",
                    Public,
                    Src::Ends {
                        first: "/// Test helper function to demonstrate usage\npub fn demonstrate_new_module() -> (NewTestStruct, NewTestEnum) {",
                        last: "}",
                        lines: 16,
                    },
                )
            },
        ),
        // The condition is that of the module.
        row(
            "crate::new_test_module::tests::test_struct_creation",
            ParanoidArgs {
                ident: "test_struct_creation",
                expected_path: &["crate", "new_test_module", "tests"],
                expected_cfg: Some(&["test"]),
                ..NEW_MODULE
            },
            ExpectedFunctionNode {
                attributes: vec![attribute("test", &[])],
                ..plain(
                    "test_struct_creation",
                    Inherited,
                    Src::Ends {
                        first: "#[test]\n    fn test_struct_creation() {",
                        last: "}",
                        lines: 7,
                    },
                )
            },
        ),
        row(
            "crate::new_test_module::tests::test_enum_description",
            ParanoidArgs {
                ident: "test_enum_description",
                expected_path: &["crate", "new_test_module", "tests"],
                expected_cfg: Some(&["test"]),
                ..NEW_MODULE
            },
            ExpectedFunctionNode {
                attributes: vec![attribute("test", &[])],
                ..plain(
                    "test_enum_description",
                    Inherited,
                    Src::Ends {
                        first: "#[test]\n    fn test_enum_description() {",
                        last: "}",
                        lines: 8,
                    },
                )
            },
        ),
        row(
            "crate::new_test_module::tests::test_trait_implementation",
            ParanoidArgs {
                ident: "test_trait_implementation",
                expected_path: &["crate", "new_test_module", "tests"],
                expected_cfg: Some(&["test"]),
                ..NEW_MODULE
            },
            ExpectedFunctionNode {
                attributes: vec![attribute("test", &[])],
                ..plain(
                    "test_trait_implementation",
                    Inherited,
                    Src::Ends {
                        first: "#[test]\n    fn test_trait_implementation() {",
                        last: "}",
                        lines: 6,
                    },
                )
            },
        ),
        row(
            "fixture_rare_items::generic",
            ParanoidArgs {
                ident: "generic",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedFunctionNode {
                parameters: vec![param("list"), param("text")],
                return_type_is_some: true,
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    lifetime_param("b", vec!["a"]),
                    // `Clone + 'a`.
                    type_param("T", 2),
                    const_param("N"),
                ],
                // `T: Debug + Display`, `Option<T>: Clone` and `'b: 'a`.
                where_predicates: vec![
                    where_predicate(2),
                    where_predicate(1),
                    outlives("b", vec!["a"]),
                ],
                attributes: vec![
                    attribute("inline", &[]),
                    value_attribute("must_use", "it is a count"),
                ],
                docstring: Some(
                    "Every kind of generic parameter, attributes and a condition.\n\nA second paragraph.",
                ),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "generic",
                    Restricted(vec!["crate".to_string(), "functions".to_string()]),
                    Src::Ends {
                        first: "/// Every kind of generic parameter, attributes and a condition.",
                        last: "}",
                        lines: 17,
                    },
                )
            },
        ),
        row(
            "fixture_rare_items::patterns",
            ParanoidArgs {
                ident: "patterns",
                ..RARE
            },
            ExpectedFunctionNode {
                // The parameter that is off is no part of the node.
                parameters: vec![
                    ExpectedParamData {
                        is_mutable: true,
                        ..param("count")
                    },
                    pattern_param(),
                    pattern_param(),
                    param("whole"),
                    param("last"),
                ],
                docstring: Some("Patterns, and a parameter that a condition switches off."),
                ..plain(
                    "patterns",
                    Inherited,
                    Src::Ends {
                        first: "/// Patterns, and a parameter that a condition switches off.",
                        last: "}",
                        lines: 10,
                    },
                )
            },
        ),
        row(
            "fixture_rare_items::qualified",
            ParanoidArgs {
                ident: "qualified",
                ..RARE
            },
            ExpectedFunctionNode {
                header: ExpectedFnHeader {
                    is_const: true,
                    is_async: false,
                    is_unsafe: true,
                    abi: ExpectedAbi::Named("C"),
                },
                parameters: vec![param("value")],
                return_type_is_some: true,
                ..plain(
                    "qualified",
                    Inherited,
                    Src::Whole(
                        "const unsafe extern \"C\" fn qualified(value: u8) -> u8 {\n    value\n}",
                    ),
                )
            },
        ),
        row(
            "fixture_rare_items::later",
            ParanoidArgs {
                ident: "later",
                ..RARE
            },
            ExpectedFunctionNode {
                header: ExpectedFnHeader {
                    is_async: true,
                    ..PLAIN
                },
                ..plain("later", Inherited, Src::Whole("async fn later() {}"))
            },
        ),
        // In an `extern` block. Its conditions come before those of the function.
        row(
            "fixture_rare_items::length",
            ParanoidArgs {
                ident: "length",
                expected_cfg: Some(&["not (feature = \"absent\")", "not (feature = \"missing\")"]),
                ..RARE
            },
            ExpectedFunctionNode {
                header: FOREIGN_C,
                parameters: vec![param("text")],
                return_type_is_some: true,
                attributes: vec![value_attribute("link_name", "length_of_text")],
                docstring: Some("A condition of its own, besides that of the block."),
                body: None,
                cfgs: vec!["not (feature = \"absent\")", "not (feature = \"missing\")"],
                ..plain(
                    "length",
                    Public,
                    Src::Ends {
                        first: "/// A condition of its own, besides that of the block.",
                        last: "pub fn length(text: *const u8) -> usize;",
                        lines: 4,
                    },
                )
            },
        ),
        row(
            "fixture_rare_items::printf",
            ParanoidArgs {
                ident: "printf",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedFunctionNode {
                header: FOREIGN_C,
                parameters: vec![param("format")],
                variadic: Some(ExpectedVariadic { name: None }),
                return_type_is_some: true,
                body: None,
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "printf",
                    Inherited,
                    Src::Whole("fn printf(format: *const u8, ...) -> i32;"),
                )
            },
        ),
        row(
            "fixture_rare_items::abs",
            ParanoidArgs {
                ident: "abs",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedFunctionNode {
                header: ExpectedFnHeader {
                    is_unsafe: false,
                    ..FOREIGN_C
                },
                parameters: vec![param("value")],
                return_type_is_some: true,
                body: None,
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "abs",
                    Inherited,
                    Src::Whole("safe fn abs(value: i32) -> i32;"),
                )
            },
        ),
        row(
            "fixture_rare_items::default_abi",
            ParanoidArgs {
                relative_file_path: "src/qualifiers.rs",
                ident: "default_abi",
                expected_path: &["crate", "qualifiers"],
                ..RARE
            },
            ExpectedFunctionNode {
                header: ExpectedFnHeader {
                    abi: ExpectedAbi::ExternDefault,
                    ..PLAIN
                },
                ..plain(
                    "default_abi",
                    Inherited,
                    Src::Whole("extern fn default_abi() {}"),
                )
            },
        ),
        row(
            "fixture_rare_items::named_rest",
            ParanoidArgs {
                relative_file_path: "src/qualifiers.rs",
                ident: "named_rest",
                expected_path: &["crate", "qualifiers"],
                expected_cfg: Some(&["test"]),
                ..RARE
            },
            ExpectedFunctionNode {
                header: FOREIGN_C,
                parameters: vec![param("first")],
                variadic: Some(ExpectedVariadic { name: Some("rest") }),
                cfgs: vec!["test"],
                ..plain(
                    "named_rest",
                    Inherited,
                    Src::Ends {
                        first: "#[cfg(test)]",
                        last: "unsafe extern \"C\" fn named_rest(first: u8, rest: ...) {}",
                        lines: 2,
                    },
                )
            },
        ),
    ]
}

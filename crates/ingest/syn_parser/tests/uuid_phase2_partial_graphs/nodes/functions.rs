//! Tests for `FunctionNode`. The rows are in `crates/test-tables/src/tables/functions.rs`.
//!
//! They cover every function outside of impls and traits in `fixture_types` and `fixture_nodes`, and the rare forms in
//! `fixture_rare_items/src/functions.rs`: every kind of generic parameter with bounds and `where`, patterns as
//! parameters, a parameter that a condition switches off, and functions of an `extern` block.
//!
//! Every value of the function, its parameters and its generic parameters is compared, except types, which
//! `type_relations_v2.rs` checks. `a_change_of_any_value_of_a_function_is_reported` in `changes.rs` proves it.
//!
//! Not in the node, and so not in the table: `const`, `async`, `unsafe` and `extern` before `fn`, the `...` of a
//! function with any number of arguments, attributes of parameters, the default of a const parameter, and bounds with
//! only lifetimes (`T: 'a`).

#![cfg(test)]

use ploke_core::IdTrait;
use ploke_test_tables::tables::FUNCTIONS;
use ploke_test_tables::{FixtureFile, paranoid_test_fields_and_values, parsed_fixture, table::Row};
use std::collections::HashMap;
use syn_parser::TestIds;
use syn_parser::error::SynParserError; // Import ItemKind and TypeKind from ploke_core
use syn_parser::parser::expect::mismatches;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::FunctionNode;
use syn_parser::parser::nodes::GraphNode;
use syn_parser::parser::nodes::ModuleNodeId;
use syn_parser::parser::nodes::PrimaryNodeIdTrait;
use syn_parser::parser::nodes::ToUuidString;
use syn_parser::parser::types::GenericParamKind;
use syn_parser::utils::LogStyle; // Import VisibilityKind from its correct location

pub const LOG_TEST_FUNCTION: &str = "log_test_function";

// -- new test for functions
// basic sanity check that the macro logic is working correctly.
// DO NOT REMOVE
#[test]
fn test_function_node_standard() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // NOTE: Our current macro doesn't do a very good job of distinguishing between two identical
    // Original was Result<()> which is FixtureError
    // Collect successful graphs
    let successful_graphs = parsed_fixture("fixture_types");

    // Use ParanoidArgs to find the node
    let data_key = "crate::duplicate_names::process_tuple";
    let Row {
        args,
        want: exp_func,
        ..
    } = FUNCTIONS.row(data_key);

    let file = FixtureFile::open(args.fixture, args.relative_file_path);
    // Generate the expected PrimaryNodeId using the method on ParanoidArgs
    let test_info = args.generate_pid(successful_graphs).inspect_err(|e| {
        log::warn!(target: LOG_TEST_FUNCTION, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
        let target_graph = successful_graphs
            .iter()
            .find(|pg| pg.file_path.ends_with(args.relative_file_path))
            .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

        let _found = file.with_values::<FunctionNode>(exp_func).len();
        let _ = args.check_graph(target_graph);
    })?;

    // Find the node using the generated ID within the correct graph
    let node = test_info
        .target_data() // This is &ParsedCodeGraph
        .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
        .inspect_err(|e| {
            let target_graph = test_info.target_data();
            let _ = args.check_graph(target_graph);
            let count = file.with_values::<FunctionNode>(exp_func).len();
            log::warn!(target: LOG_TEST_FUNCTION, "Node lookup by PID '{}' failed for '{}', found {} nodes with matching values (Error: {:?}). Running direct value checks:", test_info.test_pid(), args.ident, count, e);
        })?;

    assert_eq!(
        node.name(), // Use the GraphNode trait method
        args.ident,
        "Mismatch for name field. Expected: '{}', Actual: '{}'",
        args.ident,
        node.name()
    );

    let node = node.as_function().unwrap();
    assert_eq!(mismatches(exp_func, node, &file.source), []);
    let expected_func_node = &FUNCTIONS.row("crate::duplicate_names::process_tuple").want;

    let mut value_matches_iter: HashMap<_, _> = file
        .with_values::<FunctionNode>(expected_func_node)
        .into_iter()
        .map(|n| (n.id, n))
        .collect();
    let macro_found_node = value_matches_iter.remove(&node.id).unwrap();
    assert!(macro_found_node.id.to_pid() == node.id.to_pid());
    for (dup_id, dup_node) in value_matches_iter {
        assert!(
            node.id.to_pid() != dup_id.to_pid(),
            "{}, Expected ({}), Actual ({})\nData dump:\n {:#?}",
            "Duplicate FunctionNodeId found.",
            node.id.to_pid(),
            dup_id.to_pid(),
            dup_node
        );
        log::warn!(target: LOG_TEST_FUNCTION,
            "{}: {}\n{}\n\t{}\n\t{} {}\n\t{}",
            "Duplicate values on different path: ",
            "",
            "Two targets were found with matching values.",
            "This indicates that there were duplicate functions at different path locations.",
            "That is fine, so long as you expected to find a duplicate function with the same",
            "name, vis, attrs, docstring, trackinghash, and cfgs in two different files.",
            "If you are seeing this check it means their Ids were correctly not duplicates."
        );
    }
    // assert!(expected_const_node.check_all_fields(node));
    Ok(())
}

#[test]
fn test_function_node_all() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // NOTE: Our current macro doesn't do a very good job of distinguishing between two identical
    // Original was Result<()> which is FixtureError
    // Use ParanoidArgs to find the node
    for Row {
        args,
        want: exp_func,
        ..
    } in &FUNCTIONS.rows
    {
        let successful_graphs = parsed_fixture(args.fixture);
        let file = FixtureFile::open(args.fixture, args.relative_file_path);
        // Generate the expected PrimaryNodeId using the method on ParanoidArgs
        let test_info = args.generate_pid(successful_graphs).inspect_err(|e| {
                log::warn!(target: LOG_TEST_FUNCTION, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
                let target_graph = successful_graphs
                    .iter()
                    .find(|pg| pg.file_path.ends_with(args.relative_file_path))
                    .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

                let _found = file.with_values::<FunctionNode>(exp_func).len();
                let _ = args.check_graph(target_graph);
            })?;

        // Find the node using the generated ID within the correct graph
        let node = test_info
                .target_data() // This is &ParsedCodeGraph
                .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
                .inspect_err(|e| {
                    let target_graph = test_info.target_data();
                    let _ = args.check_graph(target_graph);
                    let count = file.with_values::<FunctionNode>(exp_func).len();
                    log::warn!(target: LOG_TEST_FUNCTION, "Node lookup by PID '{}' failed for '{}', found {} nodes with matching values (Error: {:?}). Running direct value checks:", test_info.test_pid(), args.ident, count, e);
            })?;

        assert_eq!(
            node.name(), // Use the GraphNode trait method
            args.ident,
            "Mismatch for name field. Expected: '{}', Actual: '{}'",
            args.ident,
            node.name()
        );

        let node = node.as_function().unwrap_or_else(|| {
            node.log_node_error();
            panic!()
        });
        assert_eq!(mismatches(exp_func, node, &file.source), []);
        let expected_func_node = exp_func;

        let mut value_matches_iter: HashMap<_, _> = file
            .with_values::<FunctionNode>(expected_func_node)
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let macro_found_node = value_matches_iter.remove(&node.id).unwrap_or_else(|| {
            node.log_node_error();
            log::error!(target: LOG_TEST_FUNCTION,
                "{}: {} Node info dump: {:#?}",
                "Error".log_error(),
                "Value-matched FunctionNode not found in iter.",
                node
            );
            panic!()
        });
        assert!(macro_found_node.id.to_pid() == node.id.to_pid());
        for (dup_id, dup_node) in value_matches_iter {
            assert!(
                node.id.to_pid() != dup_id.to_pid(),
                "{}, Expected ({}), Actual ({})\nData dump:\n {:#?}",
                "Duplicate FunctionNodeId found.",
                node.id.to_pid(),
                dup_id.to_pid(),
                dup_node
            );
            log::warn!(target: LOG_TEST_FUNCTION,
                "{}: {}\n{}\n\t{}\n\t{} {}\n\t{}",
                "Duplicate values on different path: ",
                "",
                "Two targets were found with matching values.",
                "This indicates that there were duplicate functions at different path locations.",
                "That is fine, so long as you expected to find a duplicate function with the same",
                "name, vis, attrs, docstring, trackinghash, and cfgs in two different files.",
                "If you are seeing this check it means their Ids were correctly not duplicates."
            );
        }
        let module_id = test_info
            .target_data()
            .find_containing_mod_id(node.id.to_pid())
            .unwrap();
        println!("{}", print_cozo_batch_insert(&[node.to_owned()], module_id));
    }
    // assert!(expected_const_node.check_all_fields(node));
    Ok(())
}

use std::fmt::Write;

#[allow(dead_code)]
pub fn print_for_cozo(node: &FunctionNode) -> String {
    let mut output = String::new();

    // Generate function insertion
    writeln!(output, ":put function {{").unwrap();
    writeln!(output, "  id: '{:?}',", node.id.base_tid().uuid()).unwrap();
    writeln!(output, "  name: '{}',", escape_str(&node.name)).unwrap();
    writeln!(output, "  span: [{}, {}],", node.span.0, node.span.1).unwrap();
    writeln!(output, "  visibility: '{}',", node.visibility).unwrap();
    if let Some(rt) = &node.return_type {
        writeln!(output, "  return_type: '{}',", rt).unwrap();
    }
    if !node.attributes.is_empty() {
        writeln!(
            output,
            "  attributes: [{}],",
            node.attributes
                .iter()
                .map(|a| format!("'{}'", escape_str(format!("{:?}", a).as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    if let Some(doc) = &node.docstring {
        writeln!(output, "  docstring: '{}',", escape_str(doc)).unwrap();
    }
    if let Some(body) = &node.body {
        writeln!(output, "  body: '{}',", escape_str(body)).unwrap();
    }
    if let Some(hash) = &node.tracking_hash {
        writeln!(output, "  tracking_hash: '{:?}',", hash.0).unwrap();
    }
    if !node.cfgs.is_empty() {
        writeln!(
            output,
            "  cfgs: [{}]",
            node.cfgs
                .iter()
                .map(|c| format!("'{}'", escape_str(c)))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .unwrap();
    }
    writeln!(output, "}}\n").unwrap();

    // Generate parameters
    for (i, param) in node.parameters.iter().enumerate() {
        writeln!(output, ":put function_param {{").unwrap();
        writeln!(output, "  id: '{:?}',", &param.type_id.uuid()).unwrap();
        writeln!(output, "  function_id: '{}',", node.id).unwrap();
        if let Some(name) = &param.name {
            writeln!(output, "  name: '{}',", escape_str(name)).unwrap();
        }
        writeln!(output, "  type_id: '{:?}',", param.type_id).unwrap();
        writeln!(output, "  position: {},", i).unwrap();
        writeln!(output, "  is_mutable: {}", param.is_mutable).unwrap();
        writeln!(output, "  is_self: {}", param.is_self).unwrap();
        writeln!(output, "}}\n").unwrap();
    }

    // Generate generic parameters
    for (i, gp) in node.generic_params.iter().enumerate() {
        if let GenericParamKind::Type { name, bounds, .. } = &gp.kind {
            writeln!(output, ":put generic_param {{").unwrap();
            writeln!(output, "  id: '{:?}',", gp.id.base_tid().uuid()).unwrap();
            writeln!(output, "  function_id: '{}',", node.id.base_tid().uuid()).unwrap();
            writeln!(output, "  name: '{}',", name).unwrap();
            writeln!(output, "  position: {},", i).unwrap();
            if !bounds.is_empty() {
                writeln!(
                    output,
                    "  bounds: [{}]",
                    bounds
                        .iter()
                        .filter_map(|bound| bound.trait_id())
                        .map(|b| format!("'{}'", b))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .unwrap();
            }
            writeln!(output, "}}\n").unwrap();
        }
    }

    output
}

pub fn print_cozo_batch_insert(functions: &[FunctionNode], module_id: ModuleNodeId) -> String {
    let mut output = String::new();

    // Start the relation
    output.push_str(
        "?[id, name, module_id, visibility, return_type, generic_params,
attributes, docstring, span, body, tracking_hash, cfgs] <- [\n",
    );

    // Add each function
    for (i, func) in functions.iter().enumerate() {
        if i > 0 {
            output.push_str(",\n");
        }

        let generic_params = serde_json::to_string(&func.generic_params).unwrap();
        let attributes = func
            .attributes
            .iter()
            .map(|a| format!("'{}'", escape_str(format!("{:?}", a).as_str())))
            .collect::<Vec<_>>()
            .join(", ");

        write!(
            output,
            "  [\n    '{}',\n    '{}',\n    '{}',\n    '{}',\n    {},",
            func.id.to_uuid_string(),
            escape_str(&func.name),
            module_id.to_uuid_string(), // Assuming this exists
            func.visibility,
            func.return_type
                .as_ref()
                .map_or("null".into(), |rt| format!("'{}'", rt.uuid()))
        )
        .unwrap();

        write!(
            output,
            "\n    '{}',\n    [{}],\n    {},",
            generic_params,
            attributes,
            func.docstring
                .as_ref()
                .map_or("null".into(), |d| format!("'{}'", escape_str(d)))
        )
        .unwrap();

        write!(
            output,
            "\n    [{}, {}],\n    {},\n    {},\n    []\n  ]",
            func.span.0,
            func.span.1,
            func.body
                .as_ref()
                .map_or("null".into(), |b| format!("'{}'", escape_str(b))),
            func.tracking_hash
                .as_ref()
                .map_or("null".into(), |h| format!("'{}'", h.0))
        )
        .unwrap();
    }

    // Close and add put command
    output.push_str("\n];\n");
    output.push_str(
        ":put function {id, name, module_id, visibility, return_type,
generic_params, attributes, docstring, span, body, tracking_hash, cfgs}\n",
    );

    output
}

fn escape_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

paranoid_test_fields_and_values!(func_node_process_tuple, "crate::process_tuple", FUNCTIONS);
paranoid_test_fields_and_values!(func_node_process_slice, "crate::process_slice", FUNCTIONS);
paranoid_test_fields_and_values!(func_node_process_array, "crate::process_array", FUNCTIONS);
paranoid_test_fields_and_values!(func_node_process_ref, "crate::process_ref", FUNCTIONS);
paranoid_test_fields_and_values!(
    func_node_process_mut_ref,
    "crate::process_mut_ref",
    FUNCTIONS
);
paranoid_test_fields_and_values!(func_node_apply_op, "crate::apply_op", FUNCTIONS);
paranoid_test_fields_and_values!(
    func_node_process_const_ptr,
    "crate::process_const_ptr",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_process_mut_ptr,
    "crate::process_mut_ptr",
    FUNCTIONS
);
paranoid_test_fields_and_values!(func_node_draw_object, "crate::draw_object", FUNCTIONS);
paranoid_test_fields_and_values!(
    func_node_process_impl_trait_arg,
    "crate::process_impl_trait_arg",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_create_impl_trait_return,
    "crate::create_impl_trait_return",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_inferred_type_example,
    "crate::inferred_type_example",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_consumes_point,
    "crate::func::return_types::consumes_point",
    FUNCTIONS
); // Renamed key to be unique
paranoid_test_fields_and_values!(
    func_node_generic_func,
    "crate::func::return_types::generic_func",
    FUNCTIONS
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_math_operation_consumer,
    "crate::func::return_types::math_operation_consumer",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_math_operation_producer,
    "crate::func::return_types::math_operation_producer",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_consumes_point_dup,
    "crate::func::return_types::restricted_duplicate::consumes_point",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_generic_func_dup,
    "crate::func::return_types::restricted_duplicate::generic_func",
    FUNCTIONS
);
paranoid_test_fields_and_values!(
    func_node_process_tuple_dup,
    "crate::duplicate_names::process_tuple",
    FUNCTIONS
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_process_slice_dup,
    "crate::duplicate_names::process_slice",
    FUNCTIONS
); // Renamed key
paranoid_test_fields_and_values!(
    func_node_process_array_dup,
    "crate::duplicate_names::process_array",
    FUNCTIONS
); // Renamed key
// --- Test Cases ---

#[test]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_function_node_consumes_point_in_restricted_duplicate() {
    let fixture_name = "fixture_types";
    let results: Vec<_> = run_phase1_phase2(fixture_name)
        .into_iter()
        .map(|res| res.expect("Parsing failed"))
        .collect();

    let func_name = "consumes_point";
    let module_path = vec![
        "crate".to_string(),
        "func".to_string(),
        "return_types".to_string(),
    ];
    let relative_file_path = "src/func/return_types.rs";
    // Module path *within return_types.rs* for the nested module

    let func_node = find_function_node_paranoid(
        &results,
        fixture_name,
        relative_file_path,
        &module_path,
        func_name,
    );

    // Assertions (should be identical to consumes_point_in_func_mod)
    let graph = &results
        .iter()
        .find(|data| data.file_path.ends_with(relative_file_path))
        .unwrap()
        .graph;
    assert!(matches!(func_node.id(), NodeId::Synthetic(_)));
    assert!(
        func_node.tracking_hash.is_some(),
        "Tracking hash should be present"
    );
    assert_eq!(func_node.name(), func_name);
    // pub(crate) is parsed as Restricted(["crate"]) currently
    assert_eq!(
        func_node.visibility(),
        VisibilityKind::Restricted(vec!["crate".to_string()])
    );

    // Parameters (point: Point)
    assert_eq!(func_node.parameters.len(), 1);
    let param = &func_node.parameters[0];
    assert_eq!(param.name.as_deref(), Some("point"));
    let param_type_node = find_type_node(graph, param.type_id);
    // Should resolve to the top-level Point alias (defined outside this module)
    assert!(matches!(&param_type_node.kind, TypeKind::Named { path, .. } if path == &["Point"]));

    // Return Type (bool)
    assert!(func_node.return_type.is_some());
    let return_type_id = func_node.return_type.unwrap();
    let return_type_node = find_type_node(graph, return_type_id);
    assert!(matches!(&return_type_node.kind, TypeKind::Named { path, .. } if path == &["bool"]));
}

#[test]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_function_node_generic_func_in_restricted_duplicate() {
    let fixture_name = "fixture_types";
    let results: Vec<_> = run_phase1_phase2(fixture_name)
        .into_iter()
        .map(|res| res.expect("Parsing failed"))
        .collect();

    let func_name = "generic_func";
    let relative_file_path = "src/func/return_types.rs";

    let module_path = vec![
        "crate".to_string(),
        "func".to_string(),
        "return_types".to_string(),
        "restricted_duplicate".to_string(),
    ];

    let func_node = find_function_node_paranoid(
        &results,
        fixture_name,
        relative_file_path,
        &module_path,
        func_name,
    );

    // Assertions (should be identical to generic_func_in_func_mod)
    let graph = &results
        .iter()
        .find(|data| data.file_path.ends_with(relative_file_path))
        .unwrap()
        .graph;
    assert!(matches!(func_node.id(), NodeId::Synthetic(_)));
    assert!(
        func_node.tracking_hash.is_some(),
        "Tracking hash should be present"
    );
    assert_eq!(func_node.name(), func_name);
    assert_eq!(
        func_node.visibility(),
        VisibilityKind::Restricted(vec!["crate".to_string()]) // pub(crate)
    );
    assert!(func_node.attributes.is_empty());
    assert!(func_node.docstring.is_none());

    // Generics <T: Display + Clone, S: Send + Sync>
    assert_eq!(func_node.generic_params.len(), 2);
    // TODO: Add detailed checks for GenericParamNode kinds and bounds once implemented/needed

    // Parameters (first: T, unused_param: S)
    assert_eq!(func_node.parameters.len(), 2);
    let param_t = &func_node.parameters[0];
    let param_s = &func_node.parameters[1];

    assert_eq!(param_t.name.as_deref(), Some("first"));
    assert_eq!(param_s.name.as_deref(), Some("unused_param"));

    let type_t = find_type_node(graph, param_t.type_id);
    let type_s = find_type_node(graph, param_s.type_id);

    // Check parameter types refer to the generic names
    assert!(matches!(&type_t.kind, TypeKind::Named { path, .. } if path == &["T"]));
    assert!(matches!(&type_s.kind, TypeKind::Named { path, .. } if path == &["S"]));

    // Return Type (T)
    assert!(func_node.return_type.is_some());
    let return_type_id = func_node.return_type.unwrap();
    // Should be the same TypeId as the 'T' parameter
    assert_eq!(return_type_id, param_t.type_id);
    let return_type_node = find_type_node(graph, return_type_id);
    assert!(matches!(&return_type_node.kind, TypeKind::Named { path, .. } if path == &["T"]));
}

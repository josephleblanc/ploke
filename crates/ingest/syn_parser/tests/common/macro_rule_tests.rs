//! Contains macro_rules for reducing boilerplate in tests.

/// Macro to generate a test function that performs a "paranoid" check on a node's name.
///
/// It handles:
/// 1. Running Phase 1 & 2 to get parsed graphs.
/// 2. Defining `ParanoidArgs` based on macro inputs.
/// 3. Calling `args.generate_pid()` to get a `TestInfo` struct (which includes the target graph and generated PID).
/// 4. Finding the node in the target graph using the generated PID via `find_node_unique`.
/// 5. Asserting that the `found_node.name()` matches the input `ident`.
///
/// # Arguments
///
/// * `$test_name`: Identifier for the generated test function.
/// * `fixture`: String literal for the fixture directory name.
/// * `relative_file_path`: String literal for the relative path to the source file within the fixture.
/// * `ident`: String literal for the identifier (name) of the item to check.
/// * `expected_path`: Slice literal `&[&str]` for the expected module path of the item's parent.
/// * `item_kind`: An `ploke_core::ItemKind` variant specifying the kind of the item.
/// * `expected_cfg`: An `Option<&[&str]>` for the expected CFG conditions.
///
/// # Example
/// ```ignore
/// paranoid_test_name_check!(
///     my_node_name_test,
///     fixture: "my_fixture",
///     relative_file_path: "src/items.rs",
///     ident: "MY_ITEM",
///     expected_path: &["crate", "items_module"],
///     item_kind: ItemKind::Const,
///     expected_cfg: None
/// );
/// ```
#[macro_export]
macro_rules! paranoid_test_name_check {
    (
        $test_name:ident,
        fixture: $fixture_name:expr,
        relative_file_path: $rel_path:expr,
        ident: $item_ident:expr,
        expected_path: $exp_path:expr,
        item_kind: $kind:expr,
        expected_cfg: $cfg:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            // 1. Run phases
            // Assuming run_phases_and_collect is in scope, typically via crate::common::...
            let successful_graphs = $crate::common::run_phases_and_collect($fixture_name);

            // 2. Define ParanoidArgs
            // Assuming ParanoidArgs is in scope, typically via crate::common::...
            let args = $crate::common::ParanoidArgs {
                fixture: $fixture_name,
                relative_file_path: $rel_path,
                ident: $item_ident,
                expected_path: $exp_path,
                item_kind: $kind,
                expected_cfg: $cfg,
            };

            // 3. Generate PID and get TestInfo
            let test_info = args.generate_pid(&successful_graphs)?;

            // 4. Find the node using the generated ID
            // GraphAccess and GraphNode traits need to be in scope for find_node_unique and name()
            // Assuming test_info.target_data() returns &ParsedCodeGraph which impl GraphAccess
            // and found_node will be &dyn GraphNode
            let graph_data = test_info.target_data();
            let expected_pid = test_info.test_pid();
            let found_node: &dyn syn_parser::parser::graph::GraphNode =
                graph_data.find_node_unique(expected_pid.into())?;

            // 5. Perform the name assertion
            assert_eq!(
                found_node.name(),
                args.ident,
                "Mismatch for name field. Expected: '{}', Actual: '{}'",
                args.ident,
                found_node.name()
            );

            Ok(())
        }
    };
}

/// Compares the node of one row with all its expected values.
///
/// The ID of the node is made again from `ParanoidArgs`, and the node is looked up with it. Every value of the row in
/// `$expected_data_map` is then compared, as [`syn_parser::parser::expect`] says for its type, and exactly one module
/// has to contain the node: the one in `ParanoidArgs::expected_path`. A failure lists every difference with file and
/// line. If no node has the ID, it lists the nodes that have the same values.
///
/// # Arguments
/// * `$test_name`: name of the test.
/// * `$data_key`: key of the row in both maps.
/// * `$args_map`: `lazy_static!` map to `ParanoidArgs`.
/// * `$expected_data_map`: `lazy_static!` map to the values, such as `ExpectedConstNode`.
/// * `$node_type`, `$expected_data_type`: such as `ConstNode` and `ExpectedConstNode`.
/// * `$downcast_method`: from `&dyn GraphNode` to the node type, such as `as_const`.
/// * `$log_target`: log target of the table.
///
/// # Example
/// ```ignore
/// paranoid_test_fields_and_values!(
///     my_const_full_check,
///     "crate::constants::MY_SPECIAL_CONST",
///     EXPECTED_CONSTS_ARGS,
///     EXPECTED_CONSTS_DATA,
///     syn_parser::parser::nodes::ConstNode,
///     syn_parser::parser::nodes::ExpectedConstNode,
///     as_const,
///     LOG_TEST_CONST
/// );
/// ```
#[macro_export]
macro_rules! paranoid_test_fields_and_values {
    (
        $test_name:ident,
        $data_key:expr,
        $args_map:ident,
        $expected_data_map:ident,
        $node_type:path,
        $expected_data_type:path,
        $downcast_method:ident,
        $log_target:ident
    ) => {
        #[test]
        fn $test_name() {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            let args = $args_map.get($data_key).unwrap_or_else(|| {
                panic!("ParanoidArgs not found for key: {}", $data_key);
            });
            let expected_data: &$expected_data_type = $expected_data_map.get($data_key).unwrap_or_else(|| {
                 panic!("{} not found for key: {}", stringify!($expected_data_type), $data_key);
            });
            $crate::common::table_checks::check_item::<$node_type>(
                args,
                $data_key,
                expected_data,
                |node| node.$downcast_method(),
                |node| node.span,
            );
            log::debug!(target: $log_target, "{} is as expected", $data_key);
        }
    };
}

/// Like [`paranoid_test_fields_and_values!`], but for associated [`syn_parser::parser::nodes::MethodNode`] items.
///
/// Uses [`crate::common::AssocParanoidArgs`] and [`crate::common::AssocParanoidArgs::generate_method_pid`] so
/// synthetic IDs match the owning `impl` / `trait` scope. Asserts exactly one
/// [`syn_parser::parser::relations::SyntacticRelation::ImplAssociatedItem`] or
/// [`syn_parser::parser::relations::SyntacticRelation::TraitAssociatedItem`] (not `Contains` from the parent module).
///
/// Map keys in `$args_map` / `$expected_data_map` must match `$data_key`. Expected data type is typically
/// [`syn_parser::parser::nodes::ExpectedMethodNode`].
#[macro_export]
macro_rules! assoc_paranoid_test_fields_and_values {
    (
        $test_name:ident,
        $data_key:expr,
        $args_map:ident,
        $expected_data_map:ident,
        $node_type:path,
        $expected_data_type:path,
        $downcast_method:ident,
        $log_target:ident
    ) => {
        #[test]
        fn $test_name() {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            let args = $args_map.get($data_key).unwrap_or_else(|| {
                panic!("AssocParanoidArgs not found for key: {}", $data_key);
            });
            let expected_data: &$expected_data_type = $expected_data_map.get($data_key).unwrap_or_else(|| {
                 panic!("{} not found for key: {}", stringify!($expected_data_type), $data_key);
            });
            let (_node, _file): (&$node_type, _) = $crate::common::table_checks::check_method(
                args,
                $data_key,
                expected_data,
                |node| node.$downcast_method(),
            );
            log::debug!(target: $log_target, "{} is as expected", $data_key);
        }
    };
}

/// Name-only check for an associated [`syn_parser::parser::nodes::MethodNode`], mirroring [`paranoid_test_name_check!`]
/// but using [`crate::common::AssocParanoidArgs`] and [`crate::common::AssocParanoidArgs::generate_method_pid`].
#[macro_export]
macro_rules! assoc_paranoid_test_name_check {
    (
        $test_name:ident,
        fixture: $fixture_name:expr,
        relative_file_path: $rel_path:expr,
        expected_path: $exp_path:expr,
        owner: $owner:expr,
        ident: $item_ident:expr,
        expected_cfg: $cfg:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let successful_graphs = $crate::common::run_phases_and_collect($fixture_name);

            let args = $crate::common::AssocParanoidArgs {
                fixture: $fixture_name,
                relative_file_path: $rel_path,
                expected_path: $exp_path,
                owner: $owner,
                ident: $item_ident,
                expected_cfg: $cfg,
            };

            let test_info = args.generate_method_pid(&successful_graphs)?;

            let graph_data = test_info.target_data();
            let expected_any = test_info.test_any_id();
            let found_node: &dyn syn_parser::parser::graph::GraphNode =
                graph_data.find_node_unique(expected_any)?;

            assert_eq!(
                found_node.name(),
                args.ident,
                "Mismatch for name field. Expected: '{}', Actual: '{}'",
                args.ident,
                found_node.name()
            );

            Ok(())
        }
    };
}

/// The check of [`paranoid_test_fields_and_values!`] as a function that returns the node and its graph, for tests that
/// look further. Used with [`run_paranoid_test!`].
#[macro_export]
macro_rules! paranoid_test_setup {
    (
        $setup_name:ident,
        $data_key:expr,
        $args_map:ident,
        $expected_data_map:ident,
        $node_type:path,
        $expected_data_type:path,
        $downcast_method:ident,
        $log_target:ident
    ) => {
        fn $setup_name() -> Result<( $node_type, &'static ParsedCodeGraph ), syn_parser::error::SynParserError> {
            let args = $args_map.get($data_key).unwrap_or_else(|| {
                panic!("ParanoidArgs not found for key: {}", $data_key);
            });
            let expected_data: &$expected_data_type = $expected_data_map.get($data_key).unwrap_or_else(|| {
                 panic!("{} not found for key: {}", stringify!($expected_data_type), $data_key);
            });
            let (node, file) = $crate::common::table_checks::check_item::<$node_type>(
                args,
                $data_key,
                expected_data,
                |node| node.$downcast_method(),
                |node| node.span,
            );
            log::debug!(target: $log_target, "{} is as expected", $data_key);
            Ok((node.clone(), file.graph))
        }
    };
}

/// Generate a tree-relation test that asserts an exact relation variant exists exactly once.
///
/// Intended for Phase 3 relation coverage where the fixture graph/tree are usually cached via
/// `lazy_static!` in the test module.
#[macro_export]
macro_rules! paranoid_tree_relation_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        tree: $tree:expr,
        expected: $expected:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::relation_paranoid::assert_tree_relation_once(
                $graph, $tree, &$expected,
            )?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! paranoid_imported_by_case {
    (
        $test_name:ident,
        parsed_graphs: $parsed_graphs:expr,
        tree: $tree:expr,
        target: $target:expr,
        expected_sources: [$($expected_source:expr),* $(,)?]
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::relation_paranoid::assert_imported_by_sources_exact(
                $parsed_graphs,
                $tree,
                $target,
                &[$($expected_source),*],
            )?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! type_use_resolution_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        report: $report:expr,
        expected: $expected:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::type_use_resolution::assert_type_use_resolution_once(
                $graph, $report, &$expected,
            )?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! type_use_slot_resolution_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        report: $report:expr,
        expected: $expected:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::type_use_resolution::assert_type_use_slot_resolutions_exact(
                $graph, $report, &$expected,
            )?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! type_relation_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        report: $report:expr,
        expected: $expected:expr
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::type_relation_resolution::TypeRelationView::new($graph, $report)
                .assert_once($expected)?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! type_relation_cases {
    (
        graph: $graph:expr,
        report: $report:expr,
        cases: [
            $(
                $test_name:ident => $expected:expr
            ),* $(,)?
        ]
    ) => {
        $(
            $crate::type_relation_case!(
                $test_name,
                graph: $graph,
                report: $report,
                expected: $expected
            );
        )*
    };
}

#[macro_export]
macro_rules! type_relations_present_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        report: $report:expr,
        expected: [$($expected:expr),* $(,)?]
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::type_relation_resolution::TypeRelationView::new($graph, $report)
                .assert_present(&[$($expected),*])?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! type_relations_exact_sources_case {
    (
        $test_name:ident,
        graph: $graph:expr,
        report: $report:expr,
        expected: [$($expected:expr),* $(,)?]
    ) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            $crate::common::type_relation_resolution::TypeRelationView::new($graph, $report)
                .assert_exact_sources(&[$($expected),*])?;

            Ok(())
        }
    };
}

#[macro_export]
macro_rules! run_paranoid_test {
    ($setup:ident, $test_name:ident $(, $test_body:expr)?) => {
        #[test]
        fn $test_name() -> Result<(), syn_parser::error::SynParserError> {
            let _ = env_logger::builder()
                .is_test(true)
                .format_timestamp(None)
                .try_init();

            let item = $setup()?;
            $(
                $test_body(item)?
            )?;
            Ok(())
        }
    };
}

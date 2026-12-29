//! Tests of the comparison itself, in [`ploke_test_tables::table`].

mod tests {
    use ploke_core::ItemKind;
    use ploke_test_tables::table::{row, wrong_owner};
    use ploke_test_tables::{FixtureFile, ParanoidArgs, init_log};
    use syn_parser::parser::ParsedCodeGraph;
    use syn_parser::parser::expect::{HashOf, Src};
    use syn_parser::parser::graph::GraphAccess;
    use syn_parser::parser::nodes::{
        ExpectedFieldNode, ExpectedStructNode, PrimaryNodeId, StructNode,
    };
    use syn_parser::parser::relations::SyntacticRelation;
    use syn_parser::parser::types::VisibilityKind;

    const ARGS: ParanoidArgs<'static> = ParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path: "src/structs.rs",
        ident: "TupleStruct",
        expected_path: &["crate", "structs"],
        expected_cfg: None,
        item_kind: ItemKind::Struct,
    };

    fn want() -> ExpectedStructNode {
        let field = ExpectedFieldNode {
            name: None,
            visibility: VisibilityKind::Public,
            attributes: vec![],
            cfgs: vec![],
        };
        ExpectedStructNode {
            name: "TupleStruct",
            span: Src::Whole("pub struct TupleStruct(pub i32, pub i32);"),
            visibility: VisibilityKind::Public,
            fields: vec![field.clone(), field],
            generic_params: vec![],
            where_predicates: vec![],
            attributes: vec![],
            docstring: None,
            tracking_hash: Some(HashOf::Source),
            cfgs: vec![],
        }
    }

    fn check(
        args: ParanoidArgs<'static>,
        want: ExpectedStructNode,
    ) -> Result<(&'static StructNode, FixtureFile), String> {
        init_log();
        row::<StructNode>("row", args, want).check()
    }

    fn message(args: ParanoidArgs<'static>, want: ExpectedStructNode) -> String {
        check(args, want).err().expect("the check fails")
    }

    #[test]
    fn a_failure_names_the_line_and_every_difference() {
        let mut row = want();
        row.docstring = Some("A pair.");
        row.fields[1].visibility = VisibilityKind::Inherited;
        row.fields.push(row.fields[0].clone());
        let expected = r#"
tests/fixture_crates/fixture_nodes/src/structs.rs:9  Struct row
   9 | pub struct TupleStruct(pub i32, pub i32);
  fields[1].visibility
    expected  Inherited
    found     Public
  fields[2]
    expected  ExpectedFieldNode { name: None, visibility: Public, attributes: [], cfgs: [] }
    found     nothing
  docstring
    expected  Some("A pair.")
    found     None
values that differ: 3
"#;
        assert_eq!(message(ARGS, row), expected);
    }

    /// The right values are in the row, so they become wrong here by a change of the row.
    #[test]
    fn a_known_fault_is_accepted_until_it_is_repaired() {
        let with_fault = |found| {
            let mut want = want();
            want.docstring = Some("A pair.");
            row::<StructNode>("row", ARGS, want).known_fault("docstring", found, "no reason")
        };
        assert!(with_fault("None").check().is_ok());
        let other = with_fault("Some(\"Pair.\")").check().err();
        assert!(other.expect("another value").contains("docstring"));
        let repaired =
            row::<StructNode>("row", ARGS, want()).known_fault("docstring", "None", "no reason");
        let message = repaired.check().err().expect("the fault is gone");
        assert!(message.contains("remove `known_fault`"), "{message}");
    }

    #[test]
    fn a_missing_parent_module_is_a_failure() {
        let args = ParanoidArgs {
            expected_path: &["crate", "elsewhere"],
            ..ARGS
        };
        let message = message(args.clone(), want());
        assert!(message.contains("elsewhere"), "{message}");
        assert!(
            message.contains("same values, but another ID: line 9"),
            "{message}"
        );

        let file = FixtureFile::open(ARGS.fixture, ARGS.relative_file_path);
        let (node, _) = check(ARGS, want()).expect("as expected");
        let missing = wrong_owner(&args, file.graph, node);
        assert_eq!(missing.expect("not there").path, "Contains");
    }

    #[test]
    fn an_id_without_a_node_is_a_failure_that_lists_equal_nodes() {
        let args = ParanoidArgs {
            expected_cfg: Some(&["unix"]),
            ..ARGS
        };
        let message = message(args.clone(), want());
        assert!(
            message.contains("no node has the ID made from this row"),
            "{message}"
        );
        assert!(
            message.contains("same values, but another ID: line 9"),
            "{message}"
        );
    }

    #[test]
    fn exactly_one_module_contains_an_item() {
        let (node, file) = check(ARGS, want()).expect("as expected");
        let id = PrimaryNodeId::from(node.id);
        let found = |graph: &ParsedCodeGraph| wrong_owner(&ARGS, graph, node);
        assert_eq!(found(file.graph), None);

        let is_container = |relation: &SyntacticRelation| matches!(relation, SyntacticRelation::Contains { target, .. } if *target == id);
        let relations = file.graph.relations();
        let container = *relations.iter().find(|one| is_container(one)).expect("one");
        let mut twice = file.graph.clone();
        twice.relations_mut().push(container);
        assert_eq!(found(&twice).expect("a difference").path, "Contains");
        let mut never = file.graph.clone();
        never.relations_mut().retain(|one| !is_container(one));
        assert_eq!(found(&never).expect("a difference").path, "Contains");
    }
}

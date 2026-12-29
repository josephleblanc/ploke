//! Which types share a node, checked with the visitors of both `syn` versions.

use std::fs;
use std::path::{Path, PathBuf};

use ploke_core::{IdTrait as _, NodeId};
use uuid::Uuid;

use super::code_visitor_syn1::CodeVisitor as CodeVisitor2015;
use super::type_processing::typed_tests::test_state;
use super::{CodeVisitor, FileError};
use crate::TestIds;
use crate::error::SynParserError;
use crate::parser::graph::{CodeGraph, GraphAccess, ParsedCodeGraph};
use crate::parser::nodes::{
    AnyTypeId, ModuleKind, ModuleNode, ModuleNodeId, ModuleNodeInfo, PrimaryNodeId, TypeDefNode,
    TypeScopeId,
};
use crate::parser::type_nodes::{
    ArrayType, FunctionType, ImplTraitType, InferredType, MacroType, NamedType, NeverType,
    ParenType, RawPointerType, ReferenceType, SliceType, SyntaxNode, TraitBoundType,
    TraitObjectType, TupleType, TypeConflict, TypeNode, TypeSyntax,
};
use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::VisibilityKind;

/// Edition 2015 is read by `code_visitor_syn1`, the other by `code_visitor`.
const EDITIONS: [&str; 2] = ["2015", "2021"];

fn parse(edition: &str, source: &str) -> ParsedCodeGraph {
    let package = tempfile::tempdir().unwrap();
    let manifest =
        format!("[package]\nname = \"ids\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    fs::create_dir(package.path().join("src")).unwrap();
    fs::write(package.path().join("Cargo.toml"), manifest).unwrap();
    fs::write(package.path().join("src/lib.rs"), source).unwrap();
    let mut output = crate::try_run_phases_and_merge(package.path()).expect("the package parses");
    output.extract_merged_graph().expect("a merged graph")
}

fn node(graph: &ParsedCodeGraph, id: impl Into<AnyTypeId>) -> &TypeNode {
    let id = id.into();
    let mut nodes = graph.type_graph().iter().filter(|node| node.id() == id);
    let node = nodes.next().expect("each type in use has a node");
    assert!(nodes.next().is_none(), "{id} has two nodes");
    node
}

/// The path of a type such as `u8`.
fn path(graph: &ParsedCodeGraph, id: OrdinaryTypeUseId) -> String {
    match node(graph, id) {
        TypeNode::Named(node) => node.path.join("::"),
        other => panic!("not a path: {other:?}"),
    }
}

/// The parameters and the return type of a function pointer.
fn signature(graph: &ParsedCodeGraph, id: OrdinaryTypeUseId) -> (Vec<String>, Option<String>) {
    match node(graph, id) {
        TypeNode::Function(node) => (
            node.parameters.iter().map(|id| path(graph, *id)).collect(),
            node.return_type.map(|id| path(graph, id)),
        ),
        other => panic!("not a function pointer: {other:?}"),
    }
}

fn assert_two_signatures(
    graph: &ParsedCodeGraph,
    first: OrdinaryTypeUseId,
    second: OrdinaryTypeUseId,
) {
    let with_return = (vec!["u8".to_string()], Some("u16".to_string()));
    let without = (vec!["u8".to_string(), "u16".to_string()], None);
    assert_ne!(first, second);
    assert_eq!(signature(graph, first), with_return);
    assert_eq!(signature(graph, second), without);
}

#[test]
fn a_return_type_is_not_taken_for_a_parameter() {
    for edition in EDITIONS {
        let graph = parse(edition, "pub fn g(_: fn(u8) -> u16, _: fn(u8, u16)) {}\n");
        let parameters = &graph.functions()[0].parameters;
        assert_two_signatures(&graph, parameters[0].type_id, parameters[1].type_id);

        let graph = parse(
            edition,
            "pub struct S { a: fn(u8) -> u16, b: fn(u8, u16) }\n",
        );
        let TypeDefNode::Struct(node) = &graph.defined_types()[0] else {
            panic!("expected `S`");
        };
        assert_two_signatures(&graph, node.fields[0].type_id, node.fields[1].type_id);
    }
}

#[test]
fn the_variants_of_an_enum_share_their_type_nodes() {
    for edition in EDITIONS {
        let graph = parse(
            edition,
            "pub enum E<T> { A(u8, Vec<T>), B { b: Vec<T>, c: u8 } }\n",
        );
        let TypeDefNode::Enum(node) = &graph.defined_types()[0] else {
            panic!("expected `E`");
        };
        let types = |variant: usize| {
            let fields = node.variants[variant].fields.iter();
            fields.map(|field| field.type_id).collect::<Vec<_>>()
        };
        let [a, b] = [types(0), types(1)];
        assert_eq!([a[0], a[1]], [b[1], b[0]]);
        assert_eq!(graph.type_graph().len(), 3, "`u8`, `T` and `Vec<T>`");
    }
}

#[test]
fn an_associated_const_sees_the_names_of_its_impl() {
    for edition in EDITIONS {
        let source = "pub struct S;\n\
                      impl<T> Tr<T> for S { const A: Option<T> = None; const B: Option<T> = None; }\n";
        let graph = parse(edition, source);
        let consts = &graph.impls()[0].assoc_consts;
        assert_eq!(consts[0].type_id, consts[1].type_id);
        // `S`, `Tr<T>`, `T` and `Option<T>`.
        assert_eq!(graph.type_graph().len(), 4);
    }
}

#[test]
fn equal_types_in_two_items_have_two_nodes() {
    for edition in EDITIONS {
        let graph = parse(edition, "pub fn a<T>(_: T) {}\npub fn b<T>(_: T) {}\n");
        let [a, b] = graph.functions() else {
            panic!("expected two functions");
        };
        assert_ne!(a.parameters[0].type_id, b.parameters[0].type_id);
    }
}

/// `syn` 2 takes `async` for a keyword, but a file of edition 2015 is read by `syn` 1, so nothing rewrites
/// such a name to `r#async` before the nodes are made.
#[test]
fn a_path_in_edition_2015_keeps_a_name_that_is_a_keyword_now() {
    let source = "pub mod async { pub struct S; }\npub fn f(_: async::S) {}\n";
    let graph = parse("2015", source);
    let f = graph.functions().iter().find(|node| node.name == "f");
    assert_eq!(path(&graph, f.unwrap().parameters[0].type_id), "async::S");
}

fn in_scope<S: TypeSyntax>(scope: u128, syntax: S) -> SyntaxNode<S> {
    let scope = ModuleNodeId::new_test(NodeId::Synthetic(Uuid::from_u128(scope)));
    SyntaxNode::new(TypeScopeId::from(scope), syntax)
}

fn named(path: &str) -> NamedType {
    NamedType {
        path: vec![path.into()],
        is_fully_qualified: false,
        qualified_self: None,
        qualified_trait: None,
        arguments: Vec::new(),
    }
}

/// These change if the format does, and then every database has to be made again. Say so in the commit.
#[test]
fn the_ids_of_one_node_of_each_kind_stay() {
    fn id<S: TypeSyntax>(syntax: S) -> (&'static str, String) {
        let node = in_scope(1, syntax);
        let id: AnyTypeId = node.id().into();
        (S::KIND, id.uuid().to_string())
    }
    let small: OrdinaryTypeUseId = in_scope(1, named("u8")).id().into();
    let bound = TraitBoundType {
        path: vec!["Tr".into()],
        is_fully_qualified: false,
        arguments: vec![small],
    };
    let bounds = vec![in_scope(1, bound.clone()).id().into()];
    let ids = [
        id(NamedType {
            path: vec!["Tr".into(), "Out".into()],
            is_fully_qualified: true,
            qualified_self: Some(small),
            qualified_trait: Some(in_scope(1, named("Tr")).id().into()),
            arguments: vec![small],
        }),
        id(ReferenceType {
            lifetime: Some("a".into()),
            is_mutable: true,
            referenced: small,
        }),
        id(SliceType { element: small }),
        id(ArrayType {
            element: small,
            size: Some("3".into()),
        }),
        id(TupleType {
            elements: vec![small, small],
        }),
        id(FunctionType {
            parameters: vec![small],
            return_type: Some(small),
            is_unsafe: true,
            is_extern: true,
            abi: Some("C".into()),
        }),
        id(NeverType),
        id(InferredType),
        id(RawPointerType {
            is_mutable: true,
            pointee: small,
        }),
        id(TraitObjectType {
            dyn_token: true,
            bounds: bounds.clone(),
        }),
        id(ImplTraitType { bounds }),
        id(bound),
        id(ParenType { inner: small }),
        id(MacroType {
            name: "m".into(),
            tokens: "a b".into(),
        }),
    ];
    let expected = [
        ("Named", "3677cc52-8b1e-5af3-841e-552bf907630f"),
        ("Reference", "1f757681-b9ee-59f5-8415-b1e97a2df3e5"),
        ("Slice", "5739a3e6-b74c-5922-8b5d-837644959673"),
        ("Array", "16ee4770-7ace-5ba3-8311-6b065ec961ed"),
        ("Tuple", "98a701b7-34ad-5cc2-96cd-a8cfea7ba97c"),
        ("Function", "0ff37966-1af1-5d20-a5b7-48ff864cfa62"),
        ("Never", "b8defa4e-d31d-5673-b81b-9a8389a33f5e"),
        ("Inferred", "5d3ca2b0-3850-5d90-baac-5c4b6d78c530"),
        ("RawPointer", "733fc8e5-51da-54d1-8869-9d6f91c801ee"),
        ("TraitObject", "af795b64-a8fe-5d98-b3c7-d5c3c6f91066"),
        ("ImplTrait", "fa4277c9-8570-5f9e-b6d8-2f83c45740bb"),
        ("TraitBound", "20a05a00-6428-52b4-a971-39f2a420ec7c"),
        ("Paren", "a691198f-40c3-509c-a8b8-cccc023bc0b7"),
        ("Macro", "b0b3ecbd-82f0-5136-bb08-0a1c5457ed8c"),
    ];
    assert_eq!(ids, expected.map(|(kind, id)| (kind, id.to_string())));
}

/// The bytes put together by hand, without the encoder.
#[test]
fn an_id_is_the_hash_of_scope_kind_and_labelled_fields() {
    let text = |text: &str| [&(text.len() as u64).to_le_bytes(), text.as_bytes()].concat();
    let element = in_scope(1, named("u8")).id();
    let bytes = [
        text("ploke type node, format 1"),
        Uuid::from_u128(1).as_bytes().to_vec(),
        text("Slice"),
        text("element"),
        element.uuid().as_bytes().to_vec(),
    ];
    let expected = Uuid::new_v5(&ploke_core::PROJECT_NAMESPACE_UUID, &bytes.concat());
    let element = element.into();
    assert_eq!(in_scope(1, SliceType { element }).id().uuid(), expected);
}

#[test]
fn the_scope_is_part_of_the_id() {
    let [one, two] = [1, 2].map(|scope| in_scope(scope, named("T")));
    assert_ne!(one.id(), two.id());
}

#[test]
fn a_stored_node_must_have_the_id_of_its_content() {
    let node = TypeNode::from(in_scope(1, named("u8")));
    let stored = serde_json::to_string(&node).unwrap();
    assert_eq!(serde_json::from_str::<TypeNode>(&stored).unwrap(), node);
    let error = serde_json::from_str::<TypeNode>(&stored.replace("\"u8\"", "\"u9\"")).unwrap_err();
    assert!(error.to_string().contains("has the content of"), "{error}");
}

/// Runs the visitor for `edition` on a file, as if it had met `known` before.
fn visited(
    edition: &str,
    source: &str,
    known: Option<TypeNode>,
) -> Result<CodeGraph, Box<TypeConflict>> {
    let mut state = test_state();
    let Some(PrimaryNodeId::Module(root)) = state.current_primary_defn_scope.last() else {
        panic!("the state starts in the root module");
    };
    let root = ModuleNodeInfo {
        id: root.base_tid(),
        name: "crate".into(),
        path: vec!["crate".into()],
        visibility: VisibilityKind::Public,
        attributes: Vec::new(),
        docstring: None,
        imports: Vec::new(),
        exports: Vec::new(),
        span: (0, source.len()),
        tracking_hash: None,
        module_def: ModuleKind::Inline {
            items: Vec::new(),
            span: (0, source.len()),
        },
        cfgs: Vec::new(),
    };
    state.code_graph.modules.push(ModuleNode::new(root));
    state.current_module_path = vec!["crate".into()];
    known
        .into_iter()
        .for_each(|node| state.type_nodes.insert(node));
    match edition {
        "2015" => {
            let file = syn1::parse_file(source).unwrap();
            syn1::visit::Visit::visit_file(&mut CodeVisitor2015::new(&mut state), &file);
        }
        _ => {
            let file = syn::parse_file(source).unwrap();
            syn::visit::Visit::visit_file(&mut CodeVisitor::new(&mut state), &file);
        }
    }
    state.finish()
}

#[test]
fn an_id_with_two_contents_fails_the_file() {
    let source = "pub fn f(_: &u8, _: u8) {}\n";
    for edition in EDITIONS {
        let graph = visited(edition, source, None).expect("no conflict in valid code");
        let [TypeNode::Named(first), TypeNode::Reference(_)] = &graph.type_graph[..] else {
            panic!("expected `u8` and `&u8`: {:?}", graph.type_graph);
        };
        let again = visited(edition, source, Some(first.clone().into()));
        assert_eq!(again.unwrap().type_graph, graph.type_graph);

        let wrong = TypeNode::from(first.with_wrong_syntax(named("u16")));
        let conflict = visited(edition, source, Some(wrong.clone())).unwrap_err();
        assert_eq!(conflict.first, wrong);
        assert_eq!(conflict.second, first.clone().into());

        let path = PathBuf::from("src/lib.rs");
        let error = FileError::from(conflict).in_file(path);
        assert!(
            matches!(&error, SynParserError::TypeConflict { path, .. } if path == Path::new("src/lib.rs")),
            "{error}"
        );
    }
}

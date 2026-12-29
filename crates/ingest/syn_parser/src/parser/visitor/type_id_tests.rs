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
    Abi, ArrayType, Bound, Captured, ConstText, FnPtrParam, FunctionType, GenericArg,
    ImplTraitType, InferredType, LifetimeName, MacroBrackets, MacroType, NamedType, NeverType,
    ParenType, PathSegment, QualifiedSelf, RawPointerType, ReferenceType, SegmentArguments,
    SliceType, SyntaxNode, TraitBoundType, TraitObjectType, TupleType, TypeConflict, TypeNode,
    TypePath, TypeSyntax, Variadic,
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
        TypeNode::Named(node) => node.path.names().join("::"),
        other => panic!("not a path: {other:?}"),
    }
}

/// The parameters and the return type of a function pointer.
fn signature(graph: &ParsedCodeGraph, id: OrdinaryTypeUseId) -> (Vec<String>, Option<String>) {
    match node(graph, id) {
        TypeNode::Function(node) => (
            node.parameters.iter().map(|p| path(graph, p.ty)).collect(),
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

fn path_with(name: &str, arguments: SegmentArguments) -> TypePath {
    let name = name.into();
    TypePath {
        global: false,
        segments: vec![PathSegment { name, arguments }],
    }
}

fn named(name: &str) -> NamedType {
    NamedType {
        path: path_with(name, SegmentArguments::None),
        qualified: None,
    }
}

fn life() -> LifetimeName {
    LifetimeName("a".into())
}

/// One argument of each kind, with one bound of each kind.
fn every_argument(ty: OrdinaryTypeUseId) -> Vec<GenericArg> {
    let bound = in_scope(1, trait_bound(SegmentArguments::None));
    vec![
        GenericArg::Lifetime(life()),
        GenericArg::Type(ty),
        GenericArg::Const(ConstText("3".into())),
        GenericArg::AssocType {
            name: "A".into(),
            arguments: vec![GenericArg::Type(ty)],
            ty,
        },
        GenericArg::AssocConst {
            name: "B".into(),
            arguments: Vec::new(),
            value: ConstText("4".into()),
        },
        GenericArg::AssocBound {
            name: "C".into(),
            arguments: vec![GenericArg::Lifetime(life())],
            bounds: vec![Bound::Trait(bound.id().into()), Bound::Lifetime(life())],
        },
    ]
}

fn trait_bound(arguments: SegmentArguments) -> TraitBoundType {
    TraitBoundType {
        is_paren: true,
        is_tilde_const: true,
        is_maybe: true,
        binder: vec![life()],
        path: path_with("Tr", arguments),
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
    let bound = trait_bound(SegmentArguments::Angle(every_argument(small)));
    let bounds = vec![
        Bound::Trait(in_scope(1, bound.clone()).id().into()),
        Bound::Lifetime(life()),
        Bound::Captures(vec![
            Captured::Lifetime(life()),
            Captured::Param("T".into()),
        ]),
    ];
    let ids = [
        id(NamedType {
            path: TypePath {
                global: true,
                segments: vec![PathSegment {
                    name: "Fn".into(),
                    arguments: SegmentArguments::Paren {
                        inputs: vec![small],
                        output: Some(small),
                    },
                }],
            },
            qualified: Some(QualifiedSelf {
                self_type: small,
                trait_ref: Some(in_scope(1, named("Tr")).id()),
            }),
        }),
        id(ReferenceType {
            lifetime: Some("a".into()),
            is_mutable: true,
            referenced: small,
        }),
        id(SliceType { element: small }),
        id(ArrayType {
            element: small,
            length: ConstText("3".into()),
        }),
        id(TupleType {
            elements: vec![small, small],
        }),
        id(FunctionType {
            binder: vec![life()],
            is_unsafe: true,
            abi: Abi::Named("C".into()),
            parameters: vec![
                FnPtrParam {
                    name: Some("a".into()),
                    ty: small,
                },
                FnPtrParam {
                    name: None,
                    ty: small,
                },
            ],
            variadic: Some(Variadic {
                name: Some("rest".into()),
            }),
            return_type: Some(small),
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
            brackets: MacroBrackets::Bracket,
            tokens: "a b".into(),
        }),
    ];
    let expected = [
        ("Named", "c1c59ece-2729-50d3-a81c-207b5c41c042"),
        ("Reference", "4df930d9-9f22-5f3f-8807-e26eadd588e4"),
        ("Slice", "e47bd1d2-bec4-5eda-a8ff-bb779cad660f"),
        ("Array", "343d32e3-fbff-5b51-bdae-73deb580ba1d"),
        ("Tuple", "aa81f583-20a1-5df0-98a1-02c50b1de037"),
        ("Function", "88ca8423-bff5-5499-8e4c-7c458753fe55"),
        ("Never", "b8defa4e-d31d-5673-b81b-9a8389a33f5e"),
        ("Inferred", "5d3ca2b0-3850-5d90-baac-5c4b6d78c530"),
        ("RawPointer", "aa55b61e-3354-59e4-bc1b-62251aad6021"),
        ("TraitObject", "52c81450-e35e-57f0-9c51-e8a2ffbc3662"),
        ("ImplTrait", "54eae10c-79d0-5839-bd3b-80f3acdb2d6d"),
        ("TraitBound", "9578f3d9-0a67-541b-a639-a03e2da5d11b"),
        ("Paren", "3b423322-0732-5924-b479-0d9d473aab2b"),
        ("Macro", "fbae91dd-2c44-521e-aac8-5a606a38b751"),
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

//! Transforms CodeGraph into CozoDB relations

// -- external
use cozo::{DataValue, Db, MemStorage, Num};

use crate_context::{transform_build_script, transform_crate_context};
pub use workspace::{store_parsed_workspace, store_typed_workspace, transform_parsed_workspace};
// -- from workspace
use syn_parser::ParsedCodeGraph;
use syn_parser::parser::nodes::*;
use syn_parser::parser::types::TypeNode;
use syn_parser::parser::{graph::CodeGraph, nodes::TypeDefNode, types::VisibilityKind};
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::resolve::type_resolution_v2::{exports_of_library, resolve_types_of_trees};
use syn_parser::utils::LogStyle;

// ---- local imports ----
// -- error handling --
use crate::error::TransformError;
use crate::macro_traits::cozo_span;

// -- script creations
// use crate::schema::*;

// -- transforms
use consts::transform_consts;
use edges::transform_relations;
use edges::transform_type_relations;
use enums::transform_enums;
use impls::transform_impls;
use imports::transform_imports;
use macro_calls::{ItemsOfCalls, transform_item_of_call, transform_macro_calls};
use macros::transform_macros;
use module::transform_modules;
use packages::{OpenNames, OutsideNames, transform_dependencies, transform_exports};
use replace_crate::{ParsedRows, compare_crate};
use statics::transform_statics;
use std::collections::{BTreeMap, BTreeSet};
use structs::transform_structs;
use tracing::instrument;
use traits::transform_traits;
use type_alias::transform_type_aliases;
use type_graph::transform_type_graph_edges;
use type_node::transform_types;
use type_users::put_type_users;
use unions::transform_unions;

mod fields;
mod secondary_nodes;
// -- special case nodes --
pub mod compilation_unit;
pub mod union_crate_masks;
pub use compilation_unit::insert_structural_compilation_unit_slice;
pub use union_crate_masks::{
    compare_union_crate_and_structural_masks, transform_union_crate_and_structural_masks,
};
mod crate_context;
pub use crate_context::stored_inputs_hash;
mod replace_crate;
pub use replace_crate::{
    CrateChange, CrateRows, CrateUpdate, PutRow, has_neighbours, link_packages, outside_links,
    remove_crate, rows_of_crate, stored_dependencies,
};
#[cfg(feature = "body_uses")]
pub use replace_crate::{NamedItems, items_named, outdated_types};
mod typed;
#[cfg(feature = "body_uses")]
pub use typed::Together;
pub use typed::{Names, Parsed, Typed, read_together};
mod workspace;
// -- primary nodes --
#[cfg(feature = "body_uses")]
mod body_uses;
mod consts;
mod edges;
mod enums;
mod functions;
mod impls;
mod imports;
mod macro_calls;
mod macros;
mod module;
mod packages;
mod parents;
mod statics;
mod structs;
mod traits;
mod type_alias;
mod unions;
mod unread_items;

// -- types --
mod type_graph;
mod type_node;
mod type_users;

// -- primary node transforms
use functions::transform_functions;
use parents::Parents;
use unread_items::transform_unread_items;

// -- secondary node transformations
use secondary_nodes::{
    process_attributes, process_generic_params, process_params, put_attributes, put_generic_params,
    text_or_null,
};

// -- schema
use crate::schema::secondary_nodes::AttributeNodeSchema;

// -- edges

#[deprecated = "Use transform_parsed_graph instead"]
/// Transforms a CodeGraph into CozoDB relations
pub fn transform_code_graph(
    db: &Db<MemStorage>,
    code_graph: CodeGraph,
    tree: &ModuleTree,
    namespace: uuid::Uuid,
) -> Result<(), TransformError> {
    let links = tree.tree_relations().iter().map(|relation| relation.rel());
    let parents = Parents::new(code_graph.relations.iter().chain(links))?;

    // Transform types
    transform_types(db, code_graph.type_graph)?;

    // Transform functions
    transform_functions(db, code_graph.functions, &parents)?;

    // Transform defined types (structs, enums, etc.)
    //  TODO: Refactor CodeGraph to split these nodes into their own collections.
    transform_defined_types(db, code_graph.defined_types, &parents)?;

    // Transform traits
    transform_traits(db, code_graph.traits, &parents)?;

    // Transform impls
    transform_impls(db, code_graph.impls, &parents)?;

    // Transform modules
    transform_modules(db, code_graph.modules, namespace, &parents)?;

    // Transform consts
    transform_consts(db, code_graph.consts, &parents)?;

    // Transoform statics
    transform_statics(db, code_graph.statics, &parents)?;

    // Transform macros
    transform_macros(db, code_graph.macros, &parents)?;

    // Transform imports/reexports
    transform_imports(db, code_graph.use_statements, &parents)?;

    // Transform relations
    transform_relations(db, code_graph.relations)?;

    Ok(())
}

/// Transforms a CodeGraph into CozoDB relations, inserts into the cozo database
#[instrument(skip_all)]
pub fn transform_parsed_graph(
    db: &Db<MemStorage>,
    parsed_graph: ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<CrateChange, TransformError> {
    compare_parsed_graph(db, parsed_graph, trees)?.write(db)
}

/// Compares a parsed crate with the stored one. Nothing is written yet. It is read alone, so this is only for a package that has
/// nothing to do with the other stored ones.
pub fn compare_parsed_graph(
    db: &Db<MemStorage>,
    parsed_graph: ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<CrateUpdate, TransformError> {
    let typed = read_alone(&parsed_graph, trees)?;
    compare_typed_graph(db, parsed_graph, trees, typed)
}

fn read_alone(graph: &ParsedCodeGraph, trees: &[ModuleTree]) -> Result<Typed, TransformError> {
    let mut typed = read_together(&[(graph, trees)], &[])?;
    Ok(typed.pop().expect("as many as were given"))
}

/// The same for a crate that was read together with others.
pub fn compare_typed_graph(
    db: &Db<MemStorage>,
    mut parsed_graph: ParsedCodeGraph,
    trees: &[ModuleTree],
    typed: Typed,
) -> Result<CrateUpdate, TransformError> {
    #[cfg(feature = "body_uses")]
    let typed_with = typed.with.clone();
    let skipped_targets = std::mem::take(&mut parsed_graph.skipped_targets);
    let build_script_problem = parsed_graph.build_script_problem();
    let context = parsed_graph.crate_context.as_ref();
    let unread_files = context.map_or_else(Vec::new, |context| context.unread_files.clone());
    let unread_items = parsed_graph.graph.unread_items.clone();
    let unused_files = parsed_graph.unused_files();
    let parsed = ParsedRows::new(db)?;
    write_graph(&parsed, parsed_graph, trees, typed)?;
    let mut update = compare_crate(parsed)?;
    #[cfg(feature = "body_uses")]
    {
        update.change.typed_with = Some(typed_with);
    }
    update.change.skipped_targets = skipped_targets;
    update.change.build_script_problem = build_script_problem;
    update.change.unread_files = unread_files;
    update.change.unread_items = unread_items;
    update.change.unused_files = unused_files;
    Ok(update)
}

/// The tables that [`write_graph`] has filled after one of its steps. Those that come late or have few rows are in none.
mod filled {
    /// What `transform_type_graph_edges` writes, but for `type_use` and `type_contains`, which `put_type_users` reads.
    pub(super) const BY_TYPE_EDGES: [&str; 11] = [
        "type_argument",
        "lifetime_bound",
        "type_use_associated_type_bound_slot",
        "type_use_field_slot",
        "type_use_generic_bound_slot",
        "type_use_generic_param_bound_slot",
        "type_use_param_slot",
        "type_use_trait_super_slot",
        "type_use_where_bound_slot",
        "type_use_where_generic_param_bound_slot",
        "type_use_where_subject_slot",
    ];
    pub(super) const BY_CALLS: [&str; 6] = [
        "gap_at",
        "included_file",
        "item_of_call",
        "macro_call",
        "macro_gap",
        "used_macro",
    ];
    pub(super) const BY_TYPES: [&str; 14] = [
        "array_type",
        "function_type",
        "impl_trait_type",
        "inferred_type",
        "macro_type",
        "named_type",
        "never_type",
        "paren_type",
        "raw_pointer_type",
        "reference_type",
        "slice_type",
        "trait_object_type",
        "trait_ref_type",
        "tuple_type",
    ];
    /// Functions, types, traits and impls. They share the tables of parameters.
    pub(super) const BY_ITEMS: [&str; 16] = [
        "assoc_const",
        "assoc_type",
        "enum",
        "field",
        "function",
        "generic_const",
        "generic_lifetime",
        "generic_type",
        "impl",
        "method",
        "param",
        "struct",
        "trait",
        "type_alias",
        "union",
        "variant",
    ];
    pub(super) const BY_RELATIONS: [&str; 1] = ["syntax_edge"];
}

/// Hands over the rows of a crate.
fn write_graph(
    db: &ParsedRows,
    parsed_graph: ParsedCodeGraph,
    trees: &[ModuleTree],
    typed: Typed,
) -> Result<(), TransformError> {
    let mut type_relations = Vec::new();
    let mut unlinked: BTreeMap<&str, usize> = BTreeMap::new();
    let (outside, open) = typed.names.missing((&parsed_graph, trees))?;
    let typed::Names { reports, exports } = typed.names;
    for (tree, report) in trees.iter().zip(reports) {
        for unresolved in tree.unresolved_imports() {
            *unlinked.entry(unresolved.cause.label()).or_default() += 1;
        }
        type_relations.extend(report.relations);
        for unresolved in &report.unresolved {
            *unlinked.entry(unresolved.cause.label()).or_default() += 1;
        }
    }
    type_relations.sort_unstable();
    type_relations.dedup();
    #[cfg(feature = "body_uses")]
    typed.code.put(db, exports.as_ref())?;

    let mut code_graph = parsed_graph.graph;
    // The links that only the trees have: from `mod name;` to its file, and from items to imports.
    let mut links: BTreeSet<_> = trees
        .iter()
        .flat_map(|tree| tree.tree_relations())
        .map(|relation| *relation.rel())
        .collect();
    for relation in &code_graph.relations {
        links.remove(relation);
    }
    let parents = Parents::new(code_graph.relations.iter().chain(&links))?;
    let crate_context = parsed_graph
        .crate_context
        .expect("Invariant: All Code Graphs must have a Crate Context");
    let gaps = code_graph.macro_calls.iter();
    let gaps = gaps.filter(|call| matches!(call.outcome, CallOutcome::Gap(_)));
    tracing::info!(
        "`{}`: {} type links, {} macro calls not expanded, {} types in `extern` blocks, {} items not read, imports and types without a link: {unlinked:?}",
        crate_context.name,
        type_relations.len(),
        gaps.count(),
        code_graph.foreign_types.len(),
        code_graph.unread_items.len(),
    );

    let mut items_of_calls = ItemsOfCalls::new();
    // First, so that an error about another row can name the package.
    let namespace = crate_context.namespace;
    tracing::trace!("{}: Starting", "crate_context".log_step());
    transform_build_script(db, &crate_context, &parsed_graph.undecided_cfgs)?;
    transform_crate_context(db, crate_context.clone())?;

    code_graph.try_for_each_span(|item, span| match item {
        // A call that another one made has that in its own row
        Some(AnyNodeId::MacroCall(_)) | None => Ok(()),
        Some(item) => {
            if let Some(call) = span.call() {
                items_of_calls.entry(call).or_default().push(item);
            }
            transform_item_of_call(db, item, *span)
        }
    })?;
    tracing::trace!("{}: Starting", "type_graph_edges".log_step());
    transform_type_graph_edges(db, &code_graph, &type_relations)?;
    db.complete(&filled::BY_TYPE_EDGES)?;
    transform_macro_calls(db, code_graph.macro_calls, items_of_calls, namespace)?;
    db.complete(&filled::BY_CALLS)?;
    transform_unread_items(db, &code_graph.unread_items)?;
    tracing::trace!("{}: Starting", "types".log_step());
    transform_types(db, code_graph.type_graph)?;
    db.complete(&filled::BY_TYPES)?;
    tracing::trace!("{}: Starting", "functions".log_step());
    transform_functions(db, code_graph.functions, &parents)?;

    tracing::trace!("{}: Starting", "defined_types".log_step());
    transform_defined_types(db, code_graph.defined_types, &parents)?;

    tracing::trace!("{}: Starting", "traits".log_step());
    transform_traits(db, code_graph.traits, &parents)?;
    tracing::trace!("{}: Starting", "impls".log_step());
    transform_impls(db, code_graph.impls, &parents)?;
    db.complete(&filled::BY_ITEMS)?;
    tracing::trace!("{}: Starting", "modules".log_step());
    transform_modules(db, code_graph.modules, namespace, &parents)?;
    tracing::trace!("{}: Starting", "consts".log_step());
    transform_consts(db, code_graph.consts, &parents)?;
    tracing::trace!("{}: Starting", "statics".log_step());
    transform_statics(db, code_graph.statics, &parents)?;
    tracing::trace!("{}: Starting", "macros".log_step());
    transform_macros(db, code_graph.macros, &parents)?;
    tracing::trace!("{}: Starting", "imports".log_step());
    transform_imports(db, code_graph.use_statements, &parents)?;
    tracing::trace!("{}: Starting", "relations".log_step());
    transform_relations(db, code_graph.relations)?;
    transform_relations(db, links)?;
    db.complete(&filled::BY_RELATIONS)?;
    tracing::trace!("{}: Starting", "type_relations".log_step());
    transform_type_relations(db, &type_relations)?;
    outside.transform(db)?;
    open.transform(db, namespace)?;
    put_type_users(db)?;

    if let Some(exports) = exports {
        transform_exports(db, &exports, namespace)?;
    }
    transform_dependencies(db, &crate_context)?;
    #[cfg(feature = "body_uses")]
    {
        let of_package = replace_crate::sign::seen_of(&crate_context, &parsed_graph.undecided_cfgs);
        let seen = [typed.seen, of_package].concat();
        db.sign(namespace, &seen)?;
    }

    Ok(())
}

#[instrument(skip_all)]
fn transform_defined_types(
    db: &impl PutRow,
    defined_types: Vec<TypeDefNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut type_aliases = Vec::new();
    let mut unions = Vec::new();

    for defined_type in defined_types.into_iter() {
        match defined_type {
            TypeDefNode::Struct(sn) => structs.push(sn),
            TypeDefNode::Enum(en) => enums.push(en),
            TypeDefNode::TypeAlias(tn) => type_aliases.push(tn),
            TypeDefNode::Union(un) => unions.push(un),
        }
    }
    transform_structs(db, structs, parents)?;
    transform_enums(db, enums, parents)?;
    transform_type_aliases(db, type_aliases, parents)?;
    transform_unions(db, unions, parents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use cozo::{DataValue, Db, MemStorage, ScriptMutability};
    use ploke_test_utils::test_run_phases_and_collect;
    use std::collections::BTreeMap;
    use syn_parser::parser::ParsedCodeGraph;

    use crate::{error::TransformError, schema::create_schema_all};

    use super::transform_parsed_graph;

    #[test]
    fn a_crate_whose_packages_were_not_read_is_refused() {
        let db = Db::new(MemStorage::default()).expect("a database");
        db.initialize().expect("an empty database");
        create_schema_all(&db).expect("the schema");
        let graphs = test_run_phases_and_collect("fixture_nodes");
        let mut merged = ParsedCodeGraph::merge_new(graphs).expect("one graph");
        let tree = merged.build_tree_and_prune().expect("a tree");
        merged.crate_context.as_mut().expect("the crate").packages = None;
        let error = transform_parsed_graph(&db, merged, std::slice::from_ref(&tree));
        let error = error.expect_err("its dependencies would be missing");
        assert!(
            error.to_string().contains("were not read"),
            "another error: {error}"
        );
    }

    #[test]
    fn test_insert_all() -> Result<(), TransformError> {
        // initialize db
        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");
        // create and insert schema for all nodes
        create_schema_all(&db)?;

        // run the parser
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        // merge results from all files
        let mut merged =
            ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");

        // build module tree
        let tree = merged.build_tree_and_prune().unwrap_or_else(|e| {
            tracing::error!(target: "transform_function",
                "Error building tree: {}",
                e
            );
            panic!()
        });

        transform_parsed_graph(&db, merged, std::slice::from_ref(&tree))?;

        let resolved_type_rows = db.run_script(
            r#"?[source_id, target_id] :=
                *type_relation {
                    source_id,
                    target_id,
                    relation_kind: "Ordinary" @ 'NOW'
                }"#,
            BTreeMap::new(),
            ScriptMutability::Immutable,
        )?;
        assert!(
            !resolved_type_rows.rows.is_empty(),
            "expected resolved type relation edges"
        );

        Ok(())
    }

    /// Stores a one-file crate and returns the rows of `query`.
    fn stored_rows(source: &str, query: &str) -> Vec<Vec<DataValue>> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            "[package]\nname = \"stored\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join("src/lib.rs"), source).unwrap();

        let mut output = syn_parser::try_run_phases_and_merge(tmp.path()).expect("crate parses");
        let graph = output.extract_merged_graph().expect("merged graph");
        let trees = output.extract_module_trees();
        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");
        create_schema_all(&db).expect("schema");
        transform_parsed_graph(&db, graph, &trees).expect("crate is stored");
        db.run_script(query, BTreeMap::new(), ScriptMutability::Immutable)
            .expect("query")
            .rows
    }

    #[test]
    fn every_parameter_is_stored() {
        let rows = stored_rows(
            "pub fn f(a: i32, b: i32, c: u8) {}\n",
            "?[param_index, name] := *param { param_index, name @ 'NOW' }",
        );
        let expected = [(0, "a"), (1, "b"), (2, "c")]
            .map(|(index, name)| vec![DataValue::from(index), DataValue::from(name)]);
        assert_eq!(rows, expected);
    }

    #[test]
    fn every_attribute_is_stored() {
        let rows = stored_rows(
            "#[must_use]\n#[inline]\npub fn f() -> i32 { 0 }\n",
            "?[index, name] := *attribute { index, name @ 'NOW' }",
        );
        let expected = [(0, "must_use"), (1, "inline")]
            .map(|(index, name)| vec![DataValue::from(index), DataValue::from(name)]);
        assert_eq!(rows, expected);
    }

    #[test]
    fn import_keeps_both_edges_from_its_module() {
        let rows = stored_rows(
            "pub struct S;\npub mod m { use crate::S; pub fn f(_: S) {} }\n",
            r#"?[relation_kind] := *import { id @ 'NOW' },
                *syntax_edge { target_id: id, relation_kind, source_kind: "Module" @ 'NOW' }"#,
        );
        let expected = ["Contains", "ModuleImports"].map(|kind| vec![DataValue::from(kind)]);
        assert_eq!(rows, expected);
    }

    #[test]
    fn lifetime_bounds_are_stored_as_names() {
        let rows = stored_rows(
            "pub struct S<'a, 'b: 'a>(pub &'a u8, pub &'b u8);\n",
            "?[param_index, bounds] := *generic_lifetime { param_index, bounds @ 'NOW' }",
        );
        let expected = [(0, vec![]), (1, vec![DataValue::from("a")])]
            .map(|(index, bounds)| vec![DataValue::from(index), DataValue::List(bounds)]);
        assert_eq!(rows, expected);
    }
}

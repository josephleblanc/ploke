//! From the row of an associated item to the ID of its node: a method, const or type in an `impl` or a `trait`.
//!
//! The synthetic IDs use the owning [`ImplNodeId`] or [`TraitNodeId`] as
//! `parent_scope_id`, as the visitor does (see `GeneratesAnyNodeId`).
//!
//! Phase 1 assumes merged cfgs are empty (no `#[cfg]` on enclosing module/impl/trait/method), so
//! `expected_cfg` should be `None` or `Some(&[])`.

use itertools::Itertools;
use ploke_core::{ItemKind, NodeId, PackagePath};
use syn_parser::TestIds;
use syn_parser::error::SynParserError;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::visitor::calculate_cfg_hash_bytes;
use syn_parser::parser::{ParsedCodeGraph, nodes::*};
use syn_parser::utils::logging::LOG_TEST_ID_REGEN;

/// Owning scope: an inherent / trait impl block, or a trait definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssocOwner<'a> {
    /// Match exactly one [`ImplNode`] in the target file by byte span.
    Impl { span: (usize, usize) },
    /// Match a [`TraitNode`] by name within the module at [`AssocParanoidArgs::expected_path`].
    Trait { trait_name: &'a str },
}

/// Arguments to regenerate the synthetic [`NodeId`] the same way phase-2 parsing does.
#[derive(Debug, Clone)]
pub struct AssocParanoidArgs<'a> {
    /// Fixture directory name under the fixtures crates root (e.g. `"fixture_nodes"`).
    pub fixture: &'a str,
    /// Source file path relative to the fixture root (e.g. `"src/impls.rs"`).
    pub relative_file_path: &'a str,
    /// Module path segments for the item’s ID context (`current_module_path` in the visitor),
    /// e.g. `&["crate", "impls"]`.
    pub expected_path: &'a [&'a str],
    /// Owning `impl` or `trait` block.
    pub owner: AssocOwner<'a>,
    /// Name of the item (`ident` in `NodeId::generate_synthetic`).
    pub ident: &'a str,
    /// Optional cfg strings for hashing; Phase 1: `None` or empty (merged cfgs empty).
    pub expected_cfg: Option<&'a [&'a str]>,
}

fn strs_to_strings(strs: &[&str]) -> Vec<String> {
    strs.iter().copied().map(String::from).collect()
}

fn find_impl_by_span_checked<'a, G: GraphAccess + ?Sized>(
    graph: &'a G,
    span: (usize, usize),
) -> Result<&'a ImplNode, SynParserError> {
    let matches: Vec<&ImplNode> = graph
        .impls()
        .iter()
        .filter(|imp| imp.span == span)
        .collect();
    match matches.as_slice() {
        [] => Err(SynParserError::InternalState(format!(
            "No ImplNode with span {span:?}"
        ))),
        [one] => Ok(*one),
        many => Err(SynParserError::InternalState(format!(
            "Expected exactly one ImplNode with span {span:?}, found {}",
            many.len()
        ))),
    }
}

fn find_trait_in_module_by_name_checked<'a, G: GraphAccess + ?Sized>(
    graph: &'a G,
    module_path: &[String],
    trait_name: &str,
) -> Result<&'a TraitNode, SynParserError> {
    let module = graph.find_module_by_path_checked(module_path)?;
    let matches: Vec<&TraitNode> = graph
        .traits()
        .iter()
        .filter(|t| t.name == trait_name && graph.module_contains_node(module.id, t.id.into()))
        .collect();
    match matches.as_slice() {
        [] => Err(SynParserError::InternalState(format!(
            "No TraitNode named {:?} in module path [{}]",
            trait_name,
            module_path.join("::")
        ))),
        [one] => Ok(*one),
        many => Err(SynParserError::InternalState(format!(
            "Expected exactly one TraitNode named {:?} in module path [{}], found {}",
            trait_name,
            module_path.join("::"),
            many.len()
        ))),
    }
}

impl AssocParanoidArgs<'_> {
    /// Regenerates the synthetic ID with the owning impl or trait as scope, and the same `relative_path` / cfg inputs as
    /// [`crate::ParanoidArgs::generate_pid`]. `kind` is `Method`, `AssocConst` or `AssocType`.
    pub fn generate_id(
        &self,
        kind: ItemKind,
        parsed_graphs: &[ParsedCodeGraph],
    ) -> Result<AssociatedItemNodeId, SynParserError> {
        let fixture_root = ploke_common::fixtures_crates_dir().join(self.fixture);
        let target_file_path = fixture_root.join(self.relative_file_path);
        let target_data = parsed_graphs
            .iter()
            .find(|data| data.file_path == target_file_path)
            .unwrap_or_else(|| {
                panic!(
                    "ParsedCodeGraph for '{}' not found in results",
                    target_file_path.display()
                )
            });

        let exp_path_string: Vec<String> = self
            .expected_path
            .iter()
            .copied()
            .map(|s| s.to_string())
            .collect_vec();

        let cfgs_bytes_option: Option<Vec<u8>> = self
            .expected_cfg
            .filter(|cfgs_slice| !cfgs_slice.is_empty())
            .and_then(|cfgs_slice| calculate_cfg_hash_bytes(&strs_to_strings(cfgs_slice)));
        let actual_cfg_bytes_for_id_gen = cfgs_bytes_option.as_deref();

        // The parser only makes synthetic IDs.
        let owner = self.find_owner(target_data)?;
        let parent_scope_id = Some(NodeId::Synthetic(owner.uuid()));

        if log::log_enabled!(target: LOG_TEST_ID_REGEN, log::Level::Debug) {
            log::debug!(target: LOG_TEST_ID_REGEN, "AssocParanoidArgs::generate_id");
            log::debug!(target: LOG_TEST_ID_REGEN,
                "  Inputs for {} ({:?}):\n    crate_namespace: {}\n    file_path: {:?}\n    relative_path: {:?}\n    item_name: {}\n    item_kind: {:?}\n    parent_scope_id: {:?}\n    cfg_bytes: {:?}\n    owner: {:?}",
                self.ident,
                kind,
                target_data.crate_namespace,
                &target_file_path,
                &exp_path_string,
                self.ident,
                kind,
                parent_scope_id,
                actual_cfg_bytes_for_id_gen,
                self.owner,
            );
        }

        let generated_id = NodeId::generate_synthetic(
            target_data.crate_namespace,
            &PackagePath::new(&fixture_root, &target_file_path).expect("a path in the fixture"),
            &exp_path_string,
            self.ident,
            kind,
            parent_scope_id,
            actual_cfg_bytes_for_id_gen,
        );

        Ok(match kind {
            ItemKind::Method => MethodNodeId::new_test(generated_id).into(),
            ItemKind::AssocConst => AssocConstNodeId::new_test(generated_id).into(),
            ItemKind::AssocType => AssocTypeNodeId::new_test(generated_id).into(),
            _ => panic!("{kind:?} is no kind of associated item"),
        })
    }

    /// The `impl` or `trait` that the item belongs to.
    pub fn find_owner(&self, graph: &ParsedCodeGraph) -> Result<AnyNodeId, SynParserError> {
        match self.owner {
            AssocOwner::Impl { span } => Ok(find_impl_by_span_checked(graph, span)?.id().into()),
            AssocOwner::Trait { trait_name } => {
                let path = strs_to_strings(self.expected_path);
                let owner = find_trait_in_module_by_name_checked(graph, &path, trait_name)?;
                Ok(owner.trait_id().into())
            }
        }
    }
}

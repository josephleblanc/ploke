//! In which module each item stands, and which traits are in scope there.

use std::collections::HashMap;

use super::lower::internal;
use crate::{
    error::SynParserError,
    parser::{
        nodes::{AnyNodeId, InitializerId, ModuleNodeId, PrimaryNodeId},
        relations::SyntacticRelation,
        types::VisibilityKind,
    },
    resolve::{
        module_tree::ModuleTree, type_resolution_v2::TypeRelationResolver,
        unresolved::traits_here::TraitsHere,
    },
};

/// A module, or the block of a const or static in it.
type Scope = (ModuleNodeId, Option<InitializerId>);

#[derive(Default)]
pub(super) struct Scopes<'a> {
    /// The target, and the library if that is another one.
    pub(super) trees: Vec<&'a ModuleTree>,
    homes: HashMap<AnyNodeId, Scope>,
    traits: HashMap<Scope, TraitsHere>,
}

impl<'a> Scopes<'a> {
    pub(super) fn add(
        &mut self,
        tree: &'a ModuleTree,
        resolver: &TypeRelationResolver<'_>,
    ) -> Result<(), SynParserError> {
        self.trees.push(tree);
        for id in tree.modules().keys() {
            let scope = (*id, None);
            if let std::collections::hash_map::Entry::Vacant(traits) = self.traits.entry(scope) {
                traits.insert(resolver.traits_in(*id)?);
                self.homes.insert((*id).into(), scope);
            }
        }
        for relation in tree.tree_relations() {
            let SyntacticRelation::Contains { source, target } = relation.rel() else {
                continue;
            };
            if matches!(target, PrimaryNodeId::Module(_)) {
                continue;
            }
            let block = tree.initializer_of(*target);
            let scope = (*source, block);
            if block.is_some() && !self.traits.contains_key(&scope) {
                self.traits.insert(scope, resolver.traits_around(*target, *source)?);
            }
            self.homes.entry((*target).into()).or_insert(scope);
        }
        Ok(())
    }

    /// The module of an item, and the traits in scope there. For a module, those inside of it.
    pub(super) fn of(&self, item: AnyNodeId) -> Result<(ModuleNodeId, &TraitsHere), SynParserError> {
        let scope = self.homes.get(&item);
        let scope = scope.ok_or_else(|| internal(format!("{item} is in no module")))?;
        Ok((scope.0, &self.traits[scope]))
    }

    /// Whether code in `user` may name something in `home` with this visibility.
    pub(super) fn is_visible(
        &self,
        visibility: &VisibilityKind,
        home: ModuleNodeId,
        user: ModuleNodeId,
    ) -> Result<bool, SynParserError> {
        let mut trees = self.trees.iter();
        let has = |tree: &&&ModuleTree, id: &ModuleNodeId| tree.modules().contains_key(id);
        let tree = trees.find(|tree| has(tree, &home) && has(tree, &user));
        Ok(match tree {
            Some(tree) => tree.is_in_scope(visibility, home, user)?,
            // Another target sees only what is `pub`.
            None => *visibility == VisibilityKind::Public,
        })
    }
}

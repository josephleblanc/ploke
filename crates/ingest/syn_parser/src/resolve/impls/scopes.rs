//! In which module each item stands, and which traits are in scope there.

use std::collections::HashMap;
use std::sync::Arc;

use cargo_toml::Edition;

use super::{Others, lower::internal};
use crate::{
    error::SynParserError,
    parser::{
        nodes::{AnyNodeId, ImportNodeId, InitializerId, ModuleNodeId, PrimaryNodeId, TraitNodeId},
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

/// `here` with the traits of other members of the workspace among its own.
fn with_others(here: &TraitsHere, others: &Others<'_, '_>) -> TraitsHere {
    let mut found = TraitsHere {
        own: here.own.clone(),
        ..TraitsHere::default()
    };
    for (id, path) in &here.outside {
        if !others.can_be(AnyNodeId::from(*id).uuid(), path, &[]) {
            continue;
        }
        match others.target(AnyNodeId::from(*id).uuid()) {
            Some(items) => {
                let traits = items
                    .iter()
                    .filter_map(|item| TraitNodeId::try_from(*item).ok());
                found.own.extend(traits);
            }
            None => found.outside.push((*id, path.clone())),
        }
    }
    for (id, path) in &here.globs {
        let items = others
            .target(AnyNodeId::from(*id).uuid())
            .unwrap_or_default();
        let modules = items
            .iter()
            .filter_map(|item| ModuleNodeId::try_from(*item).ok());
        let mut is_known = false;
        for module in modules {
            is_known = true;
            others.add_traits_of(module, *id, &mut found);
        }
        if !is_known {
            found.globs.push((*id, path.clone()));
        }
    }
    found
}

/// Those of one target, or of a target and the library of its package.
#[derive(Default)]
pub(super) struct ScopeTables<'a> {
    /// The target, and the library if that is another one.
    pub(super) trees: Vec<&'a ModuleTree>,
    homes: HashMap<AnyNodeId, Scope>,
    traits: HashMap<Scope, TraitsHere>,
}

/// Those of all packages that are asked about, in the order of `Links::parts`.
pub(super) struct Scopes<'a> {
    pub(super) parts: Vec<Arc<ScopeTables<'a>>>,
}

impl<'a> ScopeTables<'a> {
    pub(super) fn read(
        tree: &'a ModuleTree,
        resolver: &TypeRelationResolver<'_>,
    ) -> Result<Self, SynParserError> {
        let mut scopes = Self::default();
        scopes.trees.push(tree);
        for id in tree.modules().keys() {
            let scope = (*id, None);
            scopes.traits.insert(scope, resolver.traits_in(*id)?);
            scopes.homes.insert((*id).into(), scope);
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
            if block.is_some() && !scopes.traits.contains_key(&scope) {
                let traits = resolver.traits_around(*target, *source)?;
                scopes.traits.insert(scope, traits);
            }
            scopes.homes.entry((*target).into()).or_insert(scope);
        }
        Ok(scopes)
    }

    /// Adds those of another target. An item that is in both keeps its place.
    pub(super) fn add(&mut self, other: &Self, others: &Others<'_, '_>) {
        self.trees.extend(&other.trees);
        for (item, scope) in &other.homes {
            self.homes.entry(*item).or_insert(*scope);
        }
        for (scope, traits) in &other.traits {
            let own = self.traits.entry(*scope);
            own.or_insert_with(|| with_others(traits, others));
        }
    }

    /// The names from other packages that can be those of traits, by the import that has them.
    pub(super) fn names_outside(&self) -> impl Iterator<Item = (ImportNodeId, &Vec<String>)> {
        let all = self.traits.values();
        let all = all.flat_map(|here| here.outside.iter().chain(&here.globs));
        all.map(|(id, path)| (*id, path))
    }
}

impl<'a> Scopes<'a> {
    fn trees(&self) -> impl Iterator<Item = &'a ModuleTree> {
        self.parts
            .iter()
            .flat_map(|part| part.trees.iter().copied())
    }

    fn traits_at(&self, scope: &Scope) -> Option<&TraitsHere> {
        self.parts.iter().find_map(|part| part.traits.get(scope))
    }

    /// The target that is asked about.
    fn target(&self) -> &'a ModuleTree {
        self.parts[0].trees[0]
    }

    /// The edition of the target.
    pub(super) fn edition(&self) -> Edition {
        self.target().edition()
    }

    /// Whether the target has `#![feature(name)]`.
    pub(super) fn has_feature(&self, name: &str) -> bool {
        let tree = self.target();
        let root = tree.modules().get(&tree.root());
        let attributes = root.and_then(|root| root.file_attrs()).unwrap_or_default();
        attributes.iter().any(|own| {
            let mut args = own.args.iter();
            own.name == "feature" && args.any(|arg| arg == name)
        })
    }

    /// The module of an item, and the traits in scope there. For a module, those inside of it.
    pub(super) fn of(
        &self,
        item: AnyNodeId,
    ) -> Result<(ModuleNodeId, &TraitsHere), SynParserError> {
        let scope = self.parts.iter().find_map(|part| part.homes.get(&item));
        let scope = scope.ok_or_else(|| internal(format!("{item} is in no module")))?;
        let traits = self.traits_at(scope);
        let traits =
            traits.ok_or_else(|| internal(format!("no traits are known around {item}")))?;
        Ok((scope.0, traits))
    }

    /// The same inside of the block that is the value of a const or static.
    pub(super) fn inside(
        &self,
        id: InitializerId,
    ) -> Result<(ModuleNodeId, &TraitsHere), SynParserError> {
        let (module, around) = self.of(PrimaryNodeId::from(id).into())?;
        // Without items in the block, the traits are those around it.
        let own = self.traits_at(&(module, Some(id)));
        Ok((module, own.unwrap_or(around)))
    }

    /// Whether code in `user` may name something in `home` with this visibility.
    pub(super) fn is_visible(
        &self,
        visibility: &VisibilityKind,
        home: ModuleNodeId,
        user: ModuleNodeId,
    ) -> Result<bool, SynParserError> {
        let mut trees = self.trees();
        let has = |tree: &&ModuleTree, id: &ModuleNodeId| tree.modules().contains_key(id);
        let tree = trees.find(|tree| has(tree, &home) && has(tree, &user));
        Ok(match tree {
            Some(tree) => tree.is_in_scope(visibility, home, user)?,
            // Another target sees only what is `pub`.
            None => *visibility == VisibilityKind::Public,
        })
    }
}

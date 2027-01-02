//! In which module each item stands, and which traits are in scope there.

use std::collections::HashMap;

use cargo_toml::Edition;

use super::{Others, lower::internal};
use crate::{
    error::SynParserError,
    parser::{
        bodies::BlockKey,
        nodes::{AnyNodeId, ImportNodeId, InitializerId, ModuleNodeId, PrimaryNodeId, TraitNodeId},
        relations::SyntacticRelation,
        types::VisibilityKind,
    },
    resolve::{
        module_tree::ModuleTree, type_resolution_v2::TypeRelationResolver,
        unresolved::traits_here::TraitsHere,
    },
};

/// A module, or a block in code there.
type Scope = (ModuleNodeId, Option<BlockKey>);

/// `here` with the traits of other members of the workspace among its own.
fn with_others(here: &TraitsHere, others: &Others<'_, '_>) -> TraitsHere {
    let (known, own) = others.known;
    let path_here = |path: &[String]| known.path_here(own, path);
    let more = |some: &Option<Box<TraitsHere>>| {
        let some = some.as_ref();
        some.map(|some| Box::new(with_others(some, others)))
    };
    let mut found = TraitsHere {
        own: here.own.clone(),
        outside: Vec::new(),
        globs: Vec::new(),
        in_one: more(&here.in_one),
        perhaps: more(&here.perhaps),
    };
    for (id, path) in &here.outside {
        let uuid = id.map(|id| AnyNodeId::from(id).uuid());
        if uuid.is_some_and(|id| !others.can_be(id, path, &[])) {
            continue;
        }
        match uuid.and_then(|id| others.target(id)) {
            Some(items) => {
                let traits = items
                    .iter()
                    .filter_map(|item| TraitNodeId::try_from(*item).ok());
                found.own.extend(traits);
            }
            None => found.outside.push((*id, path_here(path))),
        }
    }
    for (id, glob) in &here.globs {
        let uuid = id.map(|id| AnyNodeId::from(id).uuid());
        let items = uuid.and_then(|id| others.target(id)).unwrap_or_default();
        let modules = items
            .iter()
            .filter_map(|item| ModuleNodeId::try_from(*item).ok());
        let mut is_known = false;
        for module in modules {
            is_known = true;
            others.add_traits_of(module, (*id, glob), &mut found);
        }
        if !is_known {
            let mut glob = glob.clone();
            glob.set_names(&path_here);
            found.globs.push((*id, glob));
        }
    }
    found
}

#[derive(Default)]
pub(super) struct Scopes<'a> {
    /// The target, and the library if that is another one.
    pub(super) trees: Vec<&'a ModuleTree>,
    homes: HashMap<AnyNodeId, Scope>,
    traits: HashMap<Scope, TraitsHere>,
}

impl<'a> Scopes<'a> {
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
            let block = tree.block_of(*target);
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

    /// The edition of the target.
    pub(super) fn edition(&self) -> Edition {
        self.trees[0].edition()
    }

    /// Whether the target has `#![feature(name)]`.
    pub(super) fn has_feature(&self, name: &str) -> bool {
        let tree = self.trees[0];
        let root = tree.modules().get(&tree.root());
        let attributes = root.and_then(|root| root.file_attrs()).unwrap_or_default();
        attributes.iter().any(|own| {
            let mut args = own.args.iter();
            own.name == "feature" && args.any(|arg| arg == name)
        })
    }

    /// The names from other packages that can be those of traits, by the import that has them.
    pub(super) fn names_outside(&self) -> impl Iterator<Item = (ImportNodeId, &Vec<String>)> {
        let all = self.traits.values();
        let all = all.flat_map(|here| {
            let more = here.in_one.as_deref().into_iter();
            std::iter::once(here)
                .chain(more)
                .chain(here.perhaps.as_deref())
        });
        all.flat_map(|here| {
            let globs = here.globs.iter().map(|(id, glob)| (*id, &glob.path));
            let outside = here.outside.iter().map(|(id, path)| (*id, path));
            let all = outside.chain(globs);
            all.filter_map(|(id, path)| Some((id?, path)))
        })
    }

    /// The module of an item, and the traits in scope there. For a module, those inside of it.
    pub(super) fn of(
        &self,
        item: AnyNodeId,
    ) -> Result<(ModuleNodeId, &TraitsHere), SynParserError> {
        let scope = self.homes.get(&item);
        let scope = scope.ok_or_else(|| internal(format!("{item} is in no module")))?;
        Ok((scope.0, &self.traits[scope]))
    }

    /// The same inside of the block that is the value of a const or static.
    pub(super) fn inside(
        &self,
        id: InitializerId,
    ) -> Result<(ModuleNodeId, &TraitsHere), SynParserError> {
        let (module, around) = self.of(PrimaryNodeId::from(id).into())?;
        // Without items in the block, the traits are those around it.
        let own = self.traits.get(&(module, Some(id.into())));
        Ok((module, own.unwrap_or(around)))
    }

    /// See [`ModuleTree::code_around`].
    pub(super) fn code_around(&self, item: AnyNodeId) -> Vec<AnyNodeId> {
        let is_in_code = self
            .homes
            .get(&item)
            .is_some_and(|(_, block)| block.is_some());
        let Some(item) = PrimaryNodeId::try_from(item).ok().filter(|_| is_in_code) else {
            return Vec::new();
        };
        let mut all = self.trees.iter().map(|tree| tree.code_around(item));
        all.find(|around| !around.is_empty()).unwrap_or_default()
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

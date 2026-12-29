//! What is around an item. Stored with the item, since a link can only be looked up from its source.

use std::collections::HashMap;

use cozo::DataValue;
use syn_parser::parser::nodes::{ModuleNodeId, PrimaryNodeId};
use syn_parser::parser::relations::SyntacticRelation;

use crate::error::TransformError;

/// The module around each item, and the `mod` lines that lead to each file.
#[derive(Default)]
pub(super) struct Parents {
    module_of: HashMap<PrimaryNodeId, ModuleNodeId>,
    lines_of: HashMap<ModuleNodeId, Vec<ModuleNodeId>>,
}

impl Parents {
    pub fn new<'a>(
        relations: impl IntoIterator<Item = &'a SyntacticRelation>,
    ) -> Result<Self, TransformError> {
        let mut parents = Self::default();
        for relation in relations {
            match *relation {
                SyntacticRelation::Contains { source, target } => {
                    let earlier = parents.module_of.insert(target, source);
                    if earlier.is_some_and(|earlier| earlier != source) {
                        return Err(TransformError::ItemInTwoModules(target.to_string()));
                    }
                }
                SyntacticRelation::ResolvesToDefinition { source, target }
                | SyntacticRelation::CustomPath { source, target } => {
                    parents.lines_of.entry(target).or_default().push(source);
                }
                _ => {}
            }
        }
        for lines in parents.lines_of.values_mut() {
            lines.sort_unstable();
            lines.dedup();
        }
        Ok(parents)
    }

    /// The value of `module_id` for an item. Each has a module around it, but for the module of a file.
    pub fn module_of(&self, item: PrimaryNodeId) -> Result<DataValue, TransformError> {
        let module = self.module_of.get(&item);
        let module = module.ok_or_else(|| TransformError::ItemOutsideModules(item.to_string()))?;
        Ok((*module).into())
    }

    /// The value of `declared_by` for the module of a file: the `mod` lines that lead to it. A crate root has none.
    pub fn lines_of(&self, file: ModuleNodeId) -> DataValue {
        let lines = self.lines_of.get(&file).into_iter().flatten();
        DataValue::List(lines.map(|line| (*line).into()).collect())
    }
}

#[cfg(test)]
mod tests {
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    use super::*;

    #[test]
    fn an_item_must_be_in_exactly_one_module() {
        let graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(graphs).expect("one graph");
        let relations = &merged.graph.relations;
        let contains =
            |relation: &&SyntacticRelation| matches!(relation, SyntacticRelation::Contains { .. });
        let found = relations.iter().find(contains).expect("an item");
        let SyntacticRelation::Contains { source, target } = *found else {
            unreachable!("found by its kind")
        };
        let parents = Parents::new(relations).expect("each item is in one module");
        assert_eq!(
            parents.module_of(target).expect("its module"),
            source.into()
        );

        let others = merged.graph.modules.iter().map(|module| module.id);
        let other = others
            .into_iter()
            .find(|id| *id != source)
            .expect("another module");
        let second = SyntacticRelation::Contains {
            source: other,
            target,
        };
        let error = Parents::new(relations.iter().chain([&second])).err();
        assert!(
            matches!(&error, Some(TransformError::ItemInTwoModules(id)) if *id == target.to_string()),
            "{error:?}"
        );
        let error = Parents::default().module_of(target).expect_err("no module");
        assert!(
            matches!(&error, TransformError::ItemOutsideModules(id) if *id == target.to_string()),
            "{error:?}"
        );
    }
}

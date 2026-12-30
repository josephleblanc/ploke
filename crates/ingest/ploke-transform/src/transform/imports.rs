use tracing::instrument;

use crate::schema::primary_nodes_multi::ImportNodeSchema;

use crate::macro_traits::HasAnyNodeId;

use super::*;

#[instrument(skip_all)]
pub(super) fn transform_imports(
    db: &impl PutRow,
    imports: Vec<ImportNode>,
    parents: &Parents,
) -> Result<(), TransformError> {
    for import in imports.into_iter() {
        // let schema = &FUNCTION_NODE_SCHEMA;
        let schema = &ImportNodeSchema::SCHEMA;
        let mut import_params = import.cozo_btree_import();

        let cozo_source_path = DataValue::List(
            import
                .source_path
                .into_iter()
                .map(DataValue::from)
                .collect::<Vec<DataValue>>(),
        );
        let cozo_import_kind = match import.kind {
            ImportKind::ExternCrate(_) => "ExternCrate".to_string(),
            ImportKind::UseStatement(_) => "UseStatement".to_string(),
        };
        let cozo_original_name = import
            .original_name
            .map(|n| n.into())
            .unwrap_or(DataValue::Null);

        import_params.insert(schema.source_path().to_string(), cozo_source_path);
        import_params.insert(schema.import_kind().to_string(), cozo_import_kind.into());
        import_params.insert(schema.original_name().to_string(), cozo_original_name);
        import_params.insert(schema.is_glob().to_string(), import.is_glob.into());

        import_params.insert(
            schema.is_self_import().to_string(),
            import.is_self_import.into(),
        );
        // NOTE: Clone for now, possibly remove this later.
        import_params.insert(
            schema.visible_name().to_string(),
            import.visible_name.clone().into(),
        );

        import_params.insert(
            schema.docstring().to_string(),
            text_or_null(&import.docstring),
        );
        import_params.insert(
            schema.module_id().to_string(),
            parents.module_of(import.id.into())?,
        );
        put_attributes(db, import.id.as_any(), &import.attributes)?;
        db.put_row(schema.relation, import_params)?;
    }

    Ok(())
}

trait CommonFieldsImport
where
    Self: HasAnyNodeId,
{
    fn cozo_id(&self) -> DataValue {
        self.any_id().to_cozo_uuid()
    }
    fn cozo_name(&self) -> DataValue;
    fn cozo_span(&self) -> DataValue;
    fn process_vis(&self) -> (DataValue, Option<DataValue>);
    fn cozo_cfgs(&self) -> DataValue;

    fn cozo_btree_import(&self) -> BTreeMap<String, DataValue>;
}

impl HasAnyNodeId for ImportNode {
    fn any_id(&self) -> AnyNodeId {
        self.id.as_any()
    }
}

impl CommonFieldsImport for ImportNode {
    fn cozo_name(&self) -> DataValue {
        DataValue::from(self.visible_name.as_str())
    }

    fn cozo_span(&self) -> DataValue {
        cozo_span(self.span)
    }

    fn process_vis(&self) -> (DataValue, Option<DataValue>) {
        match &self.kind {
            ImportKind::ExternCrate(visibility_kind)
            | ImportKind::UseStatement(visibility_kind) => {
                let (vis_kind, vis_path) = match visibility_kind {
                    VisibilityKind::Public => (DataValue::from("public".to_string()), None),
                    VisibilityKind::Crate => ("crate".into(), None),
                    VisibilityKind::Restricted(path) => {
                        let list = DataValue::List(
                            path.iter()
                                .map(|p_string| DataValue::from(p_string.to_string()))
                                .collect(),
                        );
                        ("restricted".into(), Some(list))
                    }
                    VisibilityKind::Inherited => ("inherited".into(), None),
                };
                (vis_kind, vis_path)
            }
        }
    }

    fn cozo_cfgs(&self) -> DataValue {
        let cfgs: Vec<DataValue> = self
            .cfgs
            .iter()
            .map(|s| DataValue::from(s.as_str()))
            .collect();
        DataValue::List(cfgs)
    }

    fn cozo_btree_import(&self) -> BTreeMap<String, DataValue> {
        let schema = &ImportNodeSchema::SCHEMA;
        let (vis_kind, vis_path) = self.process_vis();

        BTreeMap::from([
            (schema.name().to_string(), self.cozo_name()),
            (schema.id().to_string(), self.cozo_id()),
            (schema.span().to_string(), self.cozo_span()),
            (schema.vis_kind().to_string(), vis_kind),
            (
                schema.vis_path().to_string(),
                vis_path.unwrap_or(DataValue::Null),
            ),
            (schema.cfgs().to_string(), self.cozo_cfgs()),
        ])
    }
}

#[cfg(test)]
mod tests {

    use std::collections::BTreeMap;

    use cozo::{Db, MemStorage};
    use ploke_test_utils::test_run_phases_and_collect;
    use syn_parser::parser::ParsedCodeGraph;

    use crate::{
        schema::{log_db_result, primary_nodes::ImportNodeSchema},
        transform::{imports::transform_imports, parents::Parents},
    };

    #[test]
    fn test_transform_imports() -> Result<(), Box<dyn std::error::Error>> {
        let _ = env_logger::builder()
            .is_test(true)
            .format_timestamp(None) // Disable timestamps
            .try_init();

        // Setup printable nodes
        let successful_graphs = test_run_phases_and_collect("fixture_nodes");
        let merged = ParsedCodeGraph::merge_new(successful_graphs).expect("Failed to merge graph");

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        crate::schema::secondary_nodes::AttributeNodeSchema::create_and_insert_schema(&db)?;

        pub(crate) fn create_import_schema(
            db: &Db<MemStorage>,
        ) -> Result<(), Box<dyn std::error::Error>> {
            let import_schema = ImportNodeSchema::SCHEMA;

            let db_result = db.run_script(
                &import_schema.script_create(),
                BTreeMap::new(),
                cozo::ScriptMutability::Mutable,
            )?;

            log_db_result(db_result);

            Ok(())
        }
        create_import_schema(&db)?;

        // transform and insert impls into cozo
        let parents = Parents::new(&merged.graph.relations)?;
        transform_imports(&db, merged.graph.use_statements, &parents)?;

        Ok(())
    }
}

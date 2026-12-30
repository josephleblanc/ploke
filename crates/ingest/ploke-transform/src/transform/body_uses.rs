use std::collections::BTreeSet;

use syn_parser::ModuleTree;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::bodies::BodyPlace;
use syn_parser::resolve::type_resolution_v2::bodies::resolve_bodies_of_trees;

use super::*;
use crate::schema::body_uses::{BodyGapSchema, BodyLinkSchema};

fn offset(value: u32) -> DataValue {
    i64::from(value).into()
}

/// A name with a link in one build and none in another has only the link.
pub(super) fn transform_body_uses(
    db: &impl PutRow,
    graph: &ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<(), TransformError> {
    let reports = resolve_bodies_of_trees(graph, trees).map_err(|err| {
        TransformError::Transformation(format!("cannot tell what the code names: {err}"))
    })?;
    let schema = &BodyLinkSchema::SCHEMA;
    let mut linked = BTreeSet::new();
    for link in reports.iter().flat_map(|report| &report.links) {
        let BodyPlace { start, end } = link.place;
        let owner = AnyNodeId::from(link.owner);
        let target = AnyNodeId::from(link.target);
        if !linked.insert((owner, start, Some(target))) {
            continue;
        }
        linked.insert((owner, start, None));
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), owner.to_cozo_uuid()),
            (schema.start().to_string(), offset(start)),
            (schema.target_id().to_string(), target.to_cozo_uuid()),
            (schema.end().to_string(), offset(end)),
            (schema.kind().to_string(), link.kind.as_str().into()),
            (
                schema.owner_kind().to_string(),
                link.owner.kind_str().into(),
            ),
            (
                schema.target_kind().to_string(),
                link.target.kind_str().into(),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    let schema = &BodyGapSchema::SCHEMA;
    for gap in reports.iter().flat_map(|report| &report.gaps) {
        let BodyPlace { start, end } = gap.place;
        let owner = AnyNodeId::from(gap.owner);
        if !linked.insert((owner, start, None)) {
            continue;
        }
        let path = gap.path.iter().map(|name| name.as_str().into()).collect();
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), owner.to_cozo_uuid()),
            (schema.start().to_string(), offset(start)),
            (schema.end().to_string(), offset(end)),
            (schema.kind().to_string(), gap.kind.as_str().into()),
            (schema.owner_kind().to_string(), gap.owner.kind_str().into()),
            (schema.path().to_string(), DataValue::List(path)),
            (schema.cause().to_string(), gap.cause.label().into()),
        ]);
        db.put_row(schema.relation, row)?;
    }
    // Nothing is known about such code, and without a row it would look as if it named nothing
    let unread = reports.iter().flat_map(|report| &report.unread);
    for owner in unread.collect::<BTreeSet<_>>() {
        let row = BTreeMap::from([
            (
                schema.owner_id().to_string(),
                AnyNodeId::from(*owner).to_cozo_uuid(),
            ),
            (schema.start().to_string(), offset(0)),
            (schema.end().to_string(), offset(0)),
            (schema.kind().to_string(), "Body".into()),
            (schema.owner_kind().to_string(), owner.kind_str().into()),
            (schema.path().to_string(), DataValue::List(Vec::new())),
            (schema.cause().to_string(), "unread code".into()),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

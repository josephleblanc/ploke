use std::collections::BTreeSet;

use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use syn_parser::resolve::type_resolution_v2::bodies::{BodyCause, BodyLink, BodyReport};
use syn_parser::resolve::unresolved::Cause;

use super::*;
use crate::schema::body_uses::{BodyGapSchema, BodyLinkSchema};

/// What the code of one owner names without a link.
#[derive(Default)]
struct Gaps<'g> {
    methods: BTreeSet<&'g str>,
    macros: BTreeSet<String>,
    outside: BTreeSet<&'g [String]>,
    others: BTreeSet<(&'static str, &'g [String])>,
}

fn names<'n>(names: impl IntoIterator<Item = &'n str>) -> DataValue {
    DataValue::List(names.into_iter().map(DataValue::from).collect())
}

fn list(values: impl IntoIterator<Item = DataValue>) -> DataValue {
    DataValue::List(values.into_iter().collect())
}

pub(super) fn transform_body_uses(
    db: &impl PutRow,
    reports: Vec<BodyReport>,
) -> Result<(), TransformError> {
    for report in reports {
        transform_links(db, report.owner, &report.links)?;
        transform_gaps(db, &report)?;
    }
    Ok(())
}

fn transform_links(
    db: &impl PutRow,
    owner: BodyOwnerId,
    links: &[BodyLink],
) -> Result<(), TransformError> {
    let mut items: BTreeMap<_, Vec<BodyPlace>> = BTreeMap::new();
    for link in links {
        let places = items.entry((link.target, link.kind.as_str())).or_default();
        places.push(link.place);
    }
    let schema = &BodyLinkSchema::SCHEMA;
    for ((target, kind), mut places) in items {
        places.sort_unstable();
        let place = |place: BodyPlace| {
            let ends = [place.start, place.end];
            list(ends.map(|byte| i64::from(byte).into()))
        };
        let row = BTreeMap::from([
            (
                schema.owner_id().to_string(),
                AnyNodeId::from(owner).to_cozo_uuid(),
            ),
            (
                schema.target_id().to_string(),
                AnyNodeId::from(target).to_cozo_uuid(),
            ),
            (schema.kind().to_string(), kind.into()),
            (schema.owner_kind().to_string(), owner.kind_str().into()),
            (schema.target_kind().to_string(), target.kind_str().into()),
            (
                schema.places().to_string(),
                list(places.into_iter().map(place)),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn transform_gaps(db: &impl PutRow, report: &BodyReport) -> Result<(), TransformError> {
    if report.gaps.is_empty() && !report.is_unread {
        return Ok(());
    }
    let mut known = Gaps::default();
    for gap in &report.gaps {
        match (gap.kind, &gap.cause) {
            (UseKind::MethodCall, _) => known.methods.extend(gap.path.iter().map(String::as_str)),
            (_, BodyCause::MacroCall) => {
                known.macros.insert(gap.path.join("::"));
            }
            (_, BodyCause::Name(Cause::OtherCrate(_))) => {
                known.outside.insert(gap.path);
            }
            (_, cause) => {
                known.others.insert((cause.label(), gap.path));
            }
        }
    }
    // Nothing is known about such code, and without a row it would look as if it named nothing
    if report.is_unread {
        known.others.insert(("unread code", &[]));
    }
    let schema = &BodyGapSchema::SCHEMA;
    let path = |path: &[String]| names(path.iter().map(String::as_str));
    let others = known.others.into_iter().map(|(cause, path)| {
        let path = path.iter().map(String::as_str);
        names([cause].into_iter().chain(path))
    });
    let row = BTreeMap::from([
        (
            schema.owner_id().to_string(),
            AnyNodeId::from(report.owner).to_cozo_uuid(),
        ),
        (
            schema.owner_kind().to_string(),
            report.owner.kind_str().into(),
        ),
        (schema.methods().to_string(), names(known.methods)),
        (
            schema.macros().to_string(),
            names(known.macros.iter().map(String::as_str)),
        ),
        (
            schema.outside().to_string(),
            list(known.outside.into_iter().map(path)),
        ),
        (schema.others().to_string(), list(others)),
    ]);
    db.put_row(schema.relation, row)?;
    Ok(())
}

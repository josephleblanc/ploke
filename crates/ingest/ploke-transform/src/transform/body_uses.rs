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
    outside: BTreeSet<String>,
    others: BTreeSet<(&'static str, String)>,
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
        let row = [
            (schema.owner_id(), AnyNodeId::from(owner).to_cozo_uuid()),
            (schema.target_id(), AnyNodeId::from(target).to_cozo_uuid()),
            (schema.kind(), kind.into()),
            (schema.owner_kind(), owner.kind_str().into()),
            (schema.target_kind(), target.kind_str().into()),
            (schema.places(), list(places.into_iter().map(place))),
        ];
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
                known.outside.insert(gap.path.join("::"));
            }
            (_, cause) => {
                known.others.insert((cause.label(), gap.path.join("::")));
            }
        }
    }
    // Nothing is known about such code, and without a row it would look as if it named nothing
    if report.is_unread {
        known.others.insert(("unread code", String::new()));
    }
    let schema = &BodyGapSchema::SCHEMA;
    let others = known.others.iter();
    let others = others.map(|(cause, path)| names([*cause, path]));
    let row = [
        (
            schema.owner_id(),
            AnyNodeId::from(report.owner).to_cozo_uuid(),
        ),
        (schema.owner_kind(), report.owner.kind_str().into()),
        (schema.methods(), names(known.methods)),
        (
            schema.macros(),
            names(known.macros.iter().map(String::as_str)),
        ),
        (schema.outside(), names(known.outside.iter().map(String::as_str))),
        (schema.others(), list(others)),
    ];
    db.put_row(schema.relation, row)?;
    Ok(())
}

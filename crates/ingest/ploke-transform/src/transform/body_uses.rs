use std::collections::BTreeSet;

use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyLink, BodyReport, BodyTargetId, CodeReport, Member,
};
use syn_parser::resolve::unresolved::outside::{ExportTo, Exports};
use syn_parser::resolve::unresolved::{Cause, Importable};

use super::*;
use crate::schema::body_uses::{
    BodyGapSchema, BodyLinkSchema, BodyOutsideSchema, ExportedMemberSchema, TARGET_TABLES,
};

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

fn cozo_places(mut places: Vec<BodyPlace>) -> DataValue {
    places.sort_unstable();
    list(places.into_iter().map(|place| {
        let ends = [place.start, place.end];
        list(ends.map(|byte| i64::from(byte).into()))
    }))
}

/// `exports` are the names of the library that others can use.
pub(super) fn transform_code(
    db: &impl PutRow,
    code: CodeReport,
    exports: Option<&Exports>,
) -> Result<(), TransformError> {
    transform_members(db, code.members, exports)?;
    for report in code.bodies {
        transform_outside(db, &report)?;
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
    for ((target, kind), places) in items {
        let row = [
            (schema.owner_id(), AnyNodeId::from(owner).to_cozo_uuid()),
            (schema.target_id(), AnyNodeId::from(target).to_cozo_uuid()),
            (schema.kind(), kind.into()),
            (schema.owner_kind(), owner.kind_str().into()),
            (schema.target_kind(), target.kind_str().into()),
            (schema.places(), cozo_places(places)),
        ];
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

/// Each row of `body_outside` is linked when packages are linked, and has a gap there if that fails.
fn transform_outside(db: &impl PutRow, report: &BodyReport) -> Result<(), TransformError> {
    let mut names: BTreeMap<_, Vec<BodyPlace>> = BTreeMap::new();
    for gap in &report.gaps {
        if let BodyCause::Dependency(paths) = &gap.cause {
            let places = names.entry((gap.kind.as_str(), paths)).or_default();
            places.push(gap.place);
        }
    }
    let schema = &BodyOutsideSchema::SCHEMA;
    for (position, ((kind, paths), places)) in names.into_iter().enumerate() {
        let owner = AnyNodeId::from(report.owner).to_cozo_uuid();
        let paths = paths.iter();
        let paths = paths.map(|path| self::names(path.iter().map(String::as_str)));
        let row = [
            (schema.owner_id(), owner),
            (schema.position(), (position as i64).into()),
            (schema.owner_kind(), report.owner.kind_str().into()),
            (schema.kind(), kind.into()),
            (schema.paths(), list(paths)),
            (schema.places(), cozo_places(places)),
        ];
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn table_of(target: BodyTargetId) -> &'static str {
    let mut tables = TARGET_TABLES.iter();
    let table = tables.find(|(_, kind)| *kind == target.kind_str());
    table.expect("each kind has a table").0
}

/// Only of types and traits that others can name.
fn transform_members(
    db: &impl PutRow,
    members: Vec<Member>,
    exports: Option<&Exports>,
) -> Result<(), TransformError> {
    let offered = exports.into_iter().flat_map(|exports| &exports.names);
    let offered = offered.filter_map(|export| match &export.to {
        ExportTo::Type(Importable::Item(id)) => Some(*id),
        _ => None,
    });
    let offered: BTreeSet<PrimaryNodeId> = offered.collect();
    let schema = &ExportedMemberSchema::SCHEMA;
    let mut last = None;
    let mut position = 0;
    for member in members {
        if !offered.contains(&member.of) {
            continue;
        }
        let key = Some((member.of, member.name.clone()));
        position = if key == last { position + 1 } else { 0 };
        last = key;
        let row = [
            (schema.owner_id(), member.of.as_any().to_cozo_uuid()),
            (schema.name(), member.name.into()),
            (schema.position(), position.into()),
            (
                schema.item_id(),
                AnyNodeId::from(member.target).to_cozo_uuid(),
            ),
            (schema.item_table(), table_of(member.target).into()),
        ];
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn transform_gaps(db: &impl PutRow, report: &BodyReport) -> Result<(), TransformError> {
    let is_here = |cause: &BodyCause| !matches!(cause, BodyCause::Dependency(_));
    if !report.gaps.iter().any(|gap| is_here(&gap.cause)) && !report.is_unread {
        return Ok(());
    }
    let mut known = Gaps::default();
    for gap in &report.gaps {
        match (gap.kind, &gap.cause) {
            // These have rows in `body_outside`
            (_, BodyCause::Dependency(_)) => {}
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
        (
            schema.outside(),
            names(known.outside.iter().map(String::as_str)),
        ),
        (schema.others(), list(others)),
    ];
    db.put_row(schema.relation, row)?;
    Ok(())
}

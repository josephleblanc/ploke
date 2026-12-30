use std::collections::BTreeSet;

use ploke_core::Answer;
use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use syn_parser::parser::code::Root;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyReport, BodyTargetId, CodeReport, CodeUse, How, Lead, LeadTo, Member,
};
use syn_parser::resolve::unresolved::Importable;
use syn_parser::resolve::unresolved::outside::{ExportTo, Exports, OutsidePath};

use super::*;
use crate::schema::body_uses::{
    BodyGapSchema, BodyLinkSchema, BodyOutsideSchema, ExportedMemberSchema, TARGET_TABLES,
};

/// What the code of one owner names without a link.
#[derive(Default)]
struct Gaps<'g> {
    methods: BTreeSet<&'g str>,
    macros: BTreeSet<String>,
    others: BTreeSet<(&'static str, String)>,
}

impl Gaps<'_> {
    fn is_empty(&self) -> bool {
        self.methods.is_empty() && self.macros.is_empty() && self.others.is_empty()
    }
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
    for report in &code.bodies {
        let mut sorted = Sorted::default();
        report.uses.iter().for_each(|one| sorted.add(one));
        transform_outside(db, report.owner, &sorted.outside)?;
        transform_links(db, report.owner, &sorted.links)?;
        transform_gaps(db, report, sorted.gaps)?;
    }
    Ok(())
}

/// The uses of one owner, by the table that they go to.
#[derive(Default)]
struct Sorted<'g> {
    links: Vec<(BodyPlace, &'static str, BodyTargetId)>,
    outside: BTreeMap<(&'static str, Vec<&'g OutsidePath>), Vec<BodyPlace>>,
    gaps: Gaps<'g>,
}

impl<'g> Sorted<'g> {
    fn add(&mut self, one: &'g CodeUse<'g>) {
        // Not in the tables yet
        if let UseKind::Type | UseKind::Operator = one.kind {
            return;
        }
        let (found, gaps) = match &one.leads {
            Answer::All(found) => (found, &[][..]),
            Answer::AtLeast(more) => (&more.found, more.gaps()),
        };
        let kind = one.kind.as_str();
        let path = one.path.join("::");
        let mut add_gap = |cause: &'static str| match (one.kind, cause) {
            (UseKind::MethodCall, _) => self.gaps.methods.extend(&one.path),
            (UseKind::MacroCall, _) => {
                self.gaps.macros.insert(path.clone());
            }
            _ => {
                self.gaps.others.insert((cause, path.clone()));
            }
        };
        for Lead { how, to } in found {
            match to {
                LeadTo::Item(id) => self.links.push((one.place, kind, *id)),
                LeadTo::Outside(path) => {
                    let places = self.outside.entry((kind, vec![path])).or_default();
                    places.push(one.place);
                }
                LeadTo::Foreign(_) => add_gap("foreign"),
                // What it does is among the uses of the owner.
                LeadTo::InCode | LeadTo::Std(_) => {}
            }
            if *how == How::AnyImpl {
                add_gap("any impl");
            }
        }
        gaps.iter().for_each(|gap| add_gap(gap.label()));
    }
}

fn transform_links(
    db: &impl PutRow,
    owner: BodyOwnerId,
    links: &[(BodyPlace, &'static str, BodyTargetId)],
) -> Result<(), TransformError> {
    let mut items: BTreeMap<_, Vec<BodyPlace>> = BTreeMap::new();
    for (place, kind, target) in links {
        items.entry((*target, *kind)).or_default().push(*place);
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

/// They are linked when packages are linked, and have a gap there if that fails.
fn transform_outside(
    db: &impl PutRow,
    owner: BodyOwnerId,
    found: &BTreeMap<(&'static str, Vec<&OutsidePath>), Vec<BodyPlace>>,
) -> Result<(), TransformError> {
    if found.is_empty() {
        return Ok(());
    }
    let found = found.iter().map(|((kind, paths), places)| {
        let paths = paths.iter();
        let paths = paths.map(|path| names(path.iter().map(String::as_str)));
        list([(*kind).into(), list(paths), cozo_places(places.clone())])
    });
    let schema = &BodyOutsideSchema::SCHEMA;
    let row = [
        (schema.owner_id(), AnyNodeId::from(owner).to_cozo_uuid()),
        (schema.owner_kind(), owner.kind_str().into()),
        (schema.names(), list(found)),
    ];
    db.put_row(schema.relation, row)?;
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

fn transform_gaps(
    db: &impl PutRow,
    report: &BodyReport,
    mut known: Gaps,
) -> Result<(), TransformError> {
    // Nothing is known about such code, and without a row it would look as if it named nothing
    if report.code.root == Root::Unread {
        known.others.insert(("unread code", String::new()));
    }
    if !report.code.unread.is_empty() || !report.code.attributes.is_empty() {
        known.others.insert(("part not read", String::new()));
    }
    if known.is_empty() {
        return Ok(());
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
        (schema.others(), list(others)),
    ];
    db.put_row(schema.relation, row)?;
    Ok(())
}

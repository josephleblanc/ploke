use std::collections::{BTreeMap, BTreeSet};

use itertools::Itertools;
use ploke_core::Answer;
use syn_parser::parser::bodies::{BodyOwnerId, BodyPlace};
use syn_parser::parser::code::Root;
use syn_parser::parser::nodes::DerivedBy;
use syn_parser::resolve::type_resolution_v2::bodies::{
    BodyCause, BodyReport, BodyTargetId, CodeReport, CodeUse, How, Lead, LeadTo, Member, NoCode,
};
use syn_parser::resolve::unresolved::Importable;
use syn_parser::resolve::unresolved::outside::{ExportTo, Exports};

use super::*;
use crate::schema::body_uses::{
    BodySchema, BodyUserSchema, CODE_ITSELF, ExportedMemberSchema, GapCause, Meant, TARGET_TABLES,
};

/// Values of a cell, each with its places.
#[derive(Default)]
struct Cell(BTreeMap<Vec<DataValue>, Vec<BodyPlace>>);

impl Cell {
    fn add(&mut self, row: Vec<DataValue>, places: &[BodyPlace]) {
        self.0.entry(row).or_default().extend(places);
    }

    /// In the order of the code, and at one place in that of the values. The order in which they were found depends on which
    /// members were read together, and the same code has to give the same row.
    fn list(self) -> DataValue {
        let rows = self.0.into_iter().map(|(row, mut places)| {
            places.sort_unstable();
            (places, row)
        });
        let rows = rows.sorted_by_key(|(places, _)| places.first().copied());
        let rows = rows.map(|(places, mut row)| {
            row.push(cozo_places(places));
            DataValue::List(row)
        });
        DataValue::List(rows.collect())
    }
}

/// A row of `body`.
#[derive(Default)]
struct Row {
    links: Cell,
    outside: Cell,
    in_members: Cell,
    gaps: Cell,
    targets: BTreeSet<BodyTargetId>,
}

impl Row {
    fn of(report: &BodyReport) -> Self {
        let mut row = Self::default();
        report.uses.iter().for_each(|one| row.add(one));
        let code = report.code;
        let mut of_code = |cause, places: &[BodyPlace]| {
            row.add_gap(CODE_ITSELF, (cause, None), String::new(), places);
        };
        if code.root == Root::Unread {
            of_code(GapCause::Unread, &[]);
        }
        if !code.unread.is_empty() {
            of_code(GapCause::UnreadPart, &code.unread);
        }
        let open = code.attributes.iter().filter(|one| one.is_open);
        let open: Vec<_> = open.map(|one| one.place).collect();
        if !open.is_empty() {
            of_code(GapCause::Attribute, &open);
        }
        row
    }

    fn without(why: NoCode) -> Self {
        let mut row = Self::default();
        let detail = match why {
            NoCode::Derived(DerivedBy::Compiler(code)) => code.why_unknown(),
            _ => None,
        };
        let cause = match why {
            NoCode::Foreign => GapCause::Foreign,
            NoCode::Derived(DerivedBy::Compiler(_)) => GapCause::Derived,
            NoCode::Derived(DerivedBy::Package) => GapCause::PackageDerive,
            NoCode::Attribute => GapCause::Attribute,
            // The impls have the code.
            NoCode::Declared => return row,
        };
        row.add_gap(CODE_ITSELF, (cause, detail.as_deref()), String::new(), &[]);
        row
    }

    fn add(&mut self, one: &CodeUse) {
        let kind = one.kind.as_str();
        let place = [one.place];
        let (found, gaps) = match &one.leads {
            Answer::All(found) => (found, &[][..]),
            Answer::AtLeast(more) => (&more.found, more.gaps()),
        };
        for Lead { how, to } in found {
            let how = match how {
                How::One => Meant::One,
                How::OneOf => Meant::OneOf,
                How::AnyImpl => Meant::AnyImpl,
            };
            let front = [kind, how.as_str()].map(DataValue::from).to_vec();
            let mut add_path = |path: DataValue| {
                self.outside
                    .add([front.clone(), vec![path]].concat(), &place)
            };
            match to {
                LeadTo::Item(id) => {
                    self.targets.insert(*id);
                    let id = AnyNodeId::from(*id).to_cozo_uuid();
                    self.links.add([front, vec![id]].concat(), &place);
                }
                LeadTo::Elsewhere(id) => {
                    let id = AnyNodeId::from(*id).to_cozo_uuid();
                    self.in_members.add([front, vec![id]].concat(), &place);
                }
                LeadTo::Outside(path) => add_path(names(path.iter().map(String::as_str))),
                LeadTo::Std(path) => add_path(names(path.split("::"))),
                LeadTo::Foreign(name) => {
                    self.add_gap(kind, (GapCause::Foreign, None), name.clone(), &place)
                }
                // What it does is among the uses of the owner.
                LeadTo::InCode => {}
            }
        }
        for gap in gaps {
            self.add_gap(kind, cause_of(gap), one.path.join("::"), &place);
        }
    }

    fn add_gap(
        &mut self,
        kind: &str,
        (cause, detail): (GapCause, Option<&str>),
        path: String,
        places: &[BodyPlace],
    ) {
        let detail = detail.map_or(DataValue::Null, DataValue::from);
        let row = vec![kind.into(), cause.as_str().into(), detail, path.into()];
        self.gaps.add(row, places);
    }

    fn put(self, db: &impl PutRow, owner: BodyOwnerId) -> Result<(), TransformError> {
        let id = AnyNodeId::from(owner).to_cozo_uuid();
        let schema = &BodyUserSchema::SCHEMA;
        for target in self.targets {
            let target = AnyNodeId::from(target).to_cozo_uuid();
            let row = [
                (schema.target_id(), target),
                (schema.owner_id(), id.clone()),
                (schema.owner_kind(), owner.kind_str().into()),
            ];
            db.put_row(schema.relation, row)?;
        }
        let schema = &BodySchema::SCHEMA;
        let row = [
            (schema.owner_id(), id),
            (schema.owner_kind(), owner.kind_str().into()),
            (schema.links(), self.links.list()),
            (schema.outside(), self.outside.list()),
            (schema.in_members(), self.in_members.list()),
            (schema.gaps(), self.gaps.list()),
        ];
        db.put_row(schema.relation, row)?;
        Ok(())
    }
}

fn cause_of(cause: &BodyCause) -> (GapCause, Option<&str>) {
    let stored = match cause {
        BodyCause::Name(cause) => return (GapCause::Name, Some(cause.label())),
        BodyCause::Doubt(reason) => return (GapCause::Doubt, Some(reason)),
        BodyCause::OfValue => GapCause::OfValue,
        BodyCause::NoType(gap) => return (GapCause::NeedsTypes, Some(gap.label())),
        BodyCause::NeedsTypes => GapCause::NeedsTypes,
        BodyCause::NoSuchItem => GapCause::NoSuchItem,
        BodyCause::InBody => GapCause::InBody,
        BodyCause::MaybeMade => GapCause::MaybeMade,
        BodyCause::MacroCall => GapCause::MacroCall,
        BodyCause::Derived => GapCause::Derived,
    };
    (stored, None)
}

fn names<'n>(names: impl IntoIterator<Item = &'n str>) -> DataValue {
    DataValue::List(names.into_iter().map(DataValue::from).collect())
}

fn cozo_places(places: Vec<BodyPlace>) -> DataValue {
    let places = places.into_iter().map(|place| {
        let ends = [place.start, place.end].map(|byte| i64::from(byte).into());
        DataValue::List(ends.to_vec())
    });
    DataValue::List(places.collect())
}

/// The rows of the code of a package. They no longer need the package itself.
pub(super) struct CodeRows {
    bodies: Vec<(BodyOwnerId, Row)>,
    members: Vec<Member>,
}

impl CodeRows {
    pub(super) fn of(code: CodeReport) -> Self {
        let bodies = code.bodies.iter();
        let bodies = bodies.map(|report| (report.owner, Row::of(report)));
        let without = code.without.into_iter();
        let without = without.map(|(owner, why)| (owner, Row::without(why)));
        Self {
            bodies: bodies.chain(without).collect(),
            members: code.members,
        }
    }

    /// `exports` are the names of the library that others can use.
    pub(super) fn put(
        self,
        db: &impl PutRow,
        exports: Option<&Exports>,
    ) -> Result<(), TransformError> {
        transform_members(db, self.members, exports)?;
        for (owner, row) in self.bodies {
            row.put(db, owner)?;
        }
        Ok(())
    }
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

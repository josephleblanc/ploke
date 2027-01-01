//! Stores what a package names of others and what it offers to them.

use itertools::Itertools;
use ploke_core::IdTrait as _;
use syn_parser::discovery::CrateContext;
use syn_parser::discovery::derive_crate_namespace;
use syn_parser::parser::nodes::ImportNode;
use syn_parser::resolve::type_resolution_v2::TypeRelationReport;
use syn_parser::resolve::unresolved::outside::{
    DependencyKind, ExportTo, Exports, Hidden, MoreNames, OutsidePath, PackageSource,
};
use syn_parser::resolve::unresolved::{Cause, Importable, Namespace, UnresolvedTypeSource};

use super::*;
use crate::schema::packages::{
    CrateFeatureSchema, DependencySchema, ExportedMoreSchema, ExportedNameSchema, OpenNameSchema,
    OutsideNameSchema,
};
use crate::schema::primary_nodes::*;
use crate::schema::secondary_nodes::VariantNodeSchema;

fn text(value: Option<impl Into<DataValue>>) -> DataValue {
    value.map_or(DataValue::Null, Into::into)
}

fn cozo_path(path: &OutsidePath) -> DataValue {
    DataValue::List(path.iter().map(|name| name.as_str().into()).collect())
}

fn int(position: usize) -> DataValue {
    DataValue::from(position as i64)
}

fn cozo_uuid(id: uuid::Uuid) -> DataValue {
    DataValue::Uuid(cozo::UuidWrapper(id))
}

pub(super) fn transform_dependencies(
    db: &impl PutRow,
    context: &CrateContext,
) -> Result<(), TransformError> {
    let schema = &DependencySchema::SCHEMA;
    let packages = context.packages.clone().ok_or_else(|| {
        let name = &context.name;
        TransformError::Transformation(format!("the packages that `{name}` needs were not read"))
    })?;
    for dependency in packages {
        let kind = match dependency.kind {
            DependencyKind::Normal => "Normal",
            DependencyKind::Dev => "Dev",
        };
        let source = match dependency.source {
            PackageSource::Path => "Path",
            PackageSource::Git => "Git",
            PackageSource::Registry => "Registry",
        };
        let id = derive_crate_namespace(&dependency.package, "");
        let folder = dependency.folder.as_deref();
        let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), cozo_uuid(context.namespace)),
            (schema.name().to_string(), dependency.name.into()),
            (schema.kind().to_string(), kind.into()),
            (schema.package().to_string(), dependency.package.into()),
            (schema.package_id().to_string(), cozo_uuid(id)),
            (
                schema.requirement().to_string(),
                text(dependency.requirement),
            ),
            (schema.locked().to_string(), text(dependency.locked)),
            (schema.source().to_string(), source.into()),
            (schema.folder().to_string(), text(folder)),
            (
                schema.is_optional().to_string(),
                dependency.is_optional.into(),
            ),
            (
                schema.features().to_string(),
                cozo_path(&dependency.features),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    let schema = &CrateFeatureSchema::SCHEMA;
    let features = context.features_in_build.as_ref().ok_or_else(|| {
        let name = &context.name;
        TransformError::Transformation(format!("the build around `{name}` was not read"))
    })?;
    for (feature, in_build) in features {
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), cozo_uuid(context.namespace)),
            (schema.name().to_string(), feature.as_str().into()),
            (
                schema.is_on().to_string(),
                context.cfg.has_feature(feature, false).into(),
            ),
            (
                schema.in_tests().to_string(),
                context.cfg.has_feature(feature, true).into(),
            ),
            (
                schema.in_build().to_string(),
                in_build.map_or(DataValue::Null, DataValue::from),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

pub(super) fn transform_exports(
    db: &impl PutRow,
    exports: &Exports,
    namespace: uuid::Uuid,
) -> Result<(), TransformError> {
    let schema = &ExportedNameSchema::SCHEMA;
    let library = exports.library.iter();
    let library = library.map(|(name, root)| {
        let root = ExportTo::Type(Importable::Item((*root).into()));
        (namespace, name, 0, root)
    });
    let mut last = None;
    let mut position = 0;
    let names = exports.names.iter().map(|export| {
        let key = Some((export.module, &export.name));
        position = if key == last { position + 1 } else { 0 };
        last = key;
        let module = export.module.as_any().uuid();
        (module, &export.name, position, export.to.clone())
    });
    for (owner, name, position, to) in library.chain(names) {
        let (space, item, outside) = match &to {
            ExportTo::Type(id) => ("Type", Some(*id), None),
            ExportTo::Value(id) => ("Value", Some(*id), None),
            ExportTo::Macro(id) => ("Macro", Some(*id), None),
            ExportTo::Outside(path) => ("Any", None, Some(path)),
            ExportTo::Hidden(Hidden::In(Namespace::Type)) => ("Type", None, None),
            ExportTo::Hidden(Hidden::In(Namespace::Value)) => ("Value", None, None),
            ExportTo::Hidden(Hidden::In(Namespace::Macro)) => ("Macro", None, None),
            ExportTo::Hidden(Hidden::Outside(path)) => ("Hidden", None, Some(path)),
            ExportTo::Hidden(Hidden::Unsure) => ("Hidden", None, None),
        };
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), cozo_uuid(owner)),
            (schema.name().to_string(), name.as_str().into()),
            (schema.position().to_string(), int(position)),
            (schema.space().to_string(), space.into()),
            (
                schema.item_id().to_string(),
                item.map_or(DataValue::Null, |id| id.as_any().to_cozo_uuid()),
            ),
            (schema.item_table().to_string(), text(item.map(table_of))),
            (
                schema.outside().to_string(),
                outside.map_or(DataValue::Null, cozo_path),
            ),
        ]);
        db.put_row(schema.relation, row)?;
    }

    let schema = &ExportedMoreSchema::SCHEMA;
    for (module, more) in &exports.more.iter().chunk_by(|(module, _)| *module) {
        for (position, (_, more)) in more.enumerate() {
            let outside = match more {
                MoreNames::Glob(path) => cozo_path(path),
                MoreNames::Macro | MoreNames::OnlyImpls => DataValue::Null,
            };
            let row = BTreeMap::from([
                (
                    schema.owner_id().to_string(),
                    cozo_uuid(module.as_any().uuid()),
                ),
                (schema.position().to_string(), int(position)),
                (schema.outside().to_string(), outside),
            ]);
            db.put_row(schema.relation, row)?;
        }
    }
    Ok(())
}

fn table_of(id: Importable) -> &'static str {
    let id = match id {
        Importable::Item(id) => id,
        Importable::Variant(_) => return VariantNodeSchema::SCHEMA.relation,
    };
    match id {
        PrimaryNodeId::Function(_) => FunctionNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Struct(_) => StructNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Enum(_) => EnumNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Union(_) => UnionNodeSchema::SCHEMA.relation,
        PrimaryNodeId::TypeAlias(_) => TypeAliasNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Trait(_) => TraitNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Impl(_) => ImplNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Const(_) => ConstNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Static(_) => StaticNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Macro(_) => MacroNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Import(_) => ImportNodeSchema::SCHEMA.relation,
        PrimaryNodeId::Module(_) => ModuleNodeSchema::SCHEMA.relation,
    }
}

/// The paths of all targets that lead to dependencies.
#[derive(Default)]
pub(super) struct OutsideNames(BTreeMap<(uuid::Uuid, &'static str), BTreeSet<OutsidePath>>);

impl OutsideNames {
    pub(super) fn add(&mut self, tree: &ModuleTree, report: &TypeRelationReport) {
        let imports = tree.unresolved_imports().iter();
        let imports =
            imports.map(|import| (import.import.as_any().uuid(), "Import", &import.outside));
        let types = report.unresolved.iter();
        let types = types.filter_map(|unresolved| match unresolved.source {
            UnresolvedTypeSource::Ordinary(id) => {
                Some((id.uuid(), "Ordinary", &unresolved.outside))
            }
            UnresolvedTypeSource::Trait(id) => Some((id.uuid(), "Trait", &unresolved.outside)),
            UnresolvedTypeSource::Macro(_) => None,
        });
        for (id, kind, paths) in imports
            .chain(types)
            .filter(|(_, _, paths)| !paths.is_empty())
        {
            let known = self.0.entry((id, kind)).or_default();
            known.extend(paths.iter().cloned());
        }
    }

    pub(super) fn transform(self, db: &impl PutRow) -> Result<(), TransformError> {
        let schema = &OutsideNameSchema::SCHEMA;
        for ((source, kind), paths) in self.0 {
            // The first one is shown. That is the path as written, before those through a glob import.
            let mut paths: Vec<_> = paths.into_iter().collect();
            paths.sort_by_key(Vec::len);
            for (position, path) in paths.iter().enumerate() {
                let row = BTreeMap::from([
                    (schema.source_id().to_string(), cozo_uuid(source)),
                    (schema.position().to_string(), int(position)),
                    (schema.kind().to_string(), kind.into()),
                    (schema.path().to_string(), cozo_path(path)),
                ]);
                db.put_row(schema.relation, row)?;
            }
        }
        Ok(())
    }
}

/// The cause in `open_name`, or `None` if it is known that the name leads to no item of a loaded package, or if
/// `macro_gap` tells of it.
fn open_cause(cause: &Cause) -> Option<&'static str> {
    match cause {
        // A module that can be there or not counts like something that a macro could make.
        Cause::MaybeFromMacro { .. } | Cause::SwitchedOff { .. } | Cause::InOneBuild { .. } => {
            Some("MaybeFromMacro")
        }
        Cause::MaybeFromGlob { .. } => Some("MaybeFromGlob"),
        Cause::Ambiguous(_) | Cause::Several { .. } => Some("Ambiguous"),
        Cause::NotFound { .. } => Some("NotFound"),
        Cause::Missed(_) | Cause::ThroughImport(_) => Some("Missed"),
        Cause::Builtin
        | Cause::MaybeBuiltin
        | Cause::OtherCrate(_)
        | Cause::NeedsTypes
        | Cause::UnlinkedTraits(_)
        | Cause::NoAssocType
        | Cause::ConstParam(_)
        | Cause::TraitSelf(_)
        | Cause::HeaderSelf(_)
        | Cause::Macro
        | Cause::InsideItem(_)
        | Cause::OtherKind(_) => None,
    }
}

/// The names of all targets that stay in the package and have no link.
#[derive(Default)]
pub(super) struct OpenNames(BTreeMap<(uuid::Uuid, &'static str), (&'static str, Vec<String>)>);

impl OpenNames {
    pub(super) fn add(
        &mut self,
        imports: &[ImportNode],
        tree: &ModuleTree,
        report: &TypeRelationReport,
    ) -> Result<(), TransformError> {
        for unresolved in tree.unresolved_imports() {
            let cause = open_cause(&unresolved.cause);
            let Some(cause) = cause.filter(|_| unresolved.outside.is_empty()) else {
                continue;
            };
            let import = imports.iter().find(|import| import.id == unresolved.import);
            let import = import.ok_or_else(|| {
                TransformError::Transformation(format!("no import {}", unresolved.import))
            })?;
            let key = (import.id.as_any().uuid(), "Import");
            self.0.insert(key, (cause, import.source_path().to_vec()));
        }
        for unresolved in &report.unresolved {
            let cause = open_cause(&unresolved.cause);
            let Some(cause) = cause.filter(|_| unresolved.outside.is_empty()) else {
                continue;
            };
            let key = match unresolved.source {
                UnresolvedTypeSource::Ordinary(id) => (id.uuid(), "Ordinary"),
                UnresolvedTypeSource::Trait(id) => (id.uuid(), "Trait"),
                UnresolvedTypeSource::Macro(_) => continue,
            };
            self.0.insert(key, (cause, unresolved.path.clone()));
        }
        Ok(())
    }

    pub(super) fn transform(
        self,
        db: &impl PutRow,
        namespace: uuid::Uuid,
    ) -> Result<(), TransformError> {
        let schema = &OpenNameSchema::SCHEMA;
        for ((source, kind), (cause, path)) in self.0 {
            let row = BTreeMap::from([
                (schema.namespace().to_string(), cozo_uuid(namespace)),
                (schema.source_id().to_string(), cozo_uuid(source)),
                (schema.kind().to_string(), kind.into()),
                (schema.cause().to_string(), cause.into()),
                (schema.path().to_string(), cozo_path(&path)),
            ]);
            db.put_row(schema.relation, row)?;
        }
        Ok(())
    }
}

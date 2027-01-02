//! Each node of a parsed package has its rows, with each of its values, and there are no other rows.
//!
//! The nodes are taken apart without `..`, so a new field does not compile here until it is stored, or until its place
//! says why it is not.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use cozo::{DataValue, UuidWrapper};
use itertools::Itertools;
use ploke_common::fixtures_crates_dir;
use ploke_core::file_hash::FileHash;
use ploke_db::{Database, to_uuid};
use syn_parser::parser::graph::CodeGraph;
use syn_parser::parser::nodes::*;
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::{GenericParamKind, GenericParamNode, VisibilityKind};
use syn_parser::resolve::module_tree::ModuleTree;
use uuid::Uuid;

use super::source_to_rows::Tables;
use super::types_as_rows;

/// The tables whose rows come from the nodes themselves. `syntax_edge` is compared too. `types_as_rows` has the tables of types.
const TABLES: [&str; 29] = [
    "function",
    "method",
    "assoc_const",
    "assoc_type",
    "struct",
    "enum",
    "union",
    "type_alias",
    "trait",
    "impl",
    "const",
    "static",
    "macro",
    "import",
    "module",
    "file_mod",
    "module_at",
    "type_user",
    "field",
    "variant",
    "param",
    "attribute",
    "generic_type",
    "macro_call",
    "macro_gap",
    "item_of_call",
    "used_macro",
    "included_file",
    "unread_item",
];
const OTHER_GENERICS: [&str; 2] = ["generic_const", "generic_lifetime"];

fn uuid(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

pub fn node(id: impl Into<AnyNodeId>) -> DataValue {
    uuid(id.into().uuid())
}

pub fn string(text: &str) -> DataValue {
    DataValue::from(text)
}

pub fn maybe(text: &Option<String>) -> DataValue {
    text.as_deref().map_or(DataValue::Null, string)
}

pub fn strings(all: &[String]) -> DataValue {
    DataValue::List(all.iter().map(|text| string(text)).collect())
}

pub fn int(number: usize) -> DataValue {
    DataValue::from(number as i64)
}

fn span(span: ItemSpan) -> DataValue {
    let range = span.written();
    range.map_or(DataValue::Null, |range| {
        DataValue::List(vec![int(range.start), int(range.end)])
    })
}

pub type Values = Vec<(&'static str, DataValue)>;

fn visibility(kind: &VisibilityKind) -> Values {
    let (kind, path) = match kind {
        VisibilityKind::Public => ("public", DataValue::Null),
        VisibilityKind::Crate => ("crate", DataValue::Null),
        VisibilityKind::Inherited => ("inherited", DataValue::Null),
        VisibilityKind::Restricted(path) => ("restricted", strings(path)),
    };
    vec![("vis_kind", string(kind)), ("vis_path", path)]
}

/// The words in front of `fn`, and the `...` behind the parameters.
fn header_values(header: &FnHeader, variadic: &Option<Variadic>) -> Values {
    let FnHeader {
        is_const,
        is_async,
        is_unsafe,
        abi,
    } = header;
    let (is_extern, abi) = match abi {
        Abi::Rust => (false, None),
        Abi::ExternDefault => (true, None),
        Abi::Named(name) => (true, Some(name.clone())),
    };
    let name = variadic.as_ref().and_then(|Variadic { name }| name.clone());
    vec![
        ("is_const", DataValue::from(*is_const)),
        ("is_async", DataValue::from(*is_async)),
        ("is_unsafe", DataValue::from(*is_unsafe)),
        ("is_extern", DataValue::from(is_extern)),
        ("abi", maybe(&abi)),
        ("is_variadic", DataValue::from(variadic.is_some())),
        ("variadic_name", maybe(&name)),
    ]
}

/// Some tables have `null` for an empty list and some have `[]`.
pub fn put(
    rows: &mut Vec<String>,
    table: &str,
    row: impl IntoIterator<Item = (String, DataValue)>,
) {
    let row = row
        .into_iter()
        .filter(|(_, value)| ![DataValue::Null, DataValue::List(vec![])].contains(value));
    let mut row: Vec<_> = row
        .map(|(column, value)| format!("{column}={value}"))
        .collect();
    row.sort();
    rows.push(format!("{table}: {}", row.join(" ")));
}

#[derive(Default)]
pub struct Expected {
    rows: Vec<String>,
    /// The module around each item, by its list of items.
    module_of: HashMap<PrimaryNodeId, ModuleNodeId>,
}

/// What most items have.
macro_rules! common {
    ($id:ident, $name:ident, $span:ident, $visibility:ident, $docstring:ident, $tracking_hash:ident, $cfgs:ident) => {{
        let mut values = visibility($visibility);
        values.extend([
            ("id", node(*$id)),
            ("name", string($name)),
            ("span", span(*$span)),
            ("docstring", maybe($docstring)),
            ("tracking_hash", uuid($tracking_hash.expect("a hash").0)),
            ("cfgs", strings($cfgs)),
        ]);
        values
    }};
}

impl Expected {
    pub fn into_rows(self) -> Vec<String> {
        self.rows
    }

    fn around(&self, id: impl Into<PrimaryNodeId>) -> (&'static str, DataValue) {
        let module = self.module_of.get(&id.into());
        ("module_id", node(*module.expect("a module has the item")))
    }

    pub fn row(&mut self, table: &str, values: Values) {
        let values = values
            .into_iter()
            .map(|(column, value)| (column.to_string(), value));
        put(&mut self.rows, table, values);
    }

    fn attributes(&mut self, owner: impl Into<AnyNodeId>, attributes: &[Attribute]) {
        let owner = owner.into();
        for (
            index,
            Attribute {
                name,
                args,
                value,
                state,
            },
        ) in attributes.iter().enumerate()
        {
            let values = vec![
                ("owner_id", node(owner)),
                ("index", int(index)),
                ("name", string(name)),
                ("args", strings(args)),
                ("value", maybe(value)),
                ("state", string(state.as_str())),
            ];
            self.row("attribute", values);
        }
    }

    fn generics(&mut self, owner: impl Into<AnyNodeId>, generics: &[GenericParamNode]) {
        let owner = owner.into();
        for (index, GenericParamNode { id, kind }) in generics.iter().enumerate() {
            let mut values = vec![
                ("id", node(*id)),
                ("owner_id", node(owner)),
                ("param_index", int(index)),
            ];
            let table = match kind {
                GenericParamKind::Type {
                    name,
                    bounds,
                    lifetimes: _, // `types_as_rows`
                    default,
                } => {
                    let bounds = bounds
                        .iter()
                        .map(|id| id.trait_ref.to_cozo_uuid())
                        .collect();
                    let default = default.map_or(DataValue::Null, |id| id.to_cozo_uuid());
                    values.extend([("name", string(name)), ("kind", string("Type"))]);
                    values.extend([("bounds", DataValue::List(bounds)), ("default", default)]);
                    "generic_type"
                }
                GenericParamKind::Lifetime { name, bounds } => {
                    values.extend([("name", string(name)), ("kind", string("Lifetime"))]);
                    values.push(("bounds", strings(bounds)));
                    "generic_lifetime"
                }
                GenericParamKind::Const {
                    name,
                    type_id,
                    default,
                } => {
                    values.push(("default", maybe(default)));
                    values.extend([("name", string(name)), ("kind", string("Const"))]);
                    values.push(("type_id", type_id.to_cozo_uuid()));
                    "generic_const"
                }
            };
            self.row(table, values);
        }
    }

    fn parameters(&mut self, owner: impl Into<AnyNodeId>, parameters: &[ParamData]) {
        let owner = owner.into();
        for (index, parameter) in parameters.iter().enumerate() {
            let ParamData {
                name,
                type_id,
                is_mutable,
                is_self,
            } = parameter;
            let values = vec![
                ("function_id", node(owner)),
                ("param_index", int(index)),
                ("name", maybe(name)),
                ("type_id", type_id.to_cozo_uuid()),
                ("is_mutable", DataValue::from(*is_mutable)),
                ("is_self", DataValue::from(*is_self)),
            ];
            self.row("param", values);
        }
    }

    fn fields(&mut self, owner: impl Into<AnyNodeId>, fields: &[FieldNode]) {
        let owner = owner.into();
        for (index, field) in fields.iter().enumerate() {
            let FieldNode {
                id,
                name,
                type_id,
                visibility: kind,
                attributes,
                docstring,
                cfgs,
            } = field;
            let mut values = visibility(kind);
            values.extend([
                ("id", node(*id)),
                ("owner_id", node(owner)),
                ("index", int(index)),
                ("name", maybe(name)),
                ("type_id", type_id.to_cozo_uuid()),
                ("docstring", maybe(docstring)),
                ("cfgs", strings(cfgs)),
            ]);
            self.row("field", values);
            self.attributes(*id, attributes);
        }
    }

    fn methods(&mut self, owner: impl Into<AnyNodeId>, methods: &[MethodNode]) -> DataValue {
        let owner = owner.into();
        for method in methods {
            let MethodNode {
                id,
                name,
                span: place,
                visibility: kind,
                header,
                parameters,
                variadic,
                return_type: _, // `type_use`
                generic_params,
                where_predicates: _, // `type_use`
                attributes,
                docstring,
                body,
                tracking_hash,
                cfgs,
            } = method;
            let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
            values.extend([("owner_id", node(owner)), ("body", maybe(body))]);
            values.extend(header_values(header, variadic));
            self.row("method", values);
            self.parameters(*id, parameters);
            self.generics(*id, generic_params);
            self.attributes(*id, attributes);
        }
        DataValue::List(methods.iter().map(|method| node(method.id)).collect())
    }

    fn associated(
        &mut self,
        owner: impl Into<AnyNodeId>,
        consts: &[AssocConstNode],
        types: &[AssocTypeNode],
    ) {
        let owner = owner.into();
        for item in consts {
            let AssocConstNode {
                id,
                name,
                span: place,
                visibility: kind,
                type_id,
                value,
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            } = item;
            let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
            values.extend([
                ("owner_id", node(owner)),
                ("ty_id", type_id.to_cozo_uuid()),
                ("value", maybe(value)),
            ]);
            self.row("assoc_const", values);
            self.attributes(*id, attributes);
        }
        for item in types {
            let AssocTypeNode {
                id,
                name,
                span: place,
                visibility: kind,
                type_id,
                generic_params,
                lifetimes: _,        // `types_as_rows`
                where_predicates: _, // `type_use`
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            } = item;
            let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
            let type_id = type_id.map_or(DataValue::Null, |id| id.to_cozo_uuid());
            values.extend([("owner_id", node(owner)), ("ty_id", type_id)]);
            self.row("assoc_type", values);
            self.generics(*id, generic_params);
            self.attributes(*id, attributes);
        }
    }

    fn defined_type(&mut self, defined: &TypeDefNode) {
        // `where` predicates are in `type_use`.
        match defined {
            TypeDefNode::Struct(StructNode {
                id,
                name,
                span: place,
                visibility: kind,
                fields,
                // Only names need it, and it is in no table.
                has_braces: _,
                generic_params,
                where_predicates: _,
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            }) => {
                let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
                values.push(self.around(*id));
                self.row("struct", values);
                self.fields(*id, fields);
                self.generics(*id, generic_params);
                self.attributes(*id, attributes);
            }
            TypeDefNode::Union(UnionNode {
                id,
                name,
                span: place,
                visibility: kind,
                fields,
                generic_params,
                where_predicates: _,
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            }) => {
                let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
                values.push(self.around(*id));
                self.row("union", values);
                self.fields(*id, fields);
                self.generics(*id, generic_params);
                self.attributes(*id, attributes);
            }
            TypeDefNode::TypeAlias(TypeAliasNode {
                id,
                name,
                span: place,
                visibility: kind,
                type_id,
                generic_params,
                where_predicates: _,
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            }) => {
                let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
                values.push(("ty_id", type_id.to_cozo_uuid()));
                values.push(self.around(*id));
                self.row("type_alias", values);
                self.generics(*id, generic_params);
                self.attributes(*id, attributes);
            }
            TypeDefNode::Enum(EnumNode {
                id: owner,
                name,
                span: place,
                visibility: kind,
                variants,
                generic_params,
                where_predicates: _,
                attributes,
                docstring,
                tracking_hash,
                cfgs,
            }) => {
                let mut values = common!(owner, name, place, kind, docstring, tracking_hash, cfgs);
                let ids = variants.iter().map(|variant| node(variant.id)).collect();
                values.push(("variants", DataValue::List(ids)));
                values.push(self.around(*owner));
                self.row("enum", values);
                self.generics(*owner, generic_params);
                self.attributes(*owner, attributes);
                for (index, variant) in variants.iter().enumerate() {
                    let VariantNode {
                        id,
                        name,
                        fields,
                        has_braces: _,
                        discriminant,
                        attributes,
                        docstring,
                        cfgs,
                    } = variant;
                    let values = vec![
                        ("id", node(*id)),
                        ("owner_id", node(*owner)),
                        ("index", int(index)),
                        ("name", string(name)),
                        ("discriminant", maybe(discriminant)),
                        ("docstring", maybe(docstring)),
                        ("cfgs", strings(cfgs)),
                    ];
                    self.row("variant", values);
                    self.fields(*id, fields);
                    self.attributes(*id, attributes);
                }
            }
        }
    }

    fn module(&mut self, module: &ModuleNode, trees: &[ModuleTree], namespace: Uuid) {
        let ModuleNode {
            id,
            name,
            path,
            visibility: kind,
            attributes,
            docstring,
            imports: _, // also in the list of imports, and as edges
            exports: _, // nothing fills it
            span: place,
            tracking_hash,
            module_def,
            cfgs,
        } = module;
        let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
        values.push(("path", strings(path)));
        let module_kind = match module_def {
            ModuleKind::FileBased {
                items,
                file_path,
                file_hash: _, // made again from the file
                file_attrs,
                file_docs,
            } => {
                let items = items.iter().map(|id| node(*id)).collect();
                let links = trees.iter().flat_map(|tree| tree.tree_relations());
                let lines = links.filter_map(|link| match *link.rel() {
                    SyntacticRelation::ResolvesToDefinition { source, target }
                    | SyntacticRelation::CustomPath { source, target } => {
                        (target == *id).then_some(source)
                    }
                    _ => None,
                });
                let lines: BTreeSet<_> = lines.collect();
                let lines = lines.into_iter().map(node).collect();
                let file_hash = FileHash::from_bytes(&std::fs::read(file_path).expect("the file"));
                let values = vec![
                    ("owner_id", node(*id)),
                    ("file_path", string(file_path.to_str().expect("path"))),
                    ("file_hash", DataValue::Bytes(file_hash.0.to_vec())),
                    ("file_docs", maybe(file_docs)),
                    ("items", DataValue::List(items)),
                    ("namespace", uuid(namespace)),
                    ("declared_by", DataValue::List(lines)),
                ];
                self.row("file_mod", values);
                assert!(
                    attributes.is_empty() || file_attrs.is_empty(),
                    "{name}: both have the same owner"
                );
                self.attributes(*id, file_attrs);
                "FileBased"
            }
            // The items are edges. The span is that of the module.
            ModuleKind::Inline { items: _, span: _ } => "Inline",
            ModuleKind::Declaration {
                declaration_span: _,
                resolved_definition: _,
            } => "Declaration",
        };
        values.push(("module_kind", string(module_kind)));
        if module_kind != "FileBased" {
            values.push(self.around(*id));
        }
        let at = vec![
            ("namespace", uuid(namespace)),
            ("path", strings(path)),
            ("module_id", node(*id)),
        ];
        self.row("module_at", at);
        self.row("module", values);
        self.attributes(*id, attributes);
    }
}

fn expected(graph: &CodeGraph, trees: &[ModuleTree], namespace: Uuid) -> Vec<String> {
    let CodeGraph {
        functions,
        defined_types,
        type_graph: _, // the tables of types
        codes: _,
        code_blocks: _,
        impls,
        traits,
        relations,
        modules,
        consts,
        statics,
        macros,
        use_statements,
        macro_calls,
        foreign_types: _, // not stored
        unread_items,
        code_words: _, // not stored: made when the code is taken out
    } = graph;
    let mut all = Expected::default();
    for module in modules {
        for item in module.items().into_iter().flatten() {
            let earlier = all.module_of.insert(*item, module.id);
            assert!(earlier.is_none(), "{item} is in two modules");
        }
    }
    for item in functions {
        let FunctionNode {
            id,
            name,
            span: place,
            visibility: kind,
            header,
            parameters,
            variadic,
            return_type,
            generic_params,
            where_predicates: _,
            attributes,
            docstring,
            body,
            tracking_hash,
            cfgs,
        } = item;
        let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
        let return_type = return_type.map_or(DataValue::Null, |id| id.to_cozo_uuid());
        values.extend([
            ("body", maybe(body)),
            ("return_type_id", return_type),
            all.around(*id),
        ]);
        values.extend(header_values(header, variadic));
        all.row("function", values);
        all.parameters(*id, parameters);
        all.generics(*id, generic_params);
        all.attributes(*id, attributes);
    }
    defined_types
        .iter()
        .for_each(|defined| all.defined_type(defined));
    for item in impls {
        let ImplNode {
            id,
            self_type,
            span: place,
            trait_type,
            is_negative,
            is_unsafe,
            derived_by: _, // in the gaps of its methods
            methods,
            assoc_consts,
            assoc_types,
            generic_params,
            where_predicates: _,
            attributes,
            docstring,
            cfgs,
        } = item;
        let methods = all.methods(*id, methods);
        let values = vec![
            ("id", node(*id)),
            ("self_type", self_type.to_cozo_uuid()),
            (
                "trait_type",
                trait_type.map_or(DataValue::Null, |id| id.to_cozo_uuid()),
            ),
            ("is_negative", DataValue::from(*is_negative)),
            ("is_unsafe", DataValue::from(*is_unsafe)),
            ("docstring", maybe(docstring)),
            ("span", span(*place)),
            ("methods", methods),
            ("cfgs", strings(cfgs)),
            all.around(*id),
        ];
        all.row("impl", values);
        all.attributes(*id, attributes);
        all.associated(*id, assoc_consts, assoc_types);
        all.generics(*id, generic_params);
    }
    for item in traits {
        let TraitNode {
            id,
            name,
            span: place,
            visibility: kind,
            is_unsafe,
            is_auto,
            methods,
            assoc_consts,
            assoc_types,
            generic_params,
            where_predicates: _,
            super_traits: _,
            super_lifetimes: _,
            associated_type_bounds: _, // all four in `types_as_rows`
            attributes,
            docstring,
            tracking_hash,
            cfgs,
        } = item;
        let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
        values.push(("methods", all.methods(*id, methods)));
        values.push(("is_unsafe", DataValue::from(*is_unsafe)));
        values.push(("is_auto", DataValue::from(*is_auto)));
        values.push(all.around(*id));
        all.row("trait", values);
        all.associated(*id, assoc_consts, assoc_types);
        all.generics(*id, generic_params);
        all.attributes(*id, attributes);
    }
    modules
        .iter()
        .for_each(|module| all.module(module, trees, namespace));
    for item in consts {
        let ConstNode {
            id,
            name,
            span: place,
            visibility: kind,
            type_id,
            value,
            attributes,
            docstring,
            tracking_hash,
            cfgs,
        } = item;
        let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
        values.extend([("ty_id", type_id.to_cozo_uuid()), ("value", maybe(value))]);
        values.push(all.around(*id));
        all.row("const", values);
        all.attributes(*id, attributes);
    }
    for item in statics {
        let StaticNode {
            id,
            name,
            span: place,
            visibility: kind,
            type_id,
            is_mutable,
            value,
            attributes,
            docstring,
            tracking_hash,
            cfgs,
        } = item;
        let mut values = common!(id, name, place, kind, docstring, tracking_hash, cfgs);
        values.extend([("ty_id", type_id.to_cozo_uuid()), ("value", maybe(value))]);
        values.push(("is_mutable", DataValue::from(*is_mutable)));
        values.push(all.around(*id));
        all.row("static", values);
        all.attributes(*id, attributes);
    }
    for item in macros {
        let MacroNode {
            id,
            name,
            span: place,
            visibility: of,
            kind,
            attributes,
            docstring,
            body,
            tracking_hash,
            cfgs,
        } = item;
        let mut values = common!(id, name, place, of, docstring, tracking_hash, cfgs);
        let (kind, procedural) = match kind {
            MacroKind::DeclarativeMacro => ("Declarative", DataValue::Null),
            MacroKind::ProcedureMacro { kind } => ("Procedural", string(&format!("{kind:?}"))),
        };
        values.extend([
            ("kind", string(kind)),
            ("proc_kind", procedural),
            ("body", maybe(body)),
        ]);
        values.push(all.around(*id));
        all.row("macro", values);
        all.attributes(*id, attributes);
    }
    for item in use_statements {
        let ImportNode {
            id,
            span: place,
            source_path,
            kind,
            visible_name,
            original_name,
            is_glob,
            is_self_import,
            attributes,
            docstring,
            cfgs,
        } = item;
        let (kind, mut values) = match kind {
            ImportKind::UseStatement(kind) => ("UseStatement", visibility(kind)),
            ImportKind::ExternCrate(kind) => ("ExternCrate", visibility(kind)),
        };
        values.extend([
            ("id", node(*id)),
            ("name", string(visible_name)),
            ("visible_name", string(visible_name)),
            ("original_name", maybe(original_name)),
            ("source_path", strings(source_path)),
            ("import_kind", string(kind)),
            ("is_glob", DataValue::from(*is_glob)),
            ("is_self_import", DataValue::from(*is_self_import)),
            ("docstring", maybe(docstring)),
            ("span", span(*place)),
            ("cfgs", strings(cfgs)),
            all.around(*id),
        ]);
        all.row("import", values);
        all.attributes(*id, attributes);
    }
    let mut included_files = BTreeMap::new();
    let includes = macro_calls.iter().filter(|call| call.included.is_some());
    let includes: BTreeSet<_> = includes.map(|call| call.id).collect();
    let mut used = BTreeMap::<_, (_, Vec<_>)>::new();
    for call in macro_calls {
        if let Some(UsedMacro {
            id,
            hash,
            root,
            file,
        }) = &call.definition
        {
            let calls = &mut used.entry((*id, root)).or_insert(((*hash, file), vec![])).1;
            calls.push(call.id);
        }
        let MacroCall {
            id,
            path,
            place: made_place,
            span: place,
            cfgs,
            outer,
            // Only for the search for impls, which reads the parsed graph.
            has_impl: _,
            // Only for the search for names.
            statics: _,
            is_compared: _,
            definition,
            package,
            included,
            made_text,
            written,
            outcome,
        } = call;
        let outer_span = match outer {
            Some(outer) if includes.contains(outer) => through_call(*place).1,
            _ => DataValue::Null,
        };
        let included_path = included
            .as_ref()
            .map(|file| file.path.display().to_string());
        if let Some(IncludedFile { path, hash, lines }) = included {
            let hash = hash.map(|hash| DataValue::Bytes(hash.0.to_vec()));
            let lines = lines
                .iter()
                .map(|(made, line)| DataValue::List(vec![int(*made), int(*line)]));
            let hash = hash.unwrap_or(DataValue::Null);
            let row = [uuid(namespace), hash, DataValue::List(lines.collect())];
            included_files.insert(path.display().to_string(), row);
        }
        let (outcome, gap) = match outcome {
            CallOutcome::Expanded => ("Expanded", None),
            CallOutcome::ExpandedUnsure => ("ExpandedUnsure", None),
            CallOutcome::ExpandedVersionGuess => ("ExpandedVersionGuess", None),
            CallOutcome::Gap(gap) => ("Gap", Some(gap)),
        };
        if let Some(gap) = gap {
            let (cause, package, detail) = match gap {
                CallGap::NotFound => ("NotFound", None, None),
                CallGap::NotOnDisk(package) => ("NotOnDisk", Some(package.clone()), None),
                CallGap::Procedural { package, name } => {
                    ("Procedural", Some(package.clone()), Some(name.clone()))
                }
                CallGap::Unreadable { package, error } => {
                    ("Unreadable", Some(package.clone()), Some(error.clone()))
                }
                CallGap::Call(error) => ("Call", None, Some(error.clone())),
                CallGap::Type(error) => ("Type", None, Some(error.clone())),
                CallGap::Derive(error) => ("Derive", None, Some(error.clone())),
                other => panic!("no test makes {other:?} yet"),
            };
            let values = vec![
                ("call_id", node(*id)),
                ("cause", string(cause)),
                ("package", maybe(&package)),
                ("detail", maybe(&detail)),
            ];
            all.row("macro_gap", values);
        }
        let (stands_for, owner, made) = match *made_place {
            CallPlace::Items(owner) => ("Items", AnyNodeId::from(owner), DataValue::Null),
            CallPlace::Derive { owner, .. } => ("Derive", owner.into(), DataValue::Null),
            CallPlace::Attribute { owner, .. } => ("Attribute", owner.into(), DataValue::Null),
            CallPlace::Type { owner, made } => {
                let made = made.map_or(DataValue::Null, |id| id.to_cozo_uuid());
                ("Type", owner.into(), made)
            }
        };
        let written = written.iter().map(|piece| {
            let WrittenPiece { made, file } = piece;
            let bytes = [made.start, made.end, file.start, file.end];
            DataValue::List(bytes.map(int).to_vec())
        });
        let values = vec![
            ("id", node(*id)),
            ("path", string(&path.join("::"))),
            ("place", string(stands_for)),
            ("owner_id", node(owner)),
            ("type_id", made),
            ("on_id", made_place.on().map_or(DataValue::Null, node)),
            ("outer_id", outer.map_or(DataValue::Null, node)),
            (
                "macro_id",
                definition
                    .as_ref()
                    .map_or(DataValue::Null, |used| node(used.id)),
            ),
            ("span", span(*place)),
            ("cfgs", strings(cfgs)),
            ("outcome", string(outcome)),
            ("macro_package", maybe(package)),
            ("included_path", maybe(&included_path)),
            ("made_text", maybe(made_text)),
            ("written", DataValue::List(written.collect())),
            ("outer_span", outer_span),
        ];
        all.row("macro_call", values);
    }
    for ((id, root), ((hash, file), mut calls)) in used {
        calls.sort();
        let values = vec![
            ("namespace", uuid(namespace)),
            ("macro_id", node(id)),
            ("package_root", string(&root.display().to_string())),
            ("macro_hash", uuid(hash.0)),
            ("file_path", string(&file.path.display().to_string())),
            ("file_hash", DataValue::Bytes(file.hash.0.to_vec())),
            (
                "call_ids",
                DataValue::List(calls.into_iter().map(node).collect()),
            ),
        ];
        all.row("used_macro", values);
    }
    for (path, [namespace, hash, lines]) in included_files {
        let values = vec![
            ("namespace", namespace),
            ("file_path", string(&path)),
            ("file_hash", hash),
            ("lines", lines),
        ];
        all.row("included_file", values);
    }
    let mut counts = HashMap::<AnyNodeId, usize>::new();
    for item in unread_items {
        let UnreadItem {
            text,
            file: _, // the module around it has it
            owner,
            span: place,
            cfgs,
            cause,
            perhaps_used: _, // the traits in scope are known by now, and who reads the row has the text
        } = item;
        let cause = match cause {
            UnreadCause::Syntax => "Syntax",
            UnreadCause::NoFile(_) => "NoFile",
            UnreadCause::Script => "Script",
        };
        let owner = AnyNodeId::from(*owner);
        let index = counts.entry(owner).or_default();
        let (call, made) = through_call(*place);
        let values = vec![
            ("owner_id", node(owner)),
            ("index", int(*index)),
            ("text", string(text)),
            ("cause", string(cause)),
            ("cfgs", strings(cfgs)),
            ("span", span(*place)),
            ("call_id", call.map_or(DataValue::Null, node)),
            ("made_span", made),
        ];
        *index += 1;
        all.row("unread_item", values);
    }
    // Some links only the trees have, and some they share.
    let of_trees = trees.iter().flat_map(|tree| tree.tree_relations());
    let relations: BTreeSet<_> = of_trees
        .map(|link| *link.rel())
        .chain(relations.iter().copied())
        .collect();
    for relation in relations {
        let printed = format!("{relation:?}");
        let kind = printed.split(' ').next().expect("the name of the variant");
        let values = vec![
            ("relation_kind", string(kind)),
            ("source_id", node(relation.source())),
            ("target_id", node(relation.target())),
        ];
        all.row("syntax_edge", values);
    }
    all.rows
}

/// The call that an item came through, and its bytes in what that made.
fn through_call(span: ItemSpan) -> (Option<MacroCallNodeId>, DataValue) {
    match span {
        ItemSpan::Written { call, .. } => (call, DataValue::Null),
        ItemSpan::Made { call, start, end } => {
            let bytes = [start, end].map(|byte| int(byte as usize));
            (Some(call), DataValue::List(bytes.to_vec()))
        }
    }
}

/// Each item that came through a call. The parser tests check which one that is.
fn items_of_calls(graph: &mut CodeGraph) -> Vec<String> {
    let mut rows = BTreeSet::new();
    let mut add = |item: Option<AnyNodeId>, place: &mut ItemSpan| {
        let (Some(call), made) = through_call(*place) else {
            return Ok(());
        };
        let Some(item) = item.filter(|item| !matches!(item, AnyNodeId::MacroCall(_))) else {
            return Ok(());
        };
        rows.insert((item, call, made));
        Ok::<_, ()>(())
    };
    graph.try_for_each_span(&mut add).expect("no errors");
    let mut all = Expected::default();
    for (item, call, made) in rows {
        let values = vec![
            ("item_id", node(item)),
            ("call_id", node(call)),
            ("made_span", made),
        ];
        all.row("item_of_call", values);
    }
    all.rows
}

/// Takes out the lists that repeat `item_of_call` and `outer_id`, read the other way.
fn assert_ways_back(tables: &Tables, call: &mut BTreeMap<String, DataValue>) {
    for (column, table, link, id) in [
        ("item_ids", "item_of_call", "call_id", "item_id"),
        ("inner_ids", "macro_call", "outer_id", "id"),
    ] {
        let rows = tables.of(table).iter();
        let rows = rows.filter(|row| row[link] == call["id"]);
        let expected = rows.map(|row| to_uuid(&row[id]).expect("an ID"));
        let expected = expected.sorted().map(uuid).collect();
        assert_eq!(call.remove(column), Some(DataValue::List(expected)));
    }
}

fn stored(tables: &Tables) -> Vec<String> {
    let mut rows = Vec::new();
    for table in TABLES.into_iter().chain(OTHER_GENERICS) {
        for row in tables.of(table) {
            let mut row = row.clone();
            if table == "macro_call" {
                assert_ways_back(tables, &mut row);
            }
            put(&mut rows, table, row);
        }
    }
    for row in tables.of("syntax_edge") {
        let mut row = row.clone();
        // These two repeat the kind of the relation. `source_to_rows` has each of them.
        assert!(row.remove("source_kind").is_some() && row.remove("target_kind").is_some());
        put(&mut rows, "syntax_edge", row);
    }
    rows
}

/// `type_user` is the way back from an item to those that name it in a type, read here from the use down to the item.
fn type_users(tables: &Tables) -> Vec<String> {
    let id = |value: &DataValue| to_uuid(value).expect("an ID");
    let text = |value: &DataValue| value.get_str().expect("text").to_string();
    let links = |table: &str, from: &str, to: &str| {
        let rows = tables.of(table).iter();
        rows.map(|row| (id(&row[from]), (id(&row[to]), row.clone())))
            .into_group_map()
    };
    let inside = links("type_contains", "parent_type_id", "child_type_id");
    let mut named = links("type_relation", "source_id", "target_id");
    // A type that leads to another package has its users under its own ID
    for row in tables.of("outside_name") {
        let source = id(&row["source_id"]);
        if text(&row["kind"]) != "Import" {
            named.insert(source, vec![(source, row.clone())]);
        }
    }
    let mut nearest = BTreeMap::new();
    for row in tables.of("type_use") {
        let mut types = vec![(id(&row["root_type_id"]), 0_i64, false)];
        while let Some((ty, depth, through)) = types.pop() {
            for (item, _) in named.get(&ty).into_iter().flatten() {
                let user = (*item, text(&row["role"]), id(&row["owner_id"]));
                let found = nearest.entry(user).or_insert((depth, false));
                *found = (found.0.min(depth), found.1 || through && depth == 1);
            }
            for (inner, link) in inside.get(&ty).into_iter().flatten() {
                let wraps =
                    ["Referenced", "Pointee", "Inner"].contains(&text(&link["kind"]).as_str());
                types.push((*inner, depth + 1, wraps));
            }
        }
    }
    let mut rows = Vec::new();
    for ((item, role, owner), (depth, through)) in nearest {
        let row = [
            ("target_id", uuid(item)),
            ("role", role.into()),
            ("owner_id", uuid(owner)),
            ("depth", depth.into()),
            ("through", through.into()),
        ];
        let row = row.map(|(column, value)| (column.to_string(), value));
        put(&mut rows, "type_user", row);
    }
    rows
}

/// The rows of `left` that `right` does not have, each counted.
fn without(left: &[String], right: &[String]) -> Vec<String> {
    let mut right: Vec<_> = right.iter().collect();
    right.sort();
    let mut left: Vec<_> = left.iter().collect();
    left.sort();
    let mut right = right.into_iter().peekable();
    let mut only = Vec::new();
    for row in left {
        while right.next_if(|other| *other < row).is_some() {}
        if right.next_if(|other| *other == row).is_none() {
            only.push(row.clone());
        }
    }
    only
}

fn assert_stored(root: &Path) -> Tables {
    let fixture = root.display();
    let mut output = syn_parser::try_run_phases_and_merge(root).expect("parsed");
    let trees = output.extract_module_trees();
    let mut graph = output.extract_merged_graph().expect("a graph");
    let made = items_of_calls(&mut graph.graph);
    let mut expected = expected(&graph.graph, &trees, graph.crate_namespace);
    expected.extend(types_as_rows::expected(&graph.graph));
    expected.extend(made);
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    let tables = Tables::read(&db);
    expected.extend(type_users(&tables));
    let mut stored = stored(&tables);
    stored.extend(types_as_rows::stored(&tables));
    let (lost, extra) = (without(&expected, &stored), without(&stored, &expected));
    assert!(
        lost.is_empty() && extra.is_empty(),
        "{fixture}: {} rows expected, {} stored\nnot stored ({}):\n  {}\nnot expected ({}):\n  {}",
        expected.len(),
        stored.len(),
        lost.len(),
        lost.join("\n  "),
        extra.len(),
        extra.join("\n  ")
    );
    tables
}

#[test]
fn every_value_of_every_node_is_stored() {
    let folders = std::fs::read_dir(fixtures_crates_dir()).expect("fixtures");
    let folders = folders.map(|entry| entry.expect("entry").path());
    let packages: Vec<_> = folders
        .filter(|folder| folder.join("Cargo.toml").exists())
        .collect();
    assert!(!packages.is_empty());
    for package in packages {
        assert_stored(&package);
    }
}

#[test]
fn a_call_and_its_items_are_stored() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let folder = std::fs::canonicalize(folder.path()).expect("folder");
    let root = folder.join("made");
    std::fs::create_dir_all(root.join("src")).expect("folder");
    std::fs::create_dir_all(folder.join("tools/src")).expect("folder");
    let manifest = "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
        [dependencies]\ntools = { path = \"../tools\" }\ngone = { path = \"../gone\" }\n";
    let tools = "[package]\nname = \"tools\"\nversion = \"0.2.0\"\nedition = \"2021\"\n";
    let lamps = "#[macro_export]\nmacro_rules! light { () => { struct Light; } }\n";
    let source = r#"
macro_rules! lamp { ($name:ident) => { struct $name; impl $name { fn glow(&self) {} } }; }
macro_rules! lamps { ($($name:ident)*) => { $( lamp!($name); )* }; }
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
#[cfg(unix)]
lamps!(Desk Floor);
as_is! { fn written() {} }
tools::light!();
include!("parts.rs");
absent!();
gone::lamp!();
as_is!(1);
"#;
    for (path, text) in [
        ("Cargo.toml", manifest),
        ("src/lib.rs", source),
        (
            "src/parts.rs",
            "// A comment\n\nstruct Part;\nstruct Other { }",
        ),
        ("../tools/Cargo.toml", tools),
        ("../tools/src/lib.rs", lamps),
    ] {
        std::fs::write(root.join(path), text).expect("write file");
    }
    let tables = assert_stored(&root);

    let calls = tables.of("macro_call");
    let id_of = |path: &str| {
        let call = calls.iter().find(|call| call["path"] == string(path));
        call.expect("the call")["id"].clone()
    };
    let paths = calls.iter().map(|call| call["path"].clone());
    let expected = [
        "absent",
        "as_is",
        "as_is",
        "gone::lamp",
        "include",
        "lamp",
        "lamp",
        "lamps",
        "tools::light",
    ];
    assert_eq!(paths.sorted().collect_vec(), expected.map(string));
    let from_tools = calls
        .iter()
        .filter(|call| call["macro_package"] != DataValue::Null);
    let from_tools = from_tools.map(|call| (&call["path"], &call["macro_package"]));
    let expected = (&string("tools::light"), &string("tools 0.2.0"));
    assert_eq!(from_tools.collect_vec(), [expected]);
    let used = tables.of("used_macro").iter();
    let roots = used.map(|used| used["package_root"].clone());
    let tools_root = string(&folder.join("tools").display().to_string());
    assert_eq!(roots.filter(|root| *root == tools_root).count(), 1);
    let gaps = tables.of("macro_gap").iter();
    let gaps = gaps.map(|gap| [&gap["cause"], &gap["package"]].map(Clone::clone));
    let expected = [
        [string("Call"), DataValue::Null],
        [string("NotFound"), DataValue::Null],
        [string("NotOnDisk"), string("gone")],
    ];
    assert_eq!(gaps.sorted().collect_vec(), expected);
    for call in calls.iter().filter(|call| call["path"] == string("lamp")) {
        assert_eq!(call["outer_id"], id_of("lamps"));
        assert_eq!(call["span"], DataValue::Null);
        // A struct, an impl and a method
        let items = tables.of("item_of_call").iter();
        assert_eq!(items.filter(|row| row["call_id"] == call["id"]).count(), 3);
    }
    let brought = calls
        .iter()
        .filter(|call| call["included_path"] != DataValue::Null);
    let brought =
        brought.map(|call| ["path", "included_path", "made_text"].map(|name| call[name].clone()));
    let file = root.join("src/parts.rs").display().to_string();
    let expected = [
        string("include"),
        string(&file),
        string("struct Part;\nstruct Other { }"),
    ];
    assert_eq!(brought.collect_vec(), [expected]);
    let lines = [[0, 3], [13, 4]].map(|line| DataValue::List(line.map(int).to_vec()));
    let found = tables.of("included_file").iter().map(|row| &row["lines"]);
    assert_eq!(found.collect_vec(), [&DataValue::List(lines.to_vec())]);
    let written = tables.of("function").iter();
    let written = written.map(|row| &row["id"]).next().expect("`written`");
    let of_call = tables.of("item_of_call").iter();
    let of_call = of_call
        .filter(|row| row["item_id"] == *written)
        .collect_vec();
    assert_eq!(of_call.len(), 1);
    assert_eq!(of_call[0]["call_id"], id_of("as_is"));
    assert_eq!(of_call[0]["made_span"], DataValue::Null);
}

#[test]
fn a_call_in_a_type_is_stored_with_the_type_it_makes() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = std::fs::canonicalize(folder.path()).expect("folder");
    std::fs::create_dir(root.join("src")).expect("folder");
    let manifest = "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let source = "
macro_rules! byte { () => { u8 }; (two) => { 1 + 1 }; }
pub struct Lamp { light: Vec<byte!()> }
pub type Lost = byte!(two);
";
    std::fs::write(root.join("Cargo.toml"), manifest).expect("write file");
    std::fs::write(root.join("src/lib.rs"), source).expect("write file");
    let tables = assert_stored(&root);

    let calls = tables.of("macro_call");
    let of_item = |table: &str| {
        let owner = &tables.of(table)[0]["id"];
        let call = calls.iter().find(|call| call["owner_id"] == *owner);
        call.expect("the call")
    };
    assert!(calls.iter().all(|call| call["place"] == string("Type")));
    let made = &of_item("struct")["type_id"];
    let named = tables.of("named_type").iter();
    let byte = named.filter(|row| row["type_id"] == *made).collect_vec();
    assert_eq!(byte.len(), 1);
    assert_eq!(byte[0]["path"], DataValue::List(vec![string("u8")]));

    let lost = of_item("type_alias");
    assert_eq!(lost["type_id"], DataValue::Null);
    let gaps = tables.of("macro_gap");
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0]["call_id"], lost["id"]);
    assert_eq!(gaps[0]["cause"], string("Type"));
}

/// `crate::Lamp` in a file that the library and the program share is an item of each.
#[test]
fn a_file_of_two_targets_belongs_to_the_types_of_both() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = std::fs::canonicalize(folder.path()).expect("folder");
    std::fs::create_dir(root.join("src")).expect("folder");
    let manifest = "[package]\nname = \"two\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    for (path, text) in [
        ("Cargo.toml", manifest),
        ("src/lib.rs", "pub struct Lamp;\nmod shared;\n"),
        ("src/main.rs", "struct Lamp;\nmod shared;\nfn main() {}\n"),
        (
            "src/shared.rs",
            "impl crate::Lamp { pub fn glow(&self) {} }\n",
        ),
    ] {
        std::fs::write(root.join(path), text).expect("write file");
    }
    let tables = assert_stored(&root);
    let impls = tables.of("type_user").iter();
    let impls = impls.filter(|user| user["role"].get_str() == Some("ImplSelf"));
    assert_eq!(impls.count(), 2);
}

/// Each word in front of an item, and what the parser cannot read, in the file and in what a macro makes.
#[test]
fn headers_and_unread_items_are_stored() {
    let source = r#"
pub const unsafe extern "C" fn all(first: u8, rest: ...) {}
pub async fn later() {}
extern fn plain() {}
extern "system" { fn print(format: *const u8, ...); }
pub struct Bus;
pub unsafe trait Danger { unsafe fn risk(&self); }
unsafe impl Danger for Bus { unsafe fn risk(&self) {} }
impl Bus { async fn send(&self); const LIMIT: u8; const ALSO: u8; }
auto trait Marker {}
macro_rules! short { ($name:ident) => { trait $name = Send; } }
#[cfg(unix)]
short!(Quick);
mod lost;
"#;
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = std::fs::canonicalize(folder.path()).expect("folder");
    std::fs::create_dir(root.join("src")).expect("folder");
    let manifest = "[package]\nname = \"words\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(root.join("Cargo.toml"), manifest).expect("write file");
    std::fs::write(root.join("src/lib.rs"), source).expect("write file");
    let tables = assert_stored(&root);

    let of_fn = [
        "is_const",
        "is_async",
        "is_unsafe",
        "is_extern",
        "is_variadic",
    ];
    let of_trait = ["is_unsafe", "is_auto"];
    let words = |table: &str, name: &str, columns: &[&str]| {
        let mut rows = tables.of(table).iter();
        let row = rows.find(|row| row["name"] == string(name));
        let row = row.expect("the item");
        let is_true = |column: &&&str| row[**column] == DataValue::from(true);
        columns.iter().filter(is_true).join(" ")
    };
    for (table, name, columns, expected) in [
        (
            "function",
            "all",
            &of_fn[..],
            "is_const is_unsafe is_extern is_variadic",
        ),
        ("function", "later", &of_fn, "is_async"),
        ("function", "plain", &of_fn, "is_extern"),
        (
            "function",
            "print",
            &of_fn,
            "is_unsafe is_extern is_variadic",
        ),
        ("method", "risk", &of_fn, "is_unsafe"),
        ("method", "send", &of_fn, "is_async"),
        ("trait", "Danger", &of_trait, "is_unsafe"),
        ("trait", "Marker", &of_trait, "is_auto"),
    ] {
        assert_eq!(words(table, name, columns), expected, "{name}");
    }
    let names = tables.of("function").iter();
    let names = names.map(|row| ["name", "abi", "variadic_name"].map(|column| row[column].clone()));
    let expected = [
        [string("all"), string("C"), string("rest")],
        [string("later"), DataValue::Null, DataValue::Null],
        [string("plain"), DataValue::Null, DataValue::Null],
        [string("print"), string("system"), DataValue::Null],
    ];
    assert_eq!(names.sorted().collect_vec(), expected);

    let unread = tables.of("unread_item").iter();
    let unread = unread.map(|row| {
        let is_written = row["call_id"] == DataValue::Null;
        (row["text"].clone(), row["index"].clone(), is_written)
    });
    let expected = [
        (string("const ALSO : u8 ;"), int(1), true),
        (string("const LIMIT : u8 ;"), int(0), true),
        (string("mod lost ;"), int(1), true),
        (string("trait Quick = Send ;"), int(0), false),
    ];
    assert_eq!(unread.sorted().collect_vec(), expected);
}

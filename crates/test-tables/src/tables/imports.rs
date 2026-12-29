//! The names that `use` and `extern crate` bring in.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::Src;
use syn_parser::parser::nodes::{ExpectedImportNode, ImportKind, ImportNode};
use syn_parser::parser::types::VisibilityKind::*;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static IMPORTS: LazyLock<Table<ImportNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// A name in `fixture_nodes/src/imports.rs`. The rows of other files write out what differs. `ident` is what the ID is
/// made from: the path as it is written, with the new name after it if there is one, and `{self}` or `*` at the end.
/// Of `extern crate` it is `name as name`.
const NODES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/imports.rs",
    ident: "",
    expected_path: &["crate", "imports"],
    item_kind: ItemKind::Import,
    expected_cfg: None,
};
const SUB: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "imports", "sub_imports"],
    ..NODES
};
const RETURNS: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_types",
    relative_file_path: "src/func/return_types.rs",
    expected_path: &["crate", "func", "return_types"],
    ..NODES
};
const RETURNS_INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "func", "return_types", "restricted_duplicate"],
    ..RETURNS
};
const RARE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    ..NODES
};

/// A private `use` without a new name and without conditions. A row writes out what differs. A path that starts with
/// `::` has an empty first name.
fn plain(path: &[&'static str], name: &'static str, span: Src) -> ExpectedImportNode {
    ExpectedImportNode {
        span,
        source_path: path.to_vec(),
        kind: ImportKind::UseStatement(Inherited),
        visible_name: name,
        original_name: None,
        is_glob: false,
        is_self_import: false,
        cfgs: vec![],
    }
}

/// `part` is what the span covers. The text around it is there once in the file.
fn part(around: &'static str, part: &'static str) -> Src {
    Src::Part { around, part }
}

fn rows() -> Vec<Row<ImportNode>> {
    vec![
        row(
            "crate::imports::TupleStruct",
            ParanoidArgs {
                ident: "crate::structs::TupleStruct",
                ..NODES
            },
            plain(
                &["crate", "structs", "TupleStruct"],
                "TupleStruct",
                part(
                    "use crate::structs::{TupleStruct, UnitStruct};",
                    "TupleStruct",
                ),
            ),
        ),
        row(
            "crate::imports::HashMap",
            ParanoidArgs {
                ident: "std::collections::HashMap",
                ..NODES
            },
            plain(
                &["std", "collections", "HashMap"],
                "HashMap",
                part("use std::collections::HashMap;", "HashMap"),
            ),
        ),
        row(
            "crate::imports::fmt",
            ParanoidArgs {
                ident: "std::fmt",
                ..NODES
            },
            plain(&["std", "fmt"], "fmt", part("use std::fmt;", "fmt")),
        ),
        row(
            "crate::imports::Arc",
            ParanoidArgs {
                ident: "std::sync::Arc",
                ..NODES
            },
            plain(
                &["std", "sync", "Arc"],
                "Arc",
                part("use std::sync::Arc; // Importing a module", "Arc"),
            ),
        ),
        row(
            "crate::imports::MySimpleStruct",
            ParanoidArgs {
                ident: "crate::structs::SampleStruct::MySimpleStruct",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("SampleStruct"),
                ..plain(
                    &["crate", "structs", "SampleStruct"],
                    "MySimpleStruct",
                    part(
                        "use crate::structs::SampleStruct as MySimpleStruct;",
                        "SampleStruct as MySimpleStruct",
                    ),
                )
            },
        ),
        row(
            "crate::imports::IoResult",
            ParanoidArgs {
                ident: "std::io::Result::IoResult",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("Result"),
                ..plain(
                    &["std", "io", "Result"],
                    "IoResult",
                    part("use std::io::Result as IoResult;", "Result as IoResult"),
                )
            },
        ),
        row(
            "crate::imports::EnumWithData",
            ParanoidArgs {
                ident: "crate::enums::EnumWithData",
                ..NODES
            },
            plain(
                &["crate", "enums", "EnumWithData"],
                "EnumWithData",
                part("enums::{EnumWithData, SampleEnum1}", "EnumWithData"),
            ),
        ),
        row(
            "crate::imports::SampleEnum1",
            ParanoidArgs {
                ident: "crate::enums::SampleEnum1",
                ..NODES
            },
            plain(
                &["crate", "enums", "SampleEnum1"],
                "SampleEnum1",
                part("enums::{EnumWithData, SampleEnum1}", "SampleEnum1"),
            ),
        ),
        row(
            "crate::imports::MyGenTrait",
            ParanoidArgs {
                ident: "crate::traits::GenericTrait::MyGenTrait",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("GenericTrait"),
                ..plain(
                    &["crate", "traits", "GenericTrait"],
                    "MyGenTrait",
                    part(
                        "traits::{GenericTrait as MyGenTrait, SimpleTrait}",
                        "GenericTrait as MyGenTrait",
                    ),
                )
            },
        ),
        row(
            "crate::imports::SimpleTrait",
            ParanoidArgs {
                ident: "crate::traits::SimpleTrait",
                ..NODES
            },
            plain(
                &["crate", "traits", "SimpleTrait"],
                "SimpleTrait",
                part(
                    "traits::{GenericTrait as MyGenTrait, SimpleTrait}",
                    "SimpleTrait",
                ),
            ),
        ),
        row(
            "crate::imports::CrateVisibleStruct",
            ParanoidArgs {
                ident: "crate::structs::SampleStruct::CrateVisibleStruct",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("SampleStruct"),
                kind: ImportKind::UseStatement(Crate),
                ..plain(
                    &["crate", "structs", "SampleStruct"],
                    "CrateVisibleStruct",
                    part(
                        "use crate::structs::SampleStruct as CrateVisibleStruct;",
                        "SampleStruct as CrateVisibleStruct",
                    ),
                )
            },
        ),
        row(
            "crate::imports::sub_imports::restricted_scope::RestrictedTraitAlias",
            ParanoidArgs {
                ident: "crate::traits::SimpleTrait::RestrictedTraitAlias",
                expected_path: &["crate", "imports", "sub_imports", "restricted_scope"],
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("SimpleTrait"),
                kind: ImportKind::UseStatement(Restricted(vec![
                    "crate".into(),
                    "imports".into(),
                    "sub_imports".into(),
                    "restricted_scope".into(),
                ])),
                ..plain(
                    &["crate", "traits", "SimpleTrait"],
                    "RestrictedTraitAlias",
                    part(
                        "use crate::traits::SimpleTrait as RestrictedTraitAlias;",
                        "SimpleTrait as RestrictedTraitAlias",
                    ),
                )
            },
        ),
        row(
            "crate::imports::CfgStructAlias",
            ParanoidArgs {
                ident: "crate::structs::CfgOnlyStruct::CfgStructAlias",
                expected_cfg: Some(&["feature = \"fixture_nodes_cfg\""]),
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("CfgOnlyStruct"),
                cfgs: vec!["feature = \"fixture_nodes_cfg\""],
                ..plain(
                    &["crate", "structs", "CfgOnlyStruct"],
                    "CfgStructAlias",
                    part(
                        "use crate::structs::CfgOnlyStruct as CfgStructAlias;",
                        "CfgOnlyStruct as CfgStructAlias",
                    ),
                )
            },
        ),
        row(
            "crate::imports::CfgTraitAlias",
            ParanoidArgs {
                ident: "crate::traits::SimpleTrait::CfgTraitAlias",
                expected_cfg: Some(&["feature = \"fixture_nodes_cfg\""]),
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("SimpleTrait"),
                kind: ImportKind::UseStatement(Public),
                cfgs: vec!["feature = \"fixture_nodes_cfg\""],
                ..plain(
                    &["crate", "traits", "SimpleTrait"],
                    "CfgTraitAlias",
                    part(
                        "pub use crate::traits::SimpleTrait as CfgTraitAlias;",
                        "SimpleTrait as CfgTraitAlias",
                    ),
                )
            },
        ),
        row(
            "crate::imports::UnitStruct",
            ParanoidArgs {
                ident: "crate::structs::UnitStruct",
                ..NODES
            },
            plain(
                &["crate", "structs", "UnitStruct"],
                "UnitStruct",
                part(
                    "use crate::structs::{TupleStruct, UnitStruct};",
                    "UnitStruct",
                ),
            ),
        ),
        row(
            "crate::imports::EnumVariant1",
            ParanoidArgs {
                ident: "crate::enums::SampleEnum1::Variant1::EnumVariant1",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("Variant1"),
                ..plain(
                    &["crate", "enums", "SampleEnum1", "Variant1"],
                    "EnumVariant1",
                    part(
                        "use crate::enums::SampleEnum1::Variant1 as EnumVariant1;",
                        "Variant1 as EnumVariant1",
                    ),
                )
            },
        ),
        row(
            "crate::imports::TOP_LEVEL_BOOL",
            ParanoidArgs {
                ident: "crate::const_static::TOP_LEVEL_BOOL",
                ..NODES
            },
            plain(
                &["crate", "const_static", "TOP_LEVEL_BOOL"],
                "TOP_LEVEL_BOOL",
                part("use crate::const_static::TOP_LEVEL_BOOL;", "TOP_LEVEL_BOOL"),
            ),
        ),
        row(
            "crate::imports::TOP_LEVEL_COUNTER",
            ParanoidArgs {
                ident: "crate::const_static::TOP_LEVEL_COUNTER",
                ..NODES
            },
            plain(
                &["crate", "const_static", "TOP_LEVEL_COUNTER"],
                "TOP_LEVEL_COUNTER",
                part(
                    "use crate::const_static::TOP_LEVEL_COUNTER;",
                    "TOP_LEVEL_COUNTER",
                ),
            ),
        ),
        row(
            "crate::imports::IntOrFloat",
            ParanoidArgs {
                ident: "crate::unions::IntOrFloat",
                ..NODES
            },
            plain(
                &["crate", "unions", "IntOrFloat"],
                "IntOrFloat",
                part("use crate::unions::IntOrFloat;", "IntOrFloat"),
            ),
        ),
        row(
            "crate::imports::documented_macro",
            ParanoidArgs {
                ident: "crate::macros::documented_macro",
                ..NODES
            },
            plain(
                &["crate", "macros", "documented_macro"],
                "documented_macro",
                part("use crate::macros::documented_macro;", "documented_macro"),
            ),
        ),
        row(
            "crate::imports::TraitsMod",
            ParanoidArgs {
                ident: "crate::traits::TraitsMod",
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("traits"),
                kind: ImportKind::UseStatement(Public),
                ..plain(
                    &["crate", "traits"],
                    "TraitsMod",
                    part("pub use crate::traits as TraitsMod;", "traits as TraitsMod"),
                )
            },
        ),
        // The path and the name are those of the module that `self` stands for.
        row(
            "crate::imports::fs",
            ParanoidArgs {
                ident: "std::fs::{self}",
                ..NODES
            },
            ExpectedImportNode {
                is_self_import: true,
                ..plain(&["std", "fs"], "fs", part("fs::{self, File}", "self"))
            },
        ),
        row(
            "crate::imports::File",
            ParanoidArgs {
                ident: "std::fs::File",
                ..NODES
            },
            plain(
                &["std", "fs", "File"],
                "File",
                part("fs::{self, File}", "File"),
            ),
        ),
        row(
            "crate::imports::Path",
            ParanoidArgs {
                ident: "std::path::Path",
                ..NODES
            },
            plain(
                &["std", "path", "Path"],
                "Path",
                part("path::{Path,", "Path"),
            ),
        ),
        row(
            "crate::imports::PathBuf",
            ParanoidArgs {
                ident: "std::path::PathBuf",
                ..NODES
            },
            plain(
                &["std", "path", "PathBuf"],
                "PathBuf",
                part("path::{Path, PathBuf}", "PathBuf"),
            ),
        ),
        // The name of a glob import is its whole path.
        row(
            "crate::imports::traits_glob",
            ParanoidArgs {
                ident: "crate::traits::*",
                ..NODES
            },
            ExpectedImportNode {
                is_glob: true,
                ..plain(
                    &["crate", "traits"],
                    "crate::traits::*",
                    part("use crate::traits::*;", "*"),
                )
            },
        ),
        row(
            "crate::imports::env_glob",
            ParanoidArgs {
                ident: "std::env::*",
                ..NODES
            },
            ExpectedImportNode {
                is_glob: true,
                ..plain(
                    &["std", "env"],
                    "std::env::*",
                    part("use std::env::*;", "*"),
                )
            },
        ),
        row(
            "crate::imports::SubItem",
            ParanoidArgs {
                ident: "self::sub_imports::SubItem",
                ..NODES
            },
            plain(
                &["self", "sub_imports", "SubItem"],
                "SubItem",
                part("use self::sub_imports::SubItem;", "SubItem"),
            ),
        ),
        row(
            "crate::imports::AttributedStruct",
            ParanoidArgs {
                ident: "super::structs::AttributedStruct",
                ..NODES
            },
            plain(
                &["super", "structs", "AttributedStruct"],
                "AttributedStruct",
                part("use super::structs::AttributedStruct;", "AttributedStruct"),
            ),
        ),
        row(
            "crate::imports::SimpleId",
            ParanoidArgs {
                ident: "crate::type_alias::SimpleId",
                ..NODES
            },
            plain(
                &["crate", "type_alias", "SimpleId"],
                "SimpleId",
                part("use crate::type_alias::SimpleId;", "SimpleId"),
            ),
        ),
        row(
            "crate::imports::Duration",
            ParanoidArgs {
                ident: "::std::time::Duration",
                ..NODES
            },
            plain(
                &["", "std", "time", "Duration"],
                "Duration",
                part("use ::std::time::Duration;", "Duration"),
            ),
        ),
        // The span of an `extern crate` is that of the whole item.
        row(
            "crate::imports::serde_extern",
            ParanoidArgs {
                ident: "serde as serde",
                item_kind: ItemKind::ExternCrate,
                ..NODES
            },
            ExpectedImportNode {
                kind: ImportKind::ExternCrate,
                ..plain(&["serde"], "serde", Src::Whole("extern crate serde;"))
            },
        ),
        row(
            "crate::imports::SerdeAlias",
            ParanoidArgs {
                ident: "serde as SerdeAlias",
                item_kind: ItemKind::ExternCrate,
                ..NODES
            },
            ExpectedImportNode {
                kind: ImportKind::ExternCrate,
                original_name: Some("serde"),
                ..plain(
                    &["serde"],
                    "SerdeAlias",
                    Src::Whole("extern crate serde as SerdeAlias;"),
                )
            },
        ),
        row(
            "crate::imports::trait_chain::ChainPublicTraitAlias",
            ParanoidArgs {
                ident: "super::trait_chain_stage::StageOneTraitAlias::ChainPublicTraitAlias",
                expected_path: &["crate", "imports", "trait_chain"],
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("StageOneTraitAlias"),
                kind: ImportKind::UseStatement(Public),
                ..plain(
                    &["super", "trait_chain_stage", "StageOneTraitAlias"],
                    "ChainPublicTraitAlias",
                    part(
                        "use super::trait_chain_stage::StageOneTraitAlias as ChainPublicTraitAlias;",
                        "StageOneTraitAlias as ChainPublicTraitAlias",
                    ),
                )
            },
        ),
        row(
            "crate::imports::trait_chain_stage::StageOneTraitAlias",
            ParanoidArgs {
                ident: "crate::traits::SimpleTrait::StageOneTraitAlias",
                expected_path: &["crate", "imports", "trait_chain_stage"],
                ..NODES
            },
            ExpectedImportNode {
                original_name: Some("SimpleTrait"),
                kind: ImportKind::UseStatement(Public),
                ..plain(
                    &["crate", "traits", "SimpleTrait"],
                    "StageOneTraitAlias",
                    part(
                        "use crate::traits::SimpleTrait as StageOneTraitAlias;",
                        "SimpleTrait as StageOneTraitAlias",
                    ),
                )
            },
        ),
        row(
            "crate::imports::sub_imports::fmt",
            ParanoidArgs {
                ident: "super::fmt",
                ..SUB
            },
            plain(&["super", "fmt"], "fmt", part("use super::fmt;", "fmt")),
        ),
        row(
            "crate::imports::sub_imports::DocumentedEnum",
            ParanoidArgs {
                ident: "crate::enums::DocumentedEnum",
                ..SUB
            },
            plain(
                &["crate", "enums", "DocumentedEnum"],
                "DocumentedEnum",
                part("use crate::enums::DocumentedEnum;", "DocumentedEnum"),
            ),
        ),
        row(
            "crate::imports::sub_imports::Arc",
            ParanoidArgs {
                ident: "std::sync::Arc",
                ..SUB
            },
            plain(
                &["std", "sync", "Arc"],
                "Arc",
                part("// Import from std\n    use std::sync::Arc;", "Arc"),
            ),
        ),
        row(
            "crate::imports::sub_imports::NestedItem",
            ParanoidArgs {
                ident: "self::nested_sub::NestedItem",
                ..SUB
            },
            plain(
                &["self", "nested_sub", "NestedItem"],
                "NestedItem",
                part("use self::nested_sub::NestedItem;", "NestedItem"),
            ),
        ),
        row(
            "crate::imports::sub_imports::TupleStruct",
            ParanoidArgs {
                ident: "super::super::structs::TupleStruct",
                ..SUB
            },
            plain(
                &["super", "super", "structs", "TupleStruct"],
                "TupleStruct",
                part("use super::super::structs::TupleStruct;", "TupleStruct"),
            ),
        ),
        row(
            "crate::Debug",
            ParanoidArgs {
                ident: "std::fmt::Debug",
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                expected_path: &["crate"],
                ..NODES
            },
            plain(
                &["std", "fmt", "Debug"],
                "Debug",
                part("use std::fmt::Debug;\n\nmod func;", "Debug"),
            ),
        ),
        row(
            "crate::duplicate_names::Debug",
            ParanoidArgs {
                ident: "std::fmt::Debug",
                fixture: "fixture_types",
                relative_file_path: "src/lib.rs",
                expected_path: &["crate", "duplicate_names"],
                ..NODES
            },
            plain(
                &["std", "fmt", "Debug"],
                "Debug",
                part("mod duplicate_names {\n    use std::fmt::Debug;", "Debug"),
            ),
        ),
        row(
            "crate::func::return_types::Display",
            ParanoidArgs {
                ident: "std::fmt::Display",
                ..RETURNS
            },
            plain(
                &["std", "fmt", "Display"],
                "Display",
                part("use std::fmt::Display;\n\nuse crate", "Display"),
            ),
        ),
        row(
            "crate::func::return_types::MathOperation",
            ParanoidArgs {
                ident: "crate::MathOperation",
                ..RETURNS
            },
            plain(
                &["crate", "MathOperation"],
                "MathOperation",
                part("\n\nuse crate::{MathOperation, Point};", "MathOperation"),
            ),
        ),
        row(
            "crate::func::return_types::Point",
            ParanoidArgs {
                ident: "crate::Point",
                ..RETURNS
            },
            plain(
                &["crate", "Point"],
                "Point",
                part("\n\nuse crate::{MathOperation, Point};", "Point"),
            ),
        ),
        row(
            "crate::func::return_types::restricted_duplicate::Display",
            ParanoidArgs {
                ident: "std::fmt::Display",
                ..RETURNS_INNER
            },
            plain(
                &["std", "fmt", "Display"],
                "Display",
                part(
                    "mod restricted_duplicate {\n    use std::fmt::Display;",
                    "Display",
                ),
            ),
        ),
        row(
            "crate::func::return_types::restricted_duplicate::MathOperation",
            ParanoidArgs {
                ident: "crate::MathOperation",
                ..RETURNS_INNER
            },
            plain(
                &["crate", "MathOperation"],
                "MathOperation",
                part("    use crate::{MathOperation, Point};", "MathOperation"),
            ),
        ),
        row(
            "crate::func::return_types::restricted_duplicate::Point",
            ParanoidArgs {
                ident: "crate::Point",
                ..RETURNS_INNER
            },
            plain(
                &["crate", "Point"],
                "Point",
                part("    use crate::{MathOperation, Point};", "Point"),
            ),
        ),
        row(
            "crate::impls::Debug",
            ParanoidArgs {
                ident: "std::fmt::Debug",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls"],
                ..NODES
            },
            plain(
                &["std", "fmt", "Debug"],
                "Debug",
                part("use std::fmt::Debug;", "Debug"),
            ),
        ),
        row(
            "crate::impls::inner::SimpleStruct",
            ParanoidArgs {
                ident: "super::SimpleStruct",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls", "inner"],
                ..NODES
            },
            plain(
                &["super", "SimpleStruct"],
                "SimpleStruct",
                part("use super::{SimpleStruct, SimpleTrait};", "SimpleStruct"),
            ),
        ),
        row(
            "crate::impls::inner::SimpleTrait",
            ParanoidArgs {
                ident: "super::SimpleTrait",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls", "inner"],
                ..NODES
            },
            plain(
                &["super", "SimpleTrait"],
                "SimpleTrait",
                part("use super::{SimpleStruct, SimpleTrait};", "SimpleTrait"),
            ),
        ),
        row(
            "crate::macros::documented_macro",
            ParanoidArgs {
                ident: "crate::documented_macro",
                relative_file_path: "src/macros.rs",
                expected_path: &["crate", "macros"],
                ..NODES
            },
            ExpectedImportNode {
                kind: ImportKind::UseStatement(Public),
                ..plain(
                    &["crate", "documented_macro"],
                    "documented_macro",
                    part("pub use crate::documented_macro;\n", "documented_macro"),
                )
            },
        ),
        // The condition is that of the module.
        row(
            "crate::new_test_module::tests::super_glob",
            ParanoidArgs {
                ident: "super::*",
                relative_file_path: "src/new_test_module.rs",
                expected_path: &["crate", "new_test_module", "tests"],
                expected_cfg: Some(&["test"]),
                ..NODES
            },
            ExpectedImportNode {
                is_glob: true,
                ..plain(&["super"], "super::*", part("use super::*;", "*"))
            },
        ),
        row(
            "crate::traits::Debug",
            ParanoidArgs {
                ident: "std::fmt::Debug",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                ..NODES
            },
            plain(
                &["std", "fmt", "Debug"],
                "Debug",
                part("use std::fmt::Debug;", "Debug"),
            ),
        ),
        // `self` stands for the module `std::fmt`, as in `use std::fs::{self}`.
        row(
            "fixture_rare_items::format",
            ParanoidArgs {
                ident: "std::fmt::self::format",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedImportNode {
                original_name: Some("self"),
                kind: ImportKind::UseStatement(Restricted(vec![
                    "crate".to_string(),
                    "imports".to_string(),
                ])),
                is_self_import: true,
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    &["std", "fmt"],
                    "format",
                    part("fmt::{self as format, Write as _}", "self as format"),
                )
            },
        )
        .known_fault(
            "source_path[2]",
            "\"self\"",
            "a renamed `self` stays in the path",
        )
        .known_fault("is_self_import", "false", "only seen without a new name"),
        row(
            "fixture_rare_items::Write",
            ParanoidArgs {
                ident: "std::fmt::Write::_",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedImportNode {
                original_name: Some("Write"),
                kind: ImportKind::UseStatement(Restricted(vec![
                    "crate".to_string(),
                    "imports".to_string(),
                ])),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    &["std", "fmt", "Write"],
                    "_",
                    part("fmt::{self as format, Write as _}", "Write as _"),
                )
            },
        ),
        row(
            "fixture_rare_items::io_glob",
            ParanoidArgs {
                ident: "std::io::*",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedImportNode {
                is_glob: true,
                kind: ImportKind::UseStatement(Restricted(vec![
                    "crate".to_string(),
                    "imports".to_string(),
                ])),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(&["std", "io"], "std::io::*", part("io::*", "*"))
            },
        ),
        row(
            "fixture_rare_items::sync",
            ParanoidArgs {
                ident: "::std::sync::{self}",
                ..RARE
            },
            ExpectedImportNode {
                is_self_import: true,
                ..plain(
                    &["", "std", "sync"],
                    "sync",
                    part("use ::std::sync::{self};", "self"),
                )
            },
        ),
        row(
            "fixture_rare_items::base",
            ParanoidArgs {
                ident: "core as base",
                item_kind: ItemKind::ExternCrate,
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedImportNode {
                kind: ImportKind::ExternCrate,
                original_name: Some("core"),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    &["core"],
                    "base",
                    Src::Whole("#[cfg(not(feature = \"absent\"))]\nextern crate core as base;"),
                )
            },
        ),
        row(
            "fixture_rare_items::own",
            ParanoidArgs {
                ident: "self as own",
                item_kind: ItemKind::ExternCrate,
                ..RARE
            },
            ExpectedImportNode {
                kind: ImportKind::ExternCrate,
                original_name: Some("self"),
                ..plain(&["self"], "own", Src::Whole("extern crate self as own;"))
            },
        ),
    ]
}

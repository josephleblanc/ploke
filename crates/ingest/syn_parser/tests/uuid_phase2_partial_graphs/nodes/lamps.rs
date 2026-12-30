//! Every item of `fixture_lamps`, whose stored rows `ploke-db` checks (`source_to_rows`).

use super::fixture_items::{
    alias_row, declared, file, function_row, import_row, inline, struct_row, trait_row,
};
use crate::common::item_rows;
use crate::common::rows::*;
use crate::common::{AssocOwner, AssocParanoidArgs, ParanoidArgs};
use ploke_core::ItemKind;
use syn_parser::parser::nodes::expected::ExpectedGenericParam;
use syn_parser::parser::nodes::*;
use syn_parser::parser::types::VisibilityKind::{Crate, Inherited, Public, Restricted};

const LIB: &str = "src/lib.rs";
const SHAPES: &str = "src/shapes.rs";
const ROOT: &[&str] = &["crate"];
const IN_SHAPES: &[&str] = &["crate", "shapes"];
const IN_INNER: &[&str] = &["crate", "shapes", "inner"];
const NOT_DIM: &str = "not (feature = \"dim\")";

const fn at(
    item_kind: ItemKind,
    relative_file_path: &'static str,
    expected_path: &'static [&'static str],
    ident: &'static str,
) -> ParanoidArgs<'static> {
    ParanoidArgs {
        fixture: "fixture_lamps",
        relative_file_path,
        expected_path,
        ident,
        item_kind,
        expected_cfg: None,
    }
}

/// `impl Lamp`
const LAMP: AssocOwner = AssocOwner::Impl { span: (390, 552) };
/// `impl Bits`
const BITS: AssocOwner = AssocOwner::Impl { span: (1383, 1429) };
/// `impl Form for Lamp`
const FORM: AssocOwner = AssocOwner::Impl { span: (553, 682) };

const fn in_impl(owner: AssocOwner<'static>, ident: &'static str) -> AssocParanoidArgs<'static> {
    AssocParanoidArgs {
        fixture: "fixture_lamps",
        relative_file_path: LIB,
        expected_path: ROOT,
        owner,
        ident,
        expected_cfg: None,
    }
}

const fn in_shade(ident: &'static str) -> AssocParanoidArgs<'static> {
    in_impl(
        AssocOwner::Trait {
            trait_name: "Shade",
        },
        ident,
    )
}

const fn in_shape(ident: &'static str) -> AssocParanoidArgs<'static> {
    AssocParanoidArgs {
        relative_file_path: SHAPES,
        expected_path: IN_SHAPES,
        ..in_impl(
            AssocOwner::Trait {
                trait_name: "Shape",
            },
            ident,
        )
    }
}

item_rows! {
    MODULES: ModuleNode, as_module;
    root: at(ItemKind::Module, LIB, &[], "crate") => ExpectedModuleNode {
        path: vec!["crate"],
        visibility: Public,
        // Also counts `hidden`, which is inside `const _`.
        ..file(
            "crate",
            "fixture_lamps/src/lib.rs",
            vec!["Form", "shapes::*", "inner", "Nothing", "base", "Off"],
            (23, vec![], true),
        )
    },
    declares_shapes: at(ItemKind::Module, LIB, ROOT, "shapes") => ExpectedModuleNode {
        docstring: Some("Outlines."),
        ..declared("shapes", "/// Outlines.\npub mod shapes;")
    },
    declares_placed: at(ItemKind::Module, LIB, ROOT, "placed") => ExpectedModuleNode {
        visibility: Inherited,
        attributes: vec![Attribute { value: Some("odd/place.rs".to_string()), ..attribute("path", &[]) }],
        ..declared("placed", "#[path = \"odd/place.rs\"]\nmod placed;")
    },
    file_shapes: at(ItemKind::Module, SHAPES, ROOT, "shapes")
        => file("shapes", "fixture_lamps/src/shapes.rs", vec![], (2, vec![], false)),
    // Linking gives this file its name from `mod placed;`.
    file_placed: at(ItemKind::Module, "src/odd/place.rs", &["crate", "odd"], "place") => ExpectedModuleNode {
        path: vec!["crate", "odd", "place"],
        ..file("place", "fixture_lamps/src/odd/place.rs", vec![], (3, vec![], false))
    },
    inline_inner: at(ItemKind::Module, SHAPES, IN_SHAPES, "inner") => ExpectedModuleNode {
        docstring: Some("Hidden."),
        ..inline(
            vec!["crate", "shapes", "inner"],
            Crate,
            text("/// Hidden.\npub(crate) mod inner {", "\n}"),
            vec![],
            3,
        )
    },
}

item_rows! {
    USES: ImportNode, as_import;
    renamed: at(ItemKind::Import, LIB, ROOT, "shapes::Shape::Form") => ExpectedImportNode {
        visible_name: "Form",
        original_name: Some("Shape"),
        ..import_row(vec!["shapes", "Shape"], Crate, whole("Shape as Form"))
    },
    glob: at(ItemKind::Import, LIB, ROOT, "shapes::*") => ExpectedImportNode {
        visible_name: "shapes::*",
        is_glob: true,
        ..import_row(vec!["shapes"], Inherited, whole("*").after("use shapes::"))
    },
    itself: at(ItemKind::Import, LIB, ROOT, "shapes::inner::{self}") => ExpectedImportNode {
        is_self_import: true,
        ..import_row(vec!["shapes", "inner"], Inherited, whole("self").after("use shapes::inner::{"))
    },
    renamed_in_group: at(ItemKind::Import, LIB, ROOT, "shapes::inner::Unit::Nothing") => ExpectedImportNode {
        visible_name: "Nothing",
        original_name: Some("Unit"),
        ..import_row(vec!["shapes", "inner", "Unit"], Inherited, whole("Unit as Nothing"))
    },
    renamed_crate: at(ItemKind::ExternCrate, LIB, ROOT, "std as base") => ExpectedImportNode {
        visible_name: "base",
        original_name: Some("std"),
        kind: ImportKind::ExternCrate(Inherited),
        ..import_row(vec!["std"], Inherited, whole("extern crate std as base;"))
    },
    of_variant: at(ItemKind::Import, LIB, ROOT, "Mode::Off")
        => import_row(vec!["Mode", "Off"], Inherited, whole("Off").after("use Mode::")),
}

item_rows! {
    STRUCTS: StructNode, as_struct;
    struct_lamp: ParanoidArgs { expected_cfg: Some(&[NOT_DIM]), ..at(ItemKind::Struct, LIB, ROOT, "Lamp") }
        => ExpectedStructNode {
            fields: vec![ExpectedFieldNode { docstring: Some("Its name."), ..field("name", Public) }, field("parts", Inherited), field("other", Inherited)],
            generic_params: vec![
                lifetime_param("a"),
                ExpectedGenericParam::Lifetime { name: "b", bounds: vec!["a"] },
                ExpectedGenericParam::Type { name: "T", bounds_count: 2, lifetimes: vec![], has_default: true },
                ExpectedGenericParam::Const { name: "N", default: Some("2") },
            ],
            attributes: vec![attribute("derive", &["Debug", "PartialEq"])],
            docstring: Some("Gives light."),
            cfgs: vec![NOT_DIM],
            ..struct_row("Lamp", Public, text("/// Gives light.\n", "\n}"))
        },
    struct_bulb: at(ItemKind::Struct, LIB, ROOT, "Bulb") => ExpectedStructNode {
        fields: vec![ExpectedFieldNode {
            attributes: vec![attribute("allow", &["dead_code"])],
            ..field("on", Inherited)
        }],
        ..struct_row("Bulb", Public, whole("pub struct Bulb { #[allow(dead_code)] on: bool }"))
    },
    struct_unit: at(ItemKind::Struct, SHAPES, IN_INNER, "Unit")
        => struct_row("Unit", Public, whole("pub struct Unit;")),
    struct_pair: at(ItemKind::Struct, SHAPES, IN_INNER, "Pair") => ExpectedStructNode {
        fields: vec![tuple_field(Public), tuple_field(Restricted(vec!["super".to_string()]))],
        ..struct_row(
            "Pair",
            Restricted(vec!["crate".to_string(), "shapes".to_string()]),
            text("pub(in crate::shapes) struct Pair(", ";"),
        )
    },
}

item_rows! {
    ENUMS: EnumNode, as_enum;
    enum_mode: at(ItemKind::Enum, LIB, ROOT, "Mode") => ExpectedEnumNode {
        name: "Mode",
        visibility: Crate,
        variants: vec![
            ExpectedVariantNode { discriminant: Some("3"), ..variant("Off", vec![]) },
            variant("Dim", vec![tuple_field(Inherited)]),
            variant("Bright", vec![field("level", Inherited)]),
        ],
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![attribute("repr", &["u8"])],
        docstring: None,
        text: text("#[repr(u8)]\npub(crate) enum Mode {", " } }"),
        cfgs: vec![],
    },
}

item_rows! {
    UNIONS: UnionNode, as_union;
    union_bits: at(ItemKind::Union, LIB, ROOT, "Bits") => ExpectedUnionNode {
        name: "Bits",
        visibility: Public,
        fields: vec![field("whole", Inherited), field("half", Inherited)],
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        text: whole("pub union Bits { whole: u32, half: [u16; 2] }"),
        cfgs: vec![],
    },
}

item_rows! {
    TYPE_ALIASES: TypeAliasNode, as_type_alias;
    alias_macro: at(ItemKind::TypeAlias, "src/odd/place.rs", &["crate", "odd", "place"], "Byte")
        => alias_row("Byte", Public, "pub type Byte = byte!();"),
    alias_lamps: at(ItemKind::TypeAlias, LIB, ROOT, "Lamps") => ExpectedTypeAliasNode {
        generic_params: vec![lifetime_param("a")],
        docstring: Some("Many lamps."),
        ..alias_row("Lamps", Public, "/// Many lamps.\npub type Lamps<'a> = Vec<Lamp<'a, 'a>>;")
    },
}

item_rows! {
    CONSTS: ConstNode, as_const;
    const_count: at(ItemKind::Const, LIB, ROOT, "COUNT") => ExpectedConstNode {
        name: "COUNT",
        visibility: Public,
        type_id_check: true,
        value: Some("1 + 1"),
        attributes: vec![],
        docstring: Some("How many."),
        text: whole("/// How many.\npub const COUNT: usize = 1 + 1;"),
        cfgs: vec![],
    },
    const_without_name: at(ItemKind::Const, LIB, ROOT, "_") => ExpectedConstNode {
        name: "_",
        visibility: Inherited,
        type_id_check: true,
        value: Some("{ fn hidden () -> ! { loop { } } }"),
        attributes: vec![],
        docstring: None,
        text: whole("const _: () = { fn hidden() -> ! { loop {} } };"),
        cfgs: vec![],
    },
}

item_rows! {
    STATICS: StaticNode, as_static;
    static_total: at(ItemKind::Static, LIB, ROOT, "TOTAL") => ExpectedStaticNode {
        name: "TOTAL",
        visibility: Inherited,
        type_id_check: true,
        is_mutable: true,
        value: Some("std :: ptr :: null ()"),
        attributes: vec![],
        docstring: None,
        text: whole("static mut TOTAL: *const u8 = std::ptr::null();"),
        cfgs: vec![],
    },
}

item_rows! {
    MACROS: MacroNode, as_macro;
    macro_lamp: at(ItemKind::Macro, LIB, ROOT, "lamp") => ExpectedMacroNode {
        name: "lamp",
        text: whole("/// Makes one.\n#[macro_export]\nmacro_rules! lamp { () => {}; }"),
        visibility: Public,
        kind: MacroKind::DeclarativeMacro,
        attributes: vec![attribute("macro_export", &[])],
        docstring: Some("Makes one."),
        body: Some("() => { } ;"),
        cfgs: vec![],
    },
    macro_byte: at(ItemKind::Macro, "src/odd/place.rs", &["crate", "odd", "place"], "byte") => ExpectedMacroNode {
        name: "byte",
        text: whole("macro_rules! byte { () => { u8 }; }"),
        visibility: Inherited,
        kind: MacroKind::DeclarativeMacro,
        attributes: vec![],
        docstring: None,
        body: Some("() => { u8 } ;"),
        cfgs: vec![],
    },
    macro_in_inner: at(ItemKind::Macro, SHAPES, IN_INNER, "dim") => ExpectedMacroNode {
        name: "dim",
        text: whole("macro_rules! dim { () => {}; }"),
        visibility: Inherited,
        kind: MacroKind::DeclarativeMacro,
        attributes: vec![],
        docstring: None,
        body: Some("() => { } ;"),
        cfgs: vec![],
    },
}

item_rows! {
    FUNCTIONS: FunctionNode, as_function;
    function_sell: at(ItemKind::Function, LIB, ROOT, "sell") => ExpectedFunctionNode {
        return_type_is_some: true,
        generic_params: vec![type_param("F", 1), type_param("S", 1)],
        where_bounds: vec![1],
        attributes: vec![attribute("inline", &["always"])],
        docstring: Some("Sells them."),
        ..function_row(
            "sell",
            vec![param("price"), ExpectedParamData { name: None, ..param("") }, param("_shape")],
            text("/// Sells them.\n", "price(1)) }"),
        )
    },
    function_found: ParanoidArgs {
        expected_cfg: Some(&["not (test)"]),
        ..at(ItemKind::Function, "src/odd/place.rs", &["crate", "odd", "place"], "found")
    } => ExpectedFunctionNode {
        cfgs: vec!["not (test)"],
        ..function_row(
            "found",
            vec![param("call"), param("any"), param("odd")],
            text("#[cfg(not(test))]\npub fn found(", "{}"),
        )
    },
}

item_rows! {
    TRAITS: TraitNode, as_trait;
    trait_shade: at(ItemKind::Trait, LIB, ROOT, "Shade") => ExpectedTraitNode {
        assoc_consts: vec!["DARK"],
        assoc_types: vec!["Cover"],
        ..trait_row("Shade", Public, vec!["over"], "pub trait Shade {")
    },
    trait_shape: at(ItemKind::Trait, SHAPES, IN_SHAPES, "Shape") => ExpectedTraitNode {
        assoc_consts: vec!["SIDES"],
        assoc_types: vec!["Unit"],
        associated_type_bounds: vec!["Unit"],
        super_traits_count: 1,
        docstring: Some("Has sides."),
        ..trait_row("Shape", Public, vec!["area", "double"], "/// Has sides.\npub trait Shape: Sized {")
    },
}

item_rows! {
    IMPLS: ImplNode, as_impl;
    impl_lamp: at(ItemKind::Impl, LIB, ROOT, "impl <'a, 'b> Lamp < 'a , 'b >") => ExpectedImplNode {
        is_unsafe: false,
        attributes: vec![],
        docstring: None,
        text: text("impl<'a, 'b> Lamp<'a, 'b> {", "\n}"),
        has_trait: false,
        methods: vec!["glow"],
        assoc_consts: vec!["WATTS"],
        assoc_types: vec![],
        generic_params: vec![lifetime_param("a"), lifetime_param("b")],
        where_bounds: vec![],
        cfgs: vec![],
    },
    impl_bits: at(ItemKind::Impl, LIB, ROOT, "impl Bits") => ExpectedImplNode {
        is_unsafe: false,
        attributes: vec![],
        docstring: None,
        text: whole("impl Bits { pub fn taken(self: Box<Self>) {} }"),
        has_trait: false,
        methods: vec!["taken"],
        assoc_consts: vec![],
        assoc_types: vec![],
        generic_params: vec![],
        where_bounds: vec![],
        cfgs: vec![],
    },
    impl_form_for_lamp: at(ItemKind::Impl, LIB, ROOT, "impl Form for Lamp < '_ , '_ >") => ExpectedImplNode {
        is_unsafe: false,
        attributes: vec![],
        docstring: None,
        text: text("impl Form for Lamp<'_, '_> {", "\n}"),
        has_trait: true,
        methods: vec!["area"],
        assoc_consts: vec!["SIDES"],
        assoc_types: vec!["Unit"],
        generic_params: vec![],
        where_bounds: vec![],
        cfgs: vec![],
    },
}

fn assoc_const(
    name: &'static str,
    value: Option<&'static str>,
    all: &'static str,
) -> ExpectedAssocConstNode {
    ExpectedAssocConstNode {
        name,
        text: whole(all),
        visibility: Inherited,
        value,
        attributes: vec![],
        docstring: None,
        cfgs: vec![],
    }
}

item_rows! {
    associated ASSOC_CONSTS: AssocConstNode, as_assoc_const;
    const_watts: in_impl(LAMP, "WATTS") => ExpectedAssocConstNode {
        visibility: Public,
        ..assoc_const("WATTS", Some("60"), "pub const WATTS: u32 = 60;")
    },
    const_sides: in_impl(FORM, "SIDES") => assoc_const("SIDES", Some("4"), "const SIDES: usize = 4;"),
    const_dark: in_shade("DARK") => ExpectedAssocConstNode {
        visibility: Public,
        attributes: vec![attribute("deprecated", &[])],
        ..assoc_const("DARK", None, "#[deprecated]\n    const DARK: bool;")
    },
    // As visible as the trait.
    const_sides_of_shape: in_shape("SIDES") => ExpectedAssocConstNode {
        visibility: Public,
        ..assoc_const("SIDES", None, "const SIDES: usize;")
    },
}

item_rows! {
    associated ASSOC_TYPES: AssocTypeNode, as_assoc_type;
    type_unit: in_impl(FORM, "Unit") => ExpectedAssocTypeNode {
        lifetimes: vec![],
        name: "Unit",
        text: whole("type Unit = (u8, u16);"),
        visibility: Inherited,
        has_type: true,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        cfgs: vec![],
    },
    type_cover: in_shade("Cover") => ExpectedAssocTypeNode {
        lifetimes: vec![],
        name: "Cover",
        text: whole("#[allow(unused)]\n    type Cover<C>;"),
        visibility: Public,
        has_type: false,
        generic_params: vec![type_param("C", 0)],
        where_bounds: vec![],
        attributes: vec![attribute("allow", &["unused"])],
        docstring: None,
        cfgs: vec![],
    },
    type_unit_of_shape: in_shape("Unit") => ExpectedAssocTypeNode {
        lifetimes: vec![],
        name: "Unit",
        text: whole("/// Of the area.\n    type Unit: Copy;"),
        visibility: Public,
        has_type: false,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: Some("Of the area."),
        cfgs: vec![],
    },
}

fn method(name: &'static str, all: &'static str) -> ExpectedMethodNode {
    ExpectedMethodNode {
        header: plain_header(),
        variadic: None,
        name,
        visibility: Inherited,
        parameters: vec![self_param()],
        return_type_is_some: true,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        body_is_some: true,
        text: whole(all),
        cfgs: vec![],
    }
}

item_rows! {
    associated METHODS: MethodNode, as_method;
    method_glow: in_impl(LAMP, "glow") => ExpectedMethodNode {
        visibility: Crate,
        parameters: vec![
            ExpectedParamData { is_mutable: true, ..self_param() },
            ExpectedParamData { is_mutable: true, ..param("level") },
        ],
        docstring: Some("Lights up."),
        ..method(
            "glow",
            "/// Lights up.\n    pub(crate) fn glow(&mut self, mut level: u8) -> bool { level += 1; level > 0 }",
        )
    },
    // With a type written out, `self` is still `self`.
    method_taken: in_impl(BITS, "taken") => ExpectedMethodNode {
        visibility: Public,
        return_type_is_some: false,
        ..method("taken", "pub fn taken(self: Box<Self>) {}")
    },
    method_area: in_impl(FORM, "area") => method("area", "fn area(&self) -> Self::Unit { (0, 0) }"),
    method_over: in_shade("over") => ExpectedMethodNode {
        visibility: Public,
        parameters: vec![self_param(), param("light")],
        generic_params: vec![type_param("L", 1), const_param("W")],
        attributes: vec![attribute("must_use", &[])],
        body_is_some: false,
        ..method("over", "#[must_use]\n    fn over<L: Clone, const W: usize>(&self, light: L) -> [L; W];")
    },
    method_area_of_shape: in_shape("area") => ExpectedMethodNode {
        visibility: Public,
        body_is_some: false,
        ..method("area", "fn area(&self) -> Self::Unit;")
    },
    method_double: AssocParanoidArgs { expected_cfg: Some(&[NOT_DIM]), ..in_shape("double") } => ExpectedMethodNode {
        visibility: Public,
        cfgs: vec![NOT_DIM],
        ..method("double", "#[cfg(not(feature = \"dim\"))]\n    fn double(&self) -> usize { Self::SIDES * 2 }")
    },
}

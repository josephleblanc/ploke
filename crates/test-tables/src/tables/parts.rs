//! Rows for the parts of a node that have no table of their own, in their most common form. Write out what differs:
//! `ExpectedFieldNode { cfgs: vec!["unix"], ..field("name", Inherited) }`.
//!
//! None of them has a type: `type_relations_v2.rs` in the tests of `syn_parser` checks types. The IDs of fields,
//! variants and generic parameters are made again from the row around them.

use syn_parser::parser::expect::ExpectedGenericParam;
use syn_parser::parser::nodes::{
    Attribute, ExpectedFieldNode, ExpectedParamData, ExpectedVariantNode,
};
use syn_parser::parser::types::{ExpectedTypeWherePredicate, VisibilityKind};

/// A field with a name, without attributes. In a variant the visibility is `Inherited`: the source cannot give one.
pub fn field(name: &'static str, visibility: VisibilityKind) -> ExpectedFieldNode {
    ExpectedFieldNode {
        name: Some(name),
        visibility,
        attributes: vec![],
        cfgs: vec![],
    }
}

/// A field of a tuple struct or tuple variant.
pub fn unnamed_field(visibility: VisibilityKind) -> ExpectedFieldNode {
    ExpectedFieldNode {
        name: None,
        ..field("", visibility)
    }
}

/// A variant without attributes and without a value of its own.
pub fn variant(name: &'static str, fields: Vec<ExpectedFieldNode>) -> ExpectedVariantNode {
    ExpectedVariantNode {
        name,
        fields,
        discriminant: None,
        attributes: vec![],
        cfgs: vec![],
    }
}

/// `name: Type`.
pub fn param(name: &'static str) -> ExpectedParamData {
    ExpectedParamData {
        name: Some(name),
        is_mutable: false,
        is_self: false,
    }
}

/// A parameter with a pattern that is not just a name, as `_: Type` and `(a, b): Type`.
pub fn pattern_param() -> ExpectedParamData {
    ExpectedParamData {
        name: None,
        ..param("")
    }
}

/// `self` in any form without `mut self`. Its type says whether it is a reference, and whether that is `&mut`.
pub fn self_param() -> ExpectedParamData {
    ExpectedParamData {
        is_self: true,
        ..param("self")
    }
}

/// `T: A + B`, with the number of traits.
pub fn type_param(name: &'static str, bounds_count: usize) -> ExpectedGenericParam {
    ExpectedGenericParam::Type {
        name,
        bounds_count,
        default_is_some: false,
    }
}

/// The names without the `'`.
pub fn lifetime_param(name: &'static str, bounds: Vec<&'static str>) -> ExpectedGenericParam {
    ExpectedGenericParam::Lifetime { name, bounds }
}

pub fn const_param(name: &'static str) -> ExpectedGenericParam {
    ExpectedGenericParam::Const { name }
}

/// `where Subject: A + B`, with the number of traits. The parser leaves out a predicate without a trait.
pub fn where_predicate(bounds_count: usize) -> ExpectedTypeWherePredicate {
    ExpectedTypeWherePredicate { bounds_count }
}

/// `#[name]` and `#[name(args)]`. The parser writes a space between any two tokens of an argument.
pub fn attribute(name: &str, args: &[&str]) -> Attribute {
    Attribute {
        name: name.to_string(),
        args: args.iter().map(ToString::to_string).collect(),
        value: None,
    }
}

/// `#[name = "value"]`
pub fn value_attribute(name: &str, value: &str) -> Attribute {
    Attribute {
        value: Some(value.to_string()),
        ..attribute(name, &[])
    }
}

//! Rows for the parts of a node that have no table of their own, in their most common form. Write out what differs:
//! `ExpectedFieldNode { cfgs: vec!["unix"], ..field("name", Inherited) }`.
//!
//! None of them has a type: `type_relations_v2.rs` in the tests of `syn_parser` checks types. The IDs of fields,
//! variants and generic parameters are made again from the row around them.

use syn_parser::parser::expect::{ExpectedAbi, ExpectedGenericParam, ExpectedWherePredicate};
use syn_parser::parser::nodes::{
    Attribute, ExpectedFieldNode, ExpectedFnHeader, ExpectedParamData, ExpectedVariantNode,
};
use syn_parser::parser::types::{
    ExpectedLifetimeWherePredicate, ExpectedTypeWherePredicate, VisibilityKind,
};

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

/// `fn`, with nothing in front of it.
pub const PLAIN: ExpectedFnHeader = ExpectedFnHeader {
    is_const: false,
    is_async: false,
    is_unsafe: false,
    abi: ExpectedAbi::Rust,
};

pub const CONST_FN: ExpectedFnHeader = ExpectedFnHeader {
    is_const: true,
    ..PLAIN
};

/// `unsafe extern "C" fn`, and a function of an `extern "C"` block.
pub const FOREIGN_C: ExpectedFnHeader = ExpectedFnHeader {
    is_unsafe: true,
    abi: ExpectedAbi::Named("C"),
    ..PLAIN
};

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

/// `T: A + 'a`, with the number of bounds.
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
    ExpectedGenericParam::Const {
        name,
        default: None,
    }
}

/// `const N: usize = 2`. The parser writes a space between any two tokens.
pub fn default_const(name: &'static str, default: &'static str) -> ExpectedGenericParam {
    ExpectedGenericParam::Const {
        name,
        default: Some(default),
    }
}

/// `where Subject: A + 'a`, with the number of bounds.
pub fn where_predicate(bounds_count: usize) -> ExpectedWherePredicate {
    bound_predicate(vec![], bounds_count)
}

/// `where for<'a> Subject: A + 'b`. The names are without the `'`.
pub fn bound_predicate(binder: Vec<&'static str>, bounds_count: usize) -> ExpectedWherePredicate {
    ExpectedWherePredicate::Type(ExpectedTypeWherePredicate {
        binder,
        bounds_count,
    })
}

/// `where 'a: 'b`
pub fn outlives(lifetime: &'static str, bounds: Vec<&'static str>) -> ExpectedWherePredicate {
    ExpectedWherePredicate::Lifetime(ExpectedLifetimeWherePredicate { lifetime, bounds })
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

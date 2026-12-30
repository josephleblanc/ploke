//! Impls inside of code, which have no node: `fn go() { impl Lamp { fn glow(&self) {} } }`. In rustc they count for the
//! whole crate, wherever they stand (`inherent_impls.rs` goes through all items). So where one can matter, nothing is sure.

use std::collections::{HashMap, HashSet};

use super::{Doubt, lower::internal};
use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        code::{
            Block, Code, Expanded, Item, ItemKind, MacroCall, NotExpanded, Path, PathStart, Root,
            TypeRef, TypeRefId,
        },
        graph::GraphAccess,
        nodes::{AnyNodeId, AsAnyNodeId, TypeDefNode},
        type_nodes::{AssocValue, GenericArg, GenericArgs, SegmentArgs, TypeNode},
        types::{GenericParamKind, GenericParamNode},
    },
};

/// Where an impl without a node is, or something that can make one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Within {
    Code(BodyOwnerId),
    /// The length of an array, the number of a variant and the like, which are kept as they are written.
    Text(String),
}

/// What the code of some packages can add to their impls.
pub(super) struct InCode {
    /// Of all in impls without a trait, and in traits. Those of a type of the same block are left out: nothing outside can
    /// ask about it.
    names: HashSet<String>,
    /// Where an impl can be for a type outside of the code.
    open: Option<Within>,
    /// Where a trait has an impl, for any type.
    of_trait: Option<Within>,
}

impl InCode {
    /// The only way to get one, so that nobody can leave it out. `items`: those of the targets that are asked about. Code of
    /// others, such as an integration test, is in another crate.
    pub(super) fn read(
        graphs: &[&ParsedCodeGraph],
        items: &HashSet<AnyNodeId>,
    ) -> Result<Self, SynParserError> {
        if !cfg!(feature = "body_uses") {
            return Err(internal(
                "without `body_uses`, impls inside of code are lost",
            ));
        }
        let mut found = Self {
            names: HashSet::new(),
            open: None,
            of_trait: None,
        };
        for graph in graphs {
            // Items of impls and traits are not in `items` themselves.
            let impls = graph.impls().iter();
            let impls = impls.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
            let traits = graph.traits().iter();
            let traits = traits.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
            let mut homes: HashMap<AnyNodeId, AnyNodeId> = HashMap::new();
            for (home, methods, consts) in impls.chain(traits) {
                homes.extend(methods.iter().map(|node| (node.id.as_any(), home)));
                homes.extend(consts.iter().map(|node| (node.id.as_any(), home)));
            }
            for code in &graph.graph.codes {
                let owner = code.owner.into();
                if items.contains(homes.get(&owner).unwrap_or(&owner)) {
                    found.add_code(code);
                }
            }
            found.add_texts(graph);
        }
        Ok(found)
    }

    fn add_code(&mut self, code: &Code) {
        let within = || Some(Within::Code(code.owner));
        let mut calls = code.macro_calls.iter();
        if matches!(code.root, Root::Unread)
            || !code.unread.is_empty()
            || calls.any(|(_, call)| can_make_impl(code, call))
        {
            self.open = self.open.take().or_else(within);
        }
        let mut add = |items: &[Item]| {
            let names = items.iter().filter_map(|item| item.name);
            self.names.extend(names.map(|name| code.text(name).into()));
        };
        for (_, block) in code.blocks.iter() {
            for item in &block.items {
                match &item.kind {
                    ItemKind::Trait { items, .. } => add(items),
                    ItemKind::Impl {
                        of_trait,
                        of,
                        items,
                    } => {
                        let is_open = !is_of_block(code, block, item, *of);
                        if of_trait.is_some() {
                            self.of_trait = self.of_trait.take().or_else(within);
                        } else if is_open {
                            add(items);
                        }
                        if is_open && of_trait.is_some() {
                            self.open = self.open.take().or_else(within);
                        }
                    }
                    ItemKind::Unread => self.open = self.open.take().or_else(within),
                    ItemKind::Function(_)
                    | ItemKind::Value { .. }
                    | ItemKind::Struct { .. }
                    | ItemKind::Enum(_)
                    | ItemKind::Union(_)
                    | ItemKind::Type { .. }
                    | ItemKind::ExternCrate { .. }
                    | ItemKind::Foreign(_)
                    | ItemKind::Module(_) => {}
                }
            }
        }
    }

    fn add_texts(&mut self, graph: &ParsedCodeGraph) {
        let mut add = |text: &str| {
            if self.open.is_none() && can_have_impl(text, graph) {
                self.open = Some(Within::Text(text.to_string()));
            }
        };
        for node in graph.type_graph() {
            match node {
                TypeNode::Array(node) => add(&node.length),
                TypeNode::Named(node) => consts_in(&node.args).for_each(&mut add),
                TypeNode::TraitRef(node) => consts_in(&node.args).for_each(&mut add),
                _ => {}
            }
        }
        // Only types and traits can have a parameter `const N: usize = { .. }`.
        let mut of_params = |params: &[GenericParamNode]| {
            for param in params {
                if let GenericParamKind::Const {
                    default: Some(text),
                    ..
                } = &param.kind
                {
                    add(text);
                }
            }
        };
        for node in graph.defined_types() {
            of_params(super::params_of(node));
        }
        for node in graph.traits() {
            of_params(&node.generic_params);
        }
        for node in graph.defined_types() {
            if let TypeDefNode::Enum(node) = node {
                let numbers = node.variants.iter();
                let numbers = numbers.filter_map(|variant| variant.discriminant.as_deref());
                numbers.for_each(&mut add);
            }
        }
    }

    /// All of it, in a fixed order.
    pub(super) fn describe(&self) -> Vec<String> {
        let mut names: Vec<_> = self.names.iter().cloned().collect();
        names.sort_unstable();
        names.push(format!("{:?} {:?}", self.open, self.of_trait));
        names
    }

    /// Why there can be an impl for a type outside of the code.
    pub(super) fn open(&self) -> Option<Doubt> {
        self.open.clone().map(Doubt::Within)
    }

    /// Why a trait can have an impl that is not listed.
    pub(super) fn of_trait(&self) -> Option<Doubt> {
        let within = self.open.clone().or_else(|| self.of_trait.clone());
        within.map(Doubt::Within)
    }

    /// Why this name can mean something in an impl or trait without a node.
    pub(super) fn named(&self, name: &str) -> Option<Doubt> {
        let is_there = self.names.contains(name);
        is_there.then(|| Doubt::Local(name.to_string()))
    }
}

/// Whether `of`, the type of `own`, is a struct, enum or union that stands beside it. An alias can lead outside, and a
/// parameter can have the name of a type.
fn is_of_block(code: &Code, block: &Block, own: &Item, of: TypeRefId) -> bool {
    let TypeRef::Path(path) = &code[of] else {
        return false;
    };
    let Path {
        start: PathStart::Names,
        names,
        ..
    } = &code[*path]
    else {
        return false;
    };
    let [name] = names[..] else {
        return false;
    };
    let is_same = |other| code.text(name) == code.text(other);
    let mut params = own.generics.params.iter();
    !params.any(|param| is_same(*param))
        && block.items.iter().any(|item| {
            let is_type = matches!(
                item.kind,
                ItemKind::Struct { .. } | ItemKind::Enum(_) | ItemKind::Union(_)
            );
            is_type && item.name.is_some_and(is_same)
        })
}

/// Macros of `tokio` that only running them would expand. `select!` calls them. They make a pattern, and an `enum` for its own
/// block.
const OF_SELECT: [&str; 2] = [
    "select_priv_clean_pattern",
    "select_priv_declare_output_enum",
];

/// Whether what the call makes is not known and can be an impl.
fn can_make_impl(code: &Code, call: &MacroCall) -> bool {
    let Expanded::Not(why) = call.made else {
        return false;
    };
    let names = &code[call.path].names;
    let is_of_select = why == NotExpanded::Procedural
        && matches!(names[..], [package, name]
            if code.text(package) == "tokio" && OF_SELECT.contains(&code.text(name)));
    // No macro of `std` makes an impl that is not in its brackets.
    call.has_impl || !(why == NotExpanded::Standard || is_of_select)
}

/// Whether an expression, as it is written, can have an impl in it: in a block, or in what a macro makes. Of a macro of the
/// package, its rules tell.
fn can_have_impl(text: &str, graph: &ParsedCodeGraph) -> bool {
    let has_impl = |text: &str| words_in(text).any(|(word, _)| word == "impl");
    let calls = |text| words_in(text).filter(|(_, is_called)| *is_called);
    has_impl(text)
        || calls(text).any(|(name, _)| {
            let same = graph.macros().iter().filter(|node| node.name == name);
            let mut rules = same.map(|node| node.body.as_deref()).peekable();
            rules.peek().is_none()
                || rules.any(|rules| {
                    rules.is_none_or(|rules| {
                        has_impl(rules) || calls(rules).any(|(other, _)| other != name)
                    })
                })
        })
}

/// Each word with whether a `!` for a macro call stands after it.
fn words_in(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let words = text.split(move |c: char| !is_part(c));
    words.filter(|word| !word.is_empty()).map(|word| {
        // Both are parts of the same text.
        let end = word.as_ptr() as usize - text.as_ptr() as usize + word.len();
        let after = text[end..].trim_start();
        (word, after.starts_with('!') && !after.starts_with("!="))
    })
}

fn consts_in(args: &[SegmentArgs]) -> impl Iterator<Item = &str> {
    let args = args.iter().flat_map(|of| match &of.args {
        GenericArgs::Angle(args) => &args[..],
        GenericArgs::Fn { .. } => &[],
    });
    args.filter_map(|arg| match arg {
        GenericArg::Const(text)
        | GenericArg::Assoc {
            value: AssocValue::Const(text),
            ..
        } => Some(&text[..]),
        _ => None,
    })
}

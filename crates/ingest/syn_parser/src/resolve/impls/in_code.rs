//! Impls inside of code, which have no node: `fn go() { impl Lamp { fn glow(&self) {} } }`. In rustc they count for the
//! whole crate, wherever they stand (`inherent_impls.rs` goes through all items). So where one can matter, nothing is sure.
//!
//! [`InCode::read`] finds them, and each can then be for any trait and type. [`Impls::read_headers`] looks up what their
//! headers say, and what cannot be looked up for certain stays open. So a step that is forgotten makes more doubts, not less.
//!
//! An impl in a file that no build has counts in the same way.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ploke_mbe::{Edition, is_reserved};

use super::{
    Arg, CodeOwner, Doubt, ImplDef, Impls, Member, Target, TraitKey, TraitRef, Ty, TypeKey,
    lower::internal,
    methods::{AssocNode, can_be_same},
};
use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        code::{
            Block, BlockId, Code, Expanded, Item, ItemKind, MacroCall, NotExpanded, Path,
            PathStart, Root, TypeRef, TypeRefId,
        },
        graph::GraphAccess,
        nodes::{AnyNodeId, AsAnyNodeId, ImplNode, ImplNodeId, TypeDefNode},
        type_nodes::{AssocValue, GenericArg, GenericArgs, SegmentArgs, TypeNode},
        types::{GenericParamKind, GenericParamNode},
    },
    resolve::{
        type_resolution_v2::{
            TypeRelationResolver,
            bodies::{HeaderTrait, Tables, headers_in},
        },
        unresolved::GraphIndex,
    },
};

/// Where an impl without a node is, or something that can make one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Within {
    Code(BodyOwnerId),
    /// The length of an array, the number of a variant and the like, which are kept as they are written.
    Text(String),
    /// A file that no build has: [`crate::resolve::switched_off`]. The impl has a node.
    SwitchedOff(ImplNodeId),
}

/// An impl in the code, or in a file that is switched off.
struct Hidden {
    within: Within,
    /// Where its header is still to be looked up.
    place: Option<(Arc<Code>, (BlockId, usize))>,
    of: Of,
    /// Of its items.
    names: Vec<String>,
    /// Whether it can have more items than those that are read.
    has_unread: bool,
    /// Whether its type is one of the same block. Nothing outside can ask about that.
    is_of_block: bool,
}

/// What the header says. Its parameters are open, as they can be anything.
#[derive(Debug)]
enum Of {
    Type(Ty),
    /// `None`: it can be any trait.
    Trait(Option<TraitRef>, Ty),
    /// Nothing outside of the code can ask about it. The names in the trait are in [`InCode::names`].
    TraitInCode,
}

impl Hidden {
    fn within(&self) -> Doubt {
        Doubt::Within(self.within.clone())
    }
}

/// What the code of some packages can add to their impls.
pub(super) struct InCode {
    /// Of what is in traits.
    names: HashSet<String>,
    /// Of what is in impls.
    in_impls: HashSet<String>,
    hidden: Vec<Hidden>,
    /// Where any impl can be, as nobody knows what is there, with the number of the package.
    unread: Vec<(usize, Within)>,
    /// Code with an attribute that is not read, on an item or a part of one. It can make a trait for this code, or give one more
    /// items.
    open_traits: Vec<(usize, Within)>,
    packages: usize,
}

impl InCode {
    /// The only way to get one, so that nobody can leave it out. `items`: those of the targets that are asked about. Code of
    /// others, such as an integration test, is in another crate. `without`: what is not built.
    pub(super) fn read(
        graphs: &[&ParsedCodeGraph],
        items: &HashSet<AnyNodeId>,
        without: &HashSet<AnyNodeId>,
    ) -> Result<Self, SynParserError> {
        if !cfg!(feature = "body_uses") {
            return Err(internal(
                "without `body_uses`, impls inside of code are lost",
            ));
        }
        let mut found = Self {
            names: HashSet::new(),
            in_impls: HashSet::new(),
            hidden: Vec::new(),
            unread: Vec::new(),
            open_traits: Vec::new(),
            packages: graphs.len(),
        };
        for (package, graph) in graphs.iter().enumerate() {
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
                // A method can be left out where its impl is not.
                let is_left_out = homes.contains_key(&owner) && without.contains(&owner);
                if !is_left_out && items.contains(homes.get(&owner).unwrap_or(&owner)) {
                    found.add_code(package, code);
                }
            }
            found.add_texts(package, graph);
        }
        Ok(found)
    }

    fn add_code(&mut self, package: usize, code: &Arc<Code>) {
        let mut calls = code.macro_calls.iter();
        let mut items = code.blocks.iter().flat_map(|(_, block)| &block.items);
        if matches!(code.root, Root::Unread)
            || !code.unread.is_empty()
            || calls.any(|(_, call)| can_make_impl(code, call))
            || items.any(|item| matches!(item.kind, ItemKind::Unread))
        {
            self.unread.push((package, Within::Code(code.owner)));
        }
        if code.attributes.iter().any(|one| one.is_open) {
            let within = Within::Code(code.owner);
            self.open_traits.push((package, within));
        }
        let names = |items: &[Item]| {
            let names = items.iter().filter_map(|item| item.name);
            let names = names.map(|name| code.text(name).to_string());
            names.collect::<Vec<_>>()
        };
        for (id, block) in code.blocks.iter() {
            for (at, item) in block.items.iter().enumerate() {
                match &item.kind {
                    ItemKind::Trait { items, .. } => self.names.extend(names(items)),
                    ItemKind::Impl {
                        of_trait,
                        of,
                        items,
                    } => {
                        self.in_impls.extend(names(items));
                        let is_unread = |item: &Item| {
                            item.name.is_none() || matches!(item.kind, ItemKind::Unread)
                        };
                        self.hidden.push(Hidden {
                            within: Within::Code(code.owner),
                            place: Some((Arc::clone(code), (id, at))),
                            of: match of_trait {
                                Some(_) => Of::Trait(None, Ty::Open(None)),
                                None => Of::Type(Ty::Open(None)),
                            },
                            names: names(items),
                            has_unread: items.iter().any(is_unread),
                            is_of_block: is_of_block(code, block, item, *of),
                        });
                    }
                    ItemKind::Unread
                    | ItemKind::Function(_)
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

    /// An impl in a file that is switched off. `is_there`: that an inherent item is there for the same type too, so that this
    /// one cannot be. `has_unread`: a macro call in the impl is not expanded.
    pub(super) fn add_switched_off(
        &mut self,
        node: &ImplNode,
        def: ImplDef,
        is_there: impl Fn(&str) -> bool,
        has_unread: bool,
    ) {
        let items = AssocNode::of_impl(node).map(AssocNode::name);
        let items = items.filter(|name| def.of_trait.is_some() || !is_there(name));
        let items = items.chain(def.assoc.keys().map(String::as_str));
        let names: Vec<String> = items.map(str::to_string).collect();
        self.in_impls.extend(names.iter().cloned());
        self.hidden.push(Hidden {
            within: Within::SwitchedOff(node.id),
            place: None,
            of: match def.of_trait {
                Some(of_trait) => Of::Trait(Some(of_trait), def.self_type),
                None => Of::Type(def.self_type),
            },
            names,
            has_unread,
            is_of_block: false,
        });
    }

    fn add_texts(&mut self, package: usize, graph: &ParsedCodeGraph) {
        let mut add = |text: &str| {
            let is_first = self.unread.iter().all(|(own, _)| *own != package);
            if is_first && can_have_impl(text, graph) {
                self.unread.push((package, Within::Text(text.to_string())));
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

    /// What others can get of it, in a fixed order.
    pub(super) fn describe(&self) -> Vec<String> {
        let mut names: Vec<_> = self.names.iter().chain(&self.in_impls).cloned().collect();
        names.sort_unstable();
        let hidden = self.hidden.iter().filter(|hidden| !hidden.is_of_block);
        let hidden = hidden
            .map(|hidden| format!("{:?} {:?} {}", hidden.of, hidden.names, hidden.has_unread));
        names.extend(hidden);
        let unread = self.unread.iter().chain(&self.open_traits);
        names.extend(unread.map(|unread| format!("{unread:?}")));
        names
    }

    pub(super) fn packages(&self) -> usize {
        self.packages
    }

    /// Whether a name in the code can be that of a package that is known here.
    pub(super) fn has_members(&self) -> bool {
        self.packages > 1
    }

    /// Why there can be any impl in this package.
    pub(super) fn unread_in(&self, package: usize) -> Option<Doubt> {
        let mut unread = self.unread.iter();
        let first = unread.find(|(own, _)| *own == package);
        first.map(|(_, within)| Doubt::Within(within.clone()))
    }

    /// Why there can be any impl.
    pub(super) fn unread(&self) -> Option<Doubt> {
        let first = self.unread.first();
        first.map(|(_, within)| Doubt::Within(within.clone()))
    }

    /// Why there can be a trait that the code of `owner` has in scope. One that is made in a function is only in scope there,
    /// but in the block of a const there can be functions too.
    pub(super) fn unread_beside(&self, owner: CodeOwner) -> Option<Doubt> {
        let unread = self.unread.iter().chain(&self.open_traits);
        let unread = unread.filter(|(package, _)| *package == 0);
        let beside = unread
            .map(|(_, within)| within)
            .find(|within| match within {
                Within::Code(BodyOwnerId::Function(id)) => owner == CodeOwner::Function(*id),
                Within::Code(BodyOwnerId::Method(id)) => owner == CodeOwner::Method(*id),
                Within::Code(_) => true,
                Within::Text(_) | Within::SwitchedOff(_) => false,
            });
        beside.cloned().map(Doubt::Within)
    }

    /// Whether an impl or trait without a node has something with this name.
    pub(super) fn has_name(&self, name: &str) -> bool {
        self.names.contains(name) || self.in_impls.contains(name)
    }

    /// Whether the `header` can be about what is `asked`. Only what differs for certain is no.
    fn can_be(&self, header: &Ty, asked: &Ty) -> bool {
        let all = |own: &[Arg], other: &[Arg]| {
            let mut both = own.iter().zip(other);
            both.all(|both| match both {
                (Arg::Type(own), Arg::Type(other)) => self.can_be(own, other),
                _ => true,
            })
        };
        match (header, asked) {
            (Ty::Open(_) | Ty::Var(_) | Ty::Assoc(_) | Ty::Param(_) | Ty::Opaque(..), _)
            | (_, Ty::Open(_) | Ty::Var(_) | Ty::Assoc(_)) => true,
            (Ty::Item(own, args), Ty::Item(other, others)) => own == other && all(args, others),
            (Ty::Outside { .. }, Ty::Item(TypeKey::Own(_), _))
            | (Ty::Item(TypeKey::Own(_), _), Ty::Outside { .. }) => self.has_members(),
            // An impl for `Lamp` is none for `T`.
            (_, Ty::Param(_) | Ty::Opaque(..)) => false,
            (Ty::Outside { .. }, _) | (_, Ty::Outside { .. }) => true,
            (Ty::Reference(is_mut, own), Ty::Reference(other_mut, other))
            | (Ty::Pointer(is_mut, own), Ty::Pointer(other_mut, other)) => {
                is_mut == other_mut && self.can_be(own, other)
            }
            (Ty::Slice(own), Ty::Slice(other)) | (Ty::Array(own, _), Ty::Array(other, _)) => {
                self.can_be(own, other)
            }
            (Ty::Tuple(own), Ty::Tuple(other)) => {
                let mut both = own.iter().zip(other);
                own.len() == other.len() && both.all(|(own, other)| self.can_be(own, other))
            }
            (Ty::Builtin(own), Ty::Builtin(other)) => own == other,
            (Ty::Never, Ty::Never)
            | (Ty::Function { .. }, Ty::Function { .. })
            | (Ty::Object(_), Ty::Object(_)) => true,
            (
                Ty::Item(..)
                | Ty::Reference(..)
                | Ty::Pointer(..)
                | Ty::Slice(_)
                | Ty::Array(..)
                | Ty::Tuple(_)
                | Ty::Builtin(_)
                | Ty::Never
                | Ty::Function { .. }
                | Ty::Object(_),
                _,
            ) => false,
        }
    }

    /// The same for a method: `impl Shine for &Lamp` counts for `lamp.shine()`.
    fn can_be_called(&self, header: &Ty, asked: &Ty) -> bool {
        let inner = match header {
            Ty::Reference(_, inner) => self.can_be_called(inner, asked),
            _ => false,
        };
        inner || self.can_be(header, asked)
    }
}

impl<'a> Impls<'a> {
    /// Looks up the headers of the impls in the code of `parts`, which are those that `self` was made from.
    pub(super) fn read_headers(
        &mut self,
        parts: &[(&Member<'a>, &Target<'a>)],
    ) -> Result<(), SynParserError> {
        let mut found: HashMap<*const Item, Of> = HashMap::new();
        for (member, target) in parts {
            let of_graph = |code: &Arc<Code>| {
                let mut codes = member.graph.graph.codes.iter();
                codes.any(|own| Arc::ptr_eq(own, code))
            };
            let mut codes: Vec<&Arc<Code>> = Vec::new();
            for (code, _) in self
                .in_code
                .hidden
                .iter()
                .filter_map(|of| of.place.as_ref())
            {
                // Those of one code are one after the other.
                let is_known = codes.last().is_some_and(|own| Arc::ptr_eq(own, code));
                if !is_known && of_graph(code) {
                    codes.push(code);
                }
            }
            if codes.is_empty() {
                continue;
            }
            let index = GraphIndex::new(member.graph);
            let tables = Tables::read(&[member.graph]);
            let library = member.library.map(|at| &member.targets[at]);
            let is_library = library.is_some_and(|own| std::ptr::eq(own, *target));
            let library = library.map(|own| own.scopes.trees[0]);
            let library = library.map(|tree| TypeRelationResolver::new(&index, tree, None));
            let other;
            let names = match &library {
                Some(own) if is_library => own,
                library => {
                    let tree = target.scopes.trees[0];
                    other = TypeRelationResolver::new(&index, tree, library.as_ref());
                    &other
                }
            };
            for code in codes {
                for header in headers_in(&tables, names, self, code)? {
                    let of = match header.of_trait {
                        Some(HeaderTrait::Known(of_trait)) => {
                            Of::Trait(Some(of_trait), header.self_type)
                        }
                        Some(HeaderTrait::Open) => Of::Trait(None, header.self_type),
                        Some(HeaderTrait::InCode) => Of::TraitInCode,
                        None => Of::Type(header.self_type),
                    };
                    found.insert(header.item, of);
                }
            }
        }
        for hidden in &mut self.in_code.hidden {
            let Some((code, (block, at))) = &hidden.place else {
                continue;
            };
            let item: *const Item = &code[*block].items[*at];
            if let Some(of) = found.remove(&item) {
                hidden.of = of;
            }
        }
        // Looking them up can have asked for something, and then each impl still fitted all.
        self.forget();
        Ok(())
    }

    /// Whether the header can name the trait `asked`, and if that is one of `std`, whether the impl has its items.
    fn can_be_trait(&self, hidden: &Hidden, header: &Option<TraitRef>, asked: &TraitKey) -> bool {
        let has_members = self.in_code.has_members();
        match (header.as_ref().map(|header| &header.key), asked) {
            (None | Some(TraitKey::Outside { .. } | TraitKey::Unnamed(_)), TraitKey::Std(id)) => {
                let of = self.links.known.trait_of(*id);
                let names: Vec<_> = hidden.names.iter().map(String::as_str).collect();
                of.can_be_of(&names, hidden.has_unread)
            }
            (None, _) => true,
            (Some(TraitKey::Outside { .. }), TraitKey::Own(_))
            | (Some(TraitKey::Own(_)), TraitKey::Outside { .. })
                if has_members =>
            {
                true
            }
            (Some(own), asked) => can_be_same(own, asked),
        }
    }

    /// Why an impl in the code can be one of `of_trait` for `ty`.
    pub(super) fn impl_in_code(&self, ty: &Ty, of_trait: &TraitRef) -> Option<Doubt> {
        let hidden = self.in_code.hidden.iter().find(|hidden| {
            let Of::Trait(header, own) = &hidden.of else {
                return false;
            };
            let args = |header: &TraitRef| {
                let mut both = header.args.iter().zip(&of_trait.args);
                both.all(|both| match both {
                    (Arg::Type(own), Arg::Type(other)) => self.in_code.can_be(own, other),
                    _ => true,
                })
            };
            !hidden.is_of_block
                && self.can_be_trait(hidden, header, &of_trait.key)
                && self.in_code.can_be(own, ty)
                && header.as_ref().is_none_or(args)
        });
        hidden.map(Hidden::within)
    }

    /// Why a trait can have an impl that is not listed, for any type.
    pub(super) fn listed_in_code(&self, of_trait: &TraitKey) -> Option<Doubt> {
        let is_of_trait = |hidden: &&Hidden| match &hidden.of {
            Of::Trait(header, _) => self.can_be_trait(hidden, header, of_trait),
            Of::Type(_) | Of::TraitInCode => false,
        };
        let hidden = self.in_code.hidden.iter().find(is_of_trait);
        self.in_code.unread().or_else(|| hidden.map(Hidden::within))
    }

    /// Why `name` of one of `types` can be something in an impl or trait without a node. For a trait that is known, the
    /// question whether the type has it says that.
    pub(super) fn named_in_code(&self, name: &str, types: &[Ty]) -> Option<Doubt> {
        let local = || Doubt::Local(name.to_string());
        if self.in_code.names.contains(name) {
            return Some(local());
        }
        let hidden = self.in_code.hidden.iter().find(|hidden| {
            let ty = match &hidden.of {
                Of::Type(ty) => ty,
                Of::Trait(Some(header), ty) if header.key.is_unread() => ty,
                Of::Trait(None, ty) => ty,
                Of::Trait(..) | Of::TraitInCode => return false,
            };
            let mut types = types.iter();
            !hidden.is_of_block
                && hidden.names.iter().any(|own| own == name)
                && types.any(|asked| self.in_code.can_be_called(ty, asked))
        })?;
        Some(match hidden.within {
            Within::SwitchedOff(_) => hidden.within(),
            Within::Code(_) | Within::Text(_) => local(),
        })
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
    // No macro of `std` but `include!` makes an impl that is not in its brackets.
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

/// Each word with whether a `!` for a macro call stands after it. In `if !a` it is for no call, but in `r#if!(a)` it is.
fn words_in(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let words = text.split(move |c: char| !is_part(c));
    words.filter(|word| !word.is_empty()).map(|word| {
        // Both are parts of the same text.
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        let after = text[start + word.len()..].trim_start();
        let is_name = text[..start].ends_with("r#") || !is_reserved(word, Edition::E2015);
        (
            word,
            is_name && after.starts_with('!') && !after.starts_with("!="),
        )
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

//! Impls inside of code, which have no node: `fn go() { impl Lamp { fn glow(&self) {} } }`. In rustc they count for the
//! whole crate, wherever they stand (`inherent_impls.rs` goes through all items). So where one can matter, nothing is sure.
//!
//! [`InCode::read`] finds them, and each can then be for any trait and type. [`Impls::read_headers`] looks up what their
//! headers say, and what cannot be looked up for certain stays open. So a step that is forgotten makes more doubts, not less.
//!
//! An impl in a file of which nobody knows whether it is there counts in the same way, and what only one of two builds has.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{
    Arg, Doubt, ImplDef, Impls, Member, Target, TraitKey, TraitRef, Ty, TypeKey,
    lower::internal,
    methods::{can_be_same, without_references},
    named::{self, codes_of},
};
use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        code::{
            Block, BlockId, Code, Expanded, Front, Item, ItemKind, MacroCall, NotExpanded, Path,
            PathStart, Root, TypeRef, TypeRefId, lower::calls_without_impl,
        },
        graph::GraphAccess,
        nodes::{AnyNodeId, ImplNodeId, TypeDefNode},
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
    /// A file that is there or not, see [`crate::resolve::switched_off`]. The impl has a node.
    Undecided(ImplNodeId),
    /// What only one of the two builds of the target has, see [`crate::resolve::builds`]: the impl, or some of its items. It
    /// has a node.
    InOneBuild(ImplNodeId),
}

/// An impl in the code, or in a file that is there or not.
struct Hidden {
    within: Within,
    /// Where its header is still to be looked up.
    place: Option<(Arc<Code>, (BlockId, usize))>,
    header: Header,
    /// Whether its type is one of the same block. Nothing outside can ask about that.
    is_of_block: bool,
}

/// What others can know of a hidden impl. The record of a package has these too.
pub(super) struct Header {
    pub(super) of: Of,
    /// Of its items.
    pub(super) names: Vec<String>,
    /// Whether it can have more items than those that are read.
    pub(super) has_unread: bool,
}

/// What the header says. Its parameters are open, as they can be anything.
#[derive(Debug)]
pub(super) enum Of {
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
    /// Code with an attribute that is not read, though it makes no impl: one of nightly Rust. It can make a trait for this code,
    /// or give one more items. Outside of this code nobody can see that.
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
            let codes = codes_of(graph, items, without).into_iter();
            for code in codes {
                if leaves_out_impl(code, graph) {
                    found.unread.push((package, Within::Code(code.owner)));
                }
                if counts(code) {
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
            || code.attributes.iter().any(|one| one.can_make_impl)
            || items.any(|item| matches!(item.kind, ItemKind::Unread))
        {
            self.unread.push((package, Within::Code(code.owner)));
        } else if code.attributes.iter().any(|one| one.can_make_trait) {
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
                            header: Header {
                                of: match of_trait {
                                    Some(_) => Of::Trait(None, Ty::Open(None)),
                                    None => Of::Type(Ty::Open(None)),
                                },
                                names: names(items),
                                has_unread: items.iter().any(is_unread),
                            },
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
                    | ItemKind::InGraph { .. }
                    | ItemKind::Foreign(_)
                    | ItemKind::Module(_) => {}
                }
            }
        }
    }

    /// For the code of `std`: nothing in it that is not read makes an impl or a trait, or it is listed in
    /// [`std_source::gaps`](crate::parser::std_source).
    pub(super) fn forget_unread(&mut self) {
        self.unread.clear();
        self.open_traits.clear();
    }
    /// An item of a trait that only one of two builds has.
    pub(super) fn add_name(&mut self, name: &str) {
        self.names.insert(name.to_string());
    }

    /// An impl that is perhaps not there, or these items of it. `has_unread`: a macro call in the impl is not expanded.
    pub(super) fn add_perhaps(
        &mut self,
        within: Within,
        names: Vec<String>,
        def: ImplDef,
        has_unread: bool,
    ) {
        self.in_impls.extend(names.iter().cloned());
        self.hidden.push(Hidden {
            within,
            place: None,
            header: Header {
                of: match def.of_trait {
                    Some(of_trait) => Of::Trait(Some(of_trait), def.self_type),
                    None => Of::Type(def.self_type),
                },
                names,
                has_unread,
            },
            is_of_block: false,
        });
    }

    /// The impls that others can meet.
    pub(super) fn headers(&self) -> impl Iterator<Item = &Header> {
        let seen = self.hidden.iter().filter(|hidden| !hidden.is_of_block);
        let headers = seen.map(|hidden| &hidden.header);
        headers.filter(|header| !matches!(header.of, Of::TraitInCode))
    }

    /// Where any impl can be.
    pub(super) fn all_unread(&self) -> impl Iterator<Item = &Within> {
        self.unread.iter().map(|(_, within)| within)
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
        let hidden = hidden.map(|hidden| {
            let Header {
                of,
                names,
                has_unread,
            } = &hidden.header;
            format!("{of:?} {names:?} {has_unread}")
        });
        names.extend(hidden);
        let unread = self.unread.iter().chain(&self.open_traits);
        names.extend(unread.map(|unread| format!("{unread:?}")));
        names
    }

    pub(super) fn packages(&self) -> usize {
        self.packages
    }

    /// Whether this path into another package can lead to an item of a member that is known here. One into the standard
    /// library cannot: that depends on no other package.
    pub(super) fn can_be_member(&self, path: &[String]) -> bool {
        self.packages > 1 && !matches!(&path[0][..], "std" | "core" | "alloc")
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

    /// Why there can be a trait that some code has in scope. One that is made in a function is only in scope there and in the
    /// functions inside of it: `is_around` says whether that is the code. In the block of a const there can be functions that
    /// have no node.
    pub(super) fn unread_beside(&self, is_around: impl Fn(AnyNodeId) -> bool) -> Option<Doubt> {
        let unread = self.unread.iter().chain(&self.open_traits);
        let unread = unread.filter(|(package, _)| *package == 0);
        let beside = unread
            .map(|(_, within)| within)
            .find(|within| match within {
                Within::Code(BodyOwnerId::Function(id)) => is_around((*id).into()),
                Within::Code(BodyOwnerId::Method(id)) => is_around((*id).into()),
                Within::Code(_) => true,
                Within::Text(_) | Within::Undecided(_) | Within::InOneBuild(_) => false,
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
            (Ty::Outside { path, .. }, Ty::Item(TypeKey::Own(_), _))
            | (Ty::Item(TypeKey::Own(_), _), Ty::Outside { path, .. }) => self.can_be_member(path),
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
                | Ty::Code(_)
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
                hidden.header.of = of;
            }
        }
        // Looking them up can have asked for something, and then each impl still fitted all.
        self.forget();
        Ok(())
    }

    /// Whether the header can name the trait `asked`, and if that is one of `std`, whether the impl has its items.
    fn can_be_trait(&self, own: &Header, of_trait: &Option<TraitRef>, asked: &TraitKey) -> bool {
        match (of_trait.as_ref().map(|of_trait| &of_trait.key), asked) {
            (None | Some(TraitKey::Outside { .. } | TraitKey::Unnamed(_)), TraitKey::Std(id)) => {
                let of = self.links.known.trait_of(*id);
                let names: Vec<_> = own.names.iter().map(String::as_str).collect();
                of.can_be_of(&names, own.has_unread)
            }
            (None, _) => true,
            (Some(TraitKey::Outside { path }), TraitKey::Own(_))
            | (Some(TraitKey::Own(_)), TraitKey::Outside { path })
                if self.in_code.can_be_member(path) =>
            {
                true
            }
            (Some(own), asked) => can_be_same(own, asked),
        }
    }

    /// Whether the impl can be one of `of_trait` for `ty`.
    fn can_be_impl(&self, header: &Header, ty: &Ty, of_trait: &TraitRef) -> bool {
        let Of::Trait(own_trait, own) = &header.of else {
            return false;
        };
        let args = |own_trait: &TraitRef| {
            let mut both = own_trait.args.iter().zip(&of_trait.args);
            both.all(|both| match both {
                (Arg::Type(own), Arg::Type(other)) => self.in_code.can_be(own, other),
                _ => true,
            })
        };
        self.can_be_trait(header, own_trait, &of_trait.key)
            && self.in_code.can_be(own, ty)
            && own_trait.as_ref().is_none_or(args)
    }

    /// The same for an impl that has a list.
    pub(super) fn can_be_def(&self, def: &ImplDef, ty: &Ty, of_trait: &TraitRef) -> bool {
        let args = def.of_trait.iter().flat_map(|own| &own.args);
        let mut args = args.zip(&of_trait.args);
        let is_one = args.all(|both| match both {
            (Arg::Type(own), Arg::Type(other)) => self.in_code.can_be(own, other),
            _ => true,
        });
        is_one && self.in_code.can_be(&def.self_type, ty)
    }

    /// Why an impl in the code can be one of `of_trait` for `ty`.
    pub(super) fn impl_in_code(&self, ty: &Ty, of_trait: &TraitRef) -> Option<Doubt> {
        let hidden =
            self.in_code.hidden.iter().find(|hidden| {
                !hidden.is_of_block && self.can_be_impl(&hidden.header, ty, of_trait)
            });
        hidden.map(Hidden::within)
    }

    /// The same for the impls in the records of other packages. In `Lamp: Give<?>` the argument can be of any of them, so all
    /// are asked, and not only the packages of the names that are there.
    pub(super) fn impl_in_code_elsewhere(&self, ty: &Ty, of_trait: &TraitRef) -> Option<Doubt> {
        let known = self.links.known;
        let mut hidden = known.hidden_of(&of_trait.key);
        let (package, _) = hidden.find(|(_, header)| self.can_be_impl(header, ty, of_trait))?;
        Some(Doubt::Unread(known.impl_in_code_of(package)))
    }

    /// Why a trait can have an impl that is not listed, for any type.
    pub(super) fn listed_in_code(&self, of_trait: &TraitKey) -> Option<Doubt> {
        let is_of_trait = |hidden: &&Hidden| match &hidden.header.of {
            Of::Trait(own, _) => self.can_be_trait(&hidden.header, own, of_trait),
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
        let has_it = |header: &Header, types: &[Ty]| {
            let ty = match &header.of {
                Of::Type(ty) => ty,
                Of::Trait(Some(header), ty) if header.key.is_unread() => ty,
                Of::Trait(None, ty) => ty,
                Of::Trait(..) | Of::TraitInCode => return false,
            };
            let mut types = types.iter();
            header.names.iter().any(|own| own == name)
                && types.any(|asked| self.in_code.can_be_called(ty, asked))
        };
        let mut hidden = self.in_code.hidden.iter();
        if let Some(hidden) =
            hidden.find(|hidden| !hidden.is_of_block && has_it(&hidden.header, types))
        {
            return Some(match hidden.within {
                Within::Undecided(_) | Within::InOneBuild(_) => hidden.within(),
                Within::Code(_) | Within::Text(_) => local(),
            });
        }
        // An impl without a trait is in the package of its type.
        let known = self.links.known;
        types.iter().find_map(|ty| {
            let Ty::Item(TypeKey::Std(id), _) = without_references(ty) else {
                return None;
            };
            let mut hidden = known.hidden_in(id.package).iter();
            let is_there = hidden.any(|header| has_it(header, std::slice::from_ref(ty)));
            is_there.then(|| Doubt::Unread(known.impl_in_code_of(id.package)))
        })
    }
}

/// Whether `of`, the type of `own`, is a struct, enum or union that stands beside it. An alias can lead outside, and a
/// parameter can have the name of a type.
/// Takes the code out of a graph, but for that which [`InCode`] reads. The graph can then still be asked for its impls, also by
/// other packages, and the code, which is most of it, is gone when the caller has read it. What [`named::first_words`] needs of
/// the code that goes, the first words of its paths, stays with the graph ([`CodeGraph::code_words`]): a target names the same
/// packages with and without its code, as rustc loads them from the whole crate.
pub fn take_codes(graph: &mut ParsedCodeGraph) -> Vec<Arc<Code>> {
    let codes = &graph.graph.codes;
    let (kept, taken): (Vec<&Arc<Code>>, Vec<&Arc<Code>>) = codes
        .iter()
        .partition(|code| counts(code) || leaves_out_impl(code, graph));
    graph
        .graph
        .code_words
        .extend(taken.into_iter().map(|code| named::code_words(code)));
    let kept = kept.into_iter().cloned().collect();
    std::mem::replace(&mut graph.graph.codes, kept)
}

/// Whether the build script could bring a part of the code, and an impl can be in it. What is left out is not read, and where
/// it ends is not kept, so all of the code is asked.
fn leaves_out_impl(code: &Code, graph: &ParsedCodeGraph) -> bool {
    let context = graph.crate_context.as_ref();
    let is_by_script = |conditions: &[Box<str>]| {
        context.is_some_and(|context| context.cfg.is_by_script(conditions))
    };
    let mut left_out = code.left_out.iter();
    left_out.any(|one| is_by_script(&one.conditions))
        && text_of(code.owner, graph).is_none_or(|text| can_have_impl(text, graph))
}

fn text_of(owner: BodyOwnerId, graph: &ParsedCodeGraph) -> Option<&str> {
    let (impls, traits) = (graph.impls().iter(), graph.traits().iter());
    match owner {
        BodyOwnerId::Function(id) => {
            let node = graph.functions().iter().find(|node| node.id == id)?;
            node.body.as_deref()
        }
        BodyOwnerId::Method(id) => {
            let mut all = impls
                .flat_map(|node| &node.methods)
                .chain(traits.flat_map(|node| &node.methods));
            all.find(|node| node.id == id)?.body.as_deref()
        }
        BodyOwnerId::AssocConst(id) => {
            let mut all = impls
                .flat_map(|node| &node.assoc_consts)
                .chain(traits.flat_map(|node| &node.assoc_consts));
            all.find(|node| node.id == id)?.value.as_deref()
        }
        BodyOwnerId::Const(id) => {
            let node = graph.consts().iter().find(|node| node.id == id)?;
            node.value.as_deref()
        }
        BodyOwnerId::Static(id) => {
            let node = graph.statics().iter().find(|node| node.id == id)?;
            node.value.as_deref()
        }
        BodyOwnerId::Macro(id) => {
            let node = graph.macros().iter().find(|node| node.id == id)?;
            node.body.as_deref()
        }
    }
}

/// Whether [`InCode::add_code`] finds something in it.
fn counts(code: &Code) -> bool {
    let mut calls = code.macro_calls.iter();
    let mut items = code.blocks.iter().flat_map(|(_, block)| &block.items);
    matches!(code.root, Root::Unread)
        || !code.unread.is_empty()
        || code
            .attributes
            .iter()
            .any(|one| one.can_make_trait || one.can_make_impl)
        || calls.any(|(_, call)| can_make_impl(code, call))
        || items.any(|item| {
            let kind = &item.kind;
            matches!(
                kind,
                ItemKind::Unread | ItemKind::Trait { .. } | ItemKind::Impl { .. }
            )
        })
}

fn is_of_block(code: &Code, block: &Block, own: &Item, of: TypeRefId) -> bool {
    let TypeRef::Path(path) = &code[of] else {
        return false;
    };
    let Path {
        start: PathStart::Names(Front::Nothing),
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
pub(super) fn can_have_impl(text: &str, graph: &ParsedCodeGraph) -> bool {
    // The last name of each call, or `None` if there can be an impl beside them.
    let calls = |text: &str| {
        let calls = calls_without_impl(text.parse().ok()?)?.into_iter();
        let names: Option<Vec<_>> = calls.map(|(mut path, _)| path.pop()).collect();
        names
    };
    calls(text).is_none_or(|names| {
        names.iter().any(|name| {
            let same = graph.macros().iter().filter(|node| node.name == *name);
            let mut rules = same
                .map(|node| node.body.as_deref().and_then(calls))
                .peekable();
            rules.peek().is_none()
                || rules
                    .any(|others| others.is_none_or(|others| others.iter().any(|own| own != name)))
        })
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

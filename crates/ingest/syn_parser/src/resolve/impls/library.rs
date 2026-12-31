//! What of a package is read once for all who use it.
//!
//! [`Impls`] is for one target. In ploke there are 64 of them, and each uses about 12 packages. rustc reads what a library
//! has from its metadata and keeps it for the crate that is compiled (`trait_impls_in_crate` in
//! rustc_middle/src/queries.rs). Here many targets are looked at in one run, so they share it.
//!
//! It goes in steps, each for all packages before the next: where the names lead, the headers of the impls, and those of the
//! impls inside of code. Each step needs only the earlier ones of the other packages. So the packages may use each
//! other in a circle, as `[dev-dependencies]` can, and nothing depends on who asks first.

use super::{scopes::ScopeTables, *};
use crate::parser::nodes::ImplNode;

/// Where the names in some targets of a package lead.
struct Names<'a> {
    graph: &'a ParsedCodeGraph,
    links: Arc<LinkTables<'a>>,
    scopes: Arc<ScopeTables<'a>>,
}

/// What the impls of some targets of a package are about.
struct Headers<'a> {
    /// In the order of the graph. Without a header if its file is in no build.
    impls: Vec<(&'a ImplNode, Option<Arc<ImplDef>>)>,
    if_there: HashMap<ImplNodeId, Vec<IfThere>>,
    /// Those whose file is in no build.
    off: Vec<(&'a ImplNode, ImplDef)>,
    unread: Unread,
    in_code: Arc<OfPackage>,
}

#[derive(Default)]
struct Unread {
    calls: Vec<MacroCallNodeId>,
    on_items: HashMap<AnyNodeId, Vec<MacroCallNodeId>>,
    in_impls: HashMap<ImplNodeId, MacroCallNodeId>,
}

/// The library of a package as others see it, which is without its tests.
pub struct Library<'a> {
    items: Items,
    /// `None` for a package that has no library.
    found: Option<(Names<'a>, Headers<'a>)>,
    known: &'a known::Known,
}

impl<'a> Library<'a> {
    /// Whether it was read with what is known where `user` is read.
    pub fn is_for(&self, user: &Member<'a>) -> bool {
        std::ptr::eq(self.known, user.known().0)
    }
}

type Targets<'m, 'a> = [(&'m Member<'a>, &'m Target<'a>)];

/// The libraries of `members`, for whoever is read with what `user` is read with. Beside each member are the places in
/// `members` of those that it uses, also through others.
pub fn libraries<'a>(
    user: &Member<'a>,
    members: &[(&Member<'a>, Vec<usize>)],
) -> Result<Vec<Arc<Library<'a>>>, SynParserError> {
    libraries_with(members, user.known().0)
}

/// Where nobody says which of them use which.
pub(super) fn libraries_among<'a>(
    members: &[&Member<'a>],
    known: &'a known::Known,
) -> Result<Vec<Arc<Library<'a>>>, SynParserError> {
    let all = members.iter().enumerate().map(|(at, member)| {
        let others = (0..members.len()).filter(|other| *other != at);
        (*member, others.collect())
    });
    libraries_with(&all.collect::<Vec<_>>(), known)
}

fn libraries_with<'a>(
    members: &[(&Member<'a>, Vec<usize>)],
    known: &'a known::Known,
) -> Result<Vec<Arc<Library<'a>>>, SynParserError> {
    let items = members.iter().map(|(member, _)| member.items().collect());
    let items: Vec<Items> = items.collect();

    let names = members.iter().map(|(member, used)| {
        let Some(library) = member.library else {
            return Ok(None);
        };
        let others = Others {
            links: &member.links,
            items: &used.iter().map(|at| &items[*at]).collect::<Vec<_>>(),
            members: &used.iter().map(|at| members[*at].0).collect::<Vec<_>>(),
        };
        Names::read(&[(member, &member.targets[library])], &others, known).map(Some)
    });
    let names: Vec<_> = names.collect::<Result<_, SynParserError>>()?;

    let links_of = |own: &Names<'a>, used: &[usize]| {
        let used = used.iter().filter_map(|at| names[*at].as_ref());
        Links {
            parts: [own]
                .into_iter()
                .chain(used)
                .map(|of| of.links.clone())
                .collect(),
            known,
        }
    };
    let headers = members.iter().zip(&names).map(|((member, used), names)| {
        let (Some(library), Some(names)) = (member.library, names) else {
            return Ok(None);
        };
        let targets = [(*member, &member.targets[library])];
        Headers::read(&targets, false, &links_of(names, used)).map(Some)
    });
    let headers: Vec<_> = headers.collect::<Result<_, SynParserError>>()?;

    let in_code = members.iter().enumerate().map(|(at, (member, used))| {
        let Some(library) = member.library else {
            return Ok(None);
        };
        let of = |at: usize| Some((names[at].as_ref()?, headers[at].as_ref()?));
        let all: Vec<_> = [at].iter().chain(used).filter_map(|at| of(*at)).collect();
        let mut impls = Impls::join(&all, known);
        impls.finish(&[(*member, &member.targets[library])], all[0].1)?;
        Ok(Some(impls.in_code.parts.swap_remove(0)))
    });
    let in_code: Vec<_> = in_code.collect::<Result<_, SynParserError>>()?;

    let found = names.into_iter().zip(headers).zip(in_code);
    let found = found.map(|((names, headers), in_code)| {
        let headers = Headers {
            in_code: in_code?,
            ..headers?
        };
        Some((names?, headers))
    });
    let libraries = items.into_iter().zip(found);
    let libraries = libraries.map(|(items, found)| {
        Arc::new(Library {
            items,
            found,
            known,
        })
    });
    Ok(libraries.collect())
}

impl<'a> Names<'a> {
    /// `targets`: one of the package, and its library if that is another one.
    fn read(
        targets: &Targets<'_, 'a>,
        others: &Others<'_, 'a>,
        known: &known::Known,
    ) -> Result<Self, SynParserError> {
        let graph = targets[0].0.graph;
        let mut links = LinkTables::default();
        let mut scopes = ScopeTables::default();
        for (_, target) in targets {
            scopes.add(&target.scopes, others);
            links.add_links(&target.report, others, known)?;
            links.add_types_outside(target);
            links.add_changed(graph, &target.scopes.trees);
        }
        links.add_nodes(graph);
        Ok(Self {
            graph,
            links: Arc::new(links),
            scopes: Arc::new(scopes),
        })
    }
}

impl<'a> Headers<'a> {
    /// `links` has those of the package first. `has_tests`: whether what only tests have counts for the first target.
    fn read(
        targets: &Targets<'_, 'a>,
        has_tests: bool,
        links: &Links<'a>,
    ) -> Result<Self, SynParserError> {
        let graph = targets[0].0.graph;
        let mut items: HashSet<AnyNodeId> = HashSet::new();
        let mut without: HashSet<AnyNodeId> = HashSet::new();
        // The impls in files that no build has.
        let mut off: HashSet<AnyNodeId> = HashSet::new();
        for (at, (member, target)) in targets.iter().enumerate() {
            for tree in &target.scopes.trees {
                if at > 0 || !has_tests {
                    without.extend(not_in_library(member.graph, tree));
                }
                let modules = switched_off(member.graph, tree);
                off.extend(tree.tree_relations().iter().filter_map(
                    |relation| match relation.rel() {
                        SyntacticRelation::Contains { source, target }
                            if modules.contains(source) =>
                        {
                            Some(target.as_any())
                        }
                        _ => None,
                    },
                ));
                let modules = tree.modules().keys();
                let modules = modules.filter(|id| !without.contains(&AnyNodeId::from(**id)));
                items.extend(modules.map(|id| AnyNodeId::from(*id)));
                for relation in tree.tree_relations() {
                    if let SyntacticRelation::Contains { source, target } = relation.rel()
                        && !without.contains(&source.as_any())
                        && !without.contains(&target.as_any())
                    {
                        items.insert(target.as_any());
                    }
                }
            }
        }

        let mut impls = Vec::new();
        let mut off_impls = Vec::new();
        let mut open = HashMap::new();
        for node in graph.impls() {
            if !items.contains(&node.id.into()) {
                continue;
            }
            let place = links.in_impl(node)?;
            let if_there = links.if_there(node, &place);
            let mut assoc = HashMap::new();
            for given in &node.assoc_types {
                let has_values = given
                    .generic_params
                    .iter()
                    .any(|param| !matches!(param.kind, GenericParamKind::Lifetime { .. }));
                if let (Some(id), false) = (given.type_id, has_values) {
                    let place = links.in_item(place.clone(), given.id);
                    assoc.insert(given.name.clone(), links.lower(id, &place)?);
                }
            }
            let place = place.from_inside();
            let def = ImplDef {
                key: ImplKey::Own(node.id),
                lives: links.lives_of_impl(node, &place)?,
                params: own_args(&node.generic_params),
                asks: links.asked_in(&place)?,
                self_type: place.self_type.expect("the type of the header"),
                of_trait: place.of_trait,
                is_negative: node.is_negative,
                assoc,
            };
            if off.contains(&node.id.into()) {
                impls.push((node, None));
                off_impls.push((node, def));
                continue;
            }
            if !if_there.is_empty() {
                open.insert(node.id, if_there);
            }
            impls.push((node, Some(Arc::new(def))));
        }

        let mut unread = Unread::default();
        for call in graph.macro_calls() {
            if !matches!(call.outcome, CallOutcome::Gap(_)) || without.contains(&call.id.into()) {
                continue;
            }
            // A derive or an attribute can put any item beside its own, just as `name!` can. That is not counted yet: the programs
            // in `KNOWN_HOLES` of `check-reach`.
            let owner = match call.place {
                CallPlace::Items(owner) => owner,
                CallPlace::Type { .. } => continue,
                CallPlace::Derive { owner, on } | CallPlace::Attribute { owner, on, .. } => {
                    // What the item says is in [`Links::changed`]. This is what there can be more of.
                    match on {
                        Some(AttributeInputId::Impl(id)) => {
                            unread.in_impls.insert(id, call.id);
                            continue;
                        }
                        // Impls that `Drop` and `Send` ask for, those of the trait, and fields
                        Some(
                            AttributeInputId::Struct(_)
                            | AttributeInputId::Enum(_)
                            | AttributeInputId::Union(_)
                            | AttributeInputId::Trait(_),
                        ) => {
                            let item = on.expect("just matched").as_any();
                            unread.on_items.entry(item).or_default().push(call.id);
                            continue;
                        }
                        // The impl can get more items.
                        Some(
                            AttributeInputId::Method(_)
                            | AttributeInputId::AssocConst(_)
                            | AttributeInputId::AssocType(_),
                        ) => {
                            if let MacroCallOwner::Impl(id) = owner {
                                unread.in_impls.insert(id, call.id);
                            }
                            continue;
                        }
                        // Its parameters, what it gives and what it asks
                        Some(AttributeInputId::Function(_))
                        // What it stands for
                        | Some(AttributeInputId::TypeAlias(_))
                        // Its type. Nobody reads the value: `[u8; N]` is the same type as itself, and whether it is one with
                        // another length is a doubt.
                        | Some(AttributeInputId::Const(_) | AttributeInputId::Static(_))
                        // Its names: `ModuleNames` and the scopes of `macro_rules!` do not link them. An `extern crate` is an
                        // import too.
                        | Some(AttributeInputId::Import(_) | AttributeInputId::Macro(_)) => continue,
                        // Everything in it
                        Some(AttributeInputId::Module(_))
                        // An `extern` block, another macro call, or an item whose name occurs twice: no node, so no link
                        | None => owner,
                    }
                }
            };
            // As in `in_code::can_make_impl`: no `name!` of `std` makes an impl that is not in its brackets.
            if let CallOutcome::Gap(CallGap::OtherPackage(_)) = call.outcome
                && matches!(call.place, CallPlace::Items(_))
                && !call.has_impl
            {
                continue;
            } else if items.contains(&owner.into()) {
                unread.calls.push(call.id);
                if let AnyNodeId::Impl(id) = owner.into() {
                    unread.in_impls.insert(id, call.id);
                }
            }
        }
        Ok(Self {
            impls,
            if_there: open,
            off: off_impls,
            unread,
            in_code: Arc::new(OfPackage::read(graph, &items, &without)?),
        })
    }
}

impl<'a> Impls<'a> {
    /// `targets`: the one that is asked about, and the library of its package if that is another one. `libraries` are those of
    /// `others`.
    pub(super) fn read(
        targets: &Targets<'_, 'a>,
        has_tests: bool,
        others: &[&Member<'a>],
        libraries: &[Arc<Library<'a>>],
        known: &'a known::Known,
    ) -> Result<Self, SynParserError> {
        if libraries.iter().any(|own| !std::ptr::eq(own.known, known)) {
            return Err(internal("a library was read with another record of `std`"));
        }
        let member = targets[0].0;
        let around = Others {
            links: &member.links,
            items: &libraries.iter().map(|own| &own.items).collect::<Vec<_>>(),
            members: others,
        };
        let names = Names::read(targets, &around, known)?;
        let used = libraries.iter().filter_map(|own| own.found.as_ref());
        let used: Vec<_> = used.map(|(names, headers)| (names, headers)).collect();
        let of_used = used.iter().map(|(names, _)| *names);
        let links = Links {
            parts: [&names]
                .into_iter()
                .chain(of_used)
                .map(|of| of.links.clone())
                .collect(),
            known,
        };
        let headers = Headers::read(targets, has_tests, &links)?;
        let all: Vec<_> = [(&names, &headers)].into_iter().chain(used).collect();
        let mut impls = Self::join(&all, known);
        impls.finish(targets, &headers)?;
        Ok(impls)
    }

    /// The impls of all these packages. The first one is asked about.
    fn join(all: &[(&Names<'a>, &Headers<'a>)], known: &'a known::Known) -> Self {
        let mut impls = Self {
            links: Links {
                parts: all.iter().map(|(names, _)| names.links.clone()).collect(),
                known,
            },
            own: Vec::new(),
            by_trait: HashMap::new(),
            outside: ByType::default(),
            outside_of_std: RwLock::default(),
            items_of_std: OnceLock::new(),
            places: HashMap::new(),
            if_there: HashMap::new(),
            unread: super::Unread::default(),
            functions: HashMap::new(),
            methods: methods::Methods::default(),
            in_code: InCode {
                parts: all
                    .iter()
                    .map(|(_, headers)| headers.in_code.clone())
                    .collect(),
            },
            has_users: true,
            release_doubt: None,
            scopes: scopes::Scopes {
                parts: all.iter().map(|(names, _)| names.scopes.clone()).collect(),
            },
            shared: solve::Shared::default(),
            schemes: scheme::Schemes::default(),
            limits: Limits::default(),
        };
        for (package, (names, headers)) in all.iter().enumerate() {
            let functions = names.graph.functions().iter();
            impls
                .functions
                .extend(functions.map(|node| (node.id, node)));
            for node in names.graph.traits() {
                impls.methods.add_trait(node);
            }
            let open = headers.if_there.iter();
            impls
                .if_there
                .extend(open.map(|(id, types)| (*id, types.clone())));
            for (node, def) in &headers.impls {
                impls.methods.add_impl(node);
                let Some(def) = def else { continue };
                if let Some(of_trait) = &def.of_trait {
                    impls.methods.add_foreign(node, &of_trait.key, known);
                }
                impls.places.insert(node.id, impls.own.len());
                impls.index(def);
                impls.own.push(def.clone());
            }
            let unread = &headers.unread;
            let calls = unread.calls.iter().map(|call| (package, *call));
            impls.unread.calls.extend(calls);
            let on_items = unread.on_items.iter();
            let on_items = on_items.map(|(id, calls)| (*id, calls.clone()));
            impls.unread.on_items.extend(on_items);
            impls.unread.in_impls.extend(&unread.in_impls);
        }
        impls
    }

    /// Adds what is only known with the impls of all packages: the impls of the first one in files that no build has, and what
    /// those inside of its code are about.
    fn finish(
        &mut self,
        targets: &Targets<'_, 'a>,
        headers: &Headers<'a>,
    ) -> Result<(), SynParserError> {
        for (node, def) in &headers.off {
            let has_unread = self.unread.in_impls.contains_key(&node.id);
            let is_there = |name: &str| {
                let own = self.own.iter();
                let sized = self.links.known.sized();
                let own = own.filter(|own| own.is_for_all_of(&def.self_type, sized));
                own.flat_map(|own| match own.key {
                    ImplKey::Own(id) => Some(self.links.node_of_impl(id)),
                    ImplKey::Std(_) => None,
                })
                .flat_map(methods::AssocNode::of_impl)
                .any(|own| own.name() == name)
            };
            let own = Arc::make_mut(&mut self.in_code.parts[0]);
            own.add_switched_off(node, def.clone(), is_there, has_unread);
        }
        self.read_headers(targets)
    }
}
